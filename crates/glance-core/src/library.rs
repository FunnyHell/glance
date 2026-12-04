//! The library service: a background thread that owns the index, scans watched folders,
//! watches them for changes and applies user edits. The UI talks to it through channels and
//! never waits for the disk.

use crate::db::{Db, FileId, FileRec, FolderRec, LostFile, TagId, TagRec};
use crate::platform::{self, path_starts_with};
use crate::scanner::{self, ScanChanges, ScanStats};
use crate::settings::WatchedFolder;
use crate::{CoreError, Result};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// File system events are collected for this long before rescanning.
const DEBOUNCE: Duration = Duration::from_millis(400);

/// Requests to the library thread.
#[derive(Debug)]
pub enum LibCmd {
    /// New list of watched folders: removed ones are pruned, new ones scanned.
    SetRoots(Vec<WatchedFolder>),
    RescanAll,
    /// Paths reported by the file system watcher.
    FsChanged(Vec<PathBuf>),
    SetRating(Vec<FileId>, u8),
    SetFavorite(Vec<FileId>, bool),
    SetRotation(FileId, u8),
    /// Adds a tag by name (created if missing).
    AddTag(Vec<FileId>, String),
    RemoveTag(Vec<FileId>, TagId),
    RenameTag(TagId, String),
    SetTagColor(TagId, [u8; 3]),
    DeleteTag(TagId),
    /// A file was renamed or moved through the application: user data follows it.
    FileMoved {
        from: PathBuf,
        to: PathBuf,
    },
    /// A file was deleted through the application (not "lost").
    FileDeleted(PathBuf),
    /// Applies a lost record to a file and forgets the record.
    ResolveLost {
        lost: i64,
        file: FileId,
    },
    DiscardLost(i64),
    Shutdown,
}

/// Notifications from the library thread.
#[derive(Debug)]
pub enum LibEvent {
    /// Everything in the index (sent at start-up, before any scanning).
    Loaded {
        folders: Vec<FolderRec>,
        files: Vec<FileRec>,
        tags: Vec<TagRec>,
    },
    /// Incremental update.
    Changed {
        upserted: Vec<FileRec>,
        removed: Vec<FileId>,
        folders: Option<Vec<FolderRec>>,
    },
    Tags(Vec<TagRec>),
    Lost(Vec<LostFile>),
    Scanning {
        active: bool,
        root: Option<PathBuf>,
    },
    ScanFinished(ScanStats),
    /// The OS watch limit was hit: changes are picked up only on rescans.
    WatchLimit,
    /// Started without watched folders although the index has some (settings lost or
    /// reset): these index roots are kept and watched instead of being wiped.
    RootsRecovered(Vec<WatchedFolder>),
    /// The index cannot be opened at all.
    Unavailable(String),
    Error(String),
}

/// Handle to the library thread.
pub struct Library {
    tx: Sender<LibCmd>,
    rx: Receiver<LibEvent>,
    cancel: Arc<AtomicBool>,
    /// Set once when the library is dropped; unlike `cancel` nothing ever resets it.
    stopping: Arc<AtomicBool>,
    /// Signalled by the worker thread when it has finished.
    done: Receiver<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// How long closing the application waits for the library thread. The index is an SQLite
/// database in WAL mode: if the thread is cut off mid-write, the last transaction is simply
/// not there on the next start, and the next scan redoes it.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(3);

impl Library {
    pub fn start(
        db_path: PathBuf,
        roots: Vec<WatchedFolder>,
        watch: bool,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Self> {
        let (tx, cmd_rx) = crossbeam_channel::unbounded();
        let (ev_tx, rx) = crossbeam_channel::unbounded();
        let cancel = Arc::new(AtomicBool::new(false));
        let stopping = Arc::new(AtomicBool::new(false));
        let (done_tx, done) = crossbeam_channel::bounded(1);
        let worker = Worker {
            db_path,
            roots,
            watch,
            cmd_tx: tx.clone(),
            cmd_rx,
            ev_tx,
            wake: Box::new(wake),
            cancel: Arc::clone(&cancel),
            stopping: Arc::clone(&stopping),
            watcher: None,
            pending: HashSet::new(),
            last_fs_event: None,
        };
        let thread = std::thread::Builder::new()
            .name("library".into())
            .spawn(move || {
                worker.run();
                let _ = done_tx.send(());
            })
            .map_err(|e| CoreError::Other(e.to_string()))?;
        Ok(Self {
            tx,
            rx,
            cancel,
            stopping,
            done,
            thread: Some(thread),
        })
    }

    pub fn send(&self, cmd: LibCmd) {
        let _ = self.tx.send(cmd);
    }

    /// Events received so far; call every frame.
    pub fn events(&self) -> impl Iterator<Item = LibEvent> + '_ {
        self.rx.try_iter()
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Relaxed);
        self.cancel.store(true, Ordering::Relaxed);
        let _ = self.tx.send(LibCmd::Shutdown);
        // Closing the window must not hang on a long scan (a hard disk can take many
        // seconds to finish a batch): wait a little, then let the process end anyway.
        match self.done.recv_timeout(SHUTDOWN_WAIT) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                if let Some(t) = self.thread.take() {
                    let _ = t.join();
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                tracing::warn!("library thread still busy after {SHUTDOWN_WAIT:?}; not waiting for it");
            }
        }
    }
}

struct Worker {
    db_path: PathBuf,
    roots: Vec<WatchedFolder>,
    watch: bool,
    cmd_tx: Sender<LibCmd>,
    cmd_rx: Receiver<LibCmd>,
    ev_tx: Sender<LibEvent>,
    wake: Box<dyn Fn() + Send>,
    cancel: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    watcher: Option<notify::RecommendedWatcher>,
    pending: HashSet<PathBuf>,
    last_fs_event: Option<Instant>,
}

impl Worker {
    fn emit(&self, ev: LibEvent) {
        let _ = self.ev_tx.send(ev);
        (self.wake)();
    }

    fn run(mut self) {
        let mut db = match Db::open(&self.db_path) {
            Ok(db) => db,
            Err(e) => {
                self.emit(LibEvent::Unavailable(format!("{}: {e}", self.db_path.display())));
                return;
            }
        };
        if self.roots.is_empty() {
            // Pruning to an empty list would drop every rating and tag in the index.
            let recovered: Vec<WatchedFolder> = db
                .folders()
                .unwrap_or_default()
                .into_iter()
                .filter(|f| f.parent.is_none())
                .map(|f| WatchedFolder::new(f.path))
                .collect();
            if !recovered.is_empty() {
                tracing::warn!(
                    "no watched folders in the settings; keeping {} from the index",
                    recovered.len()
                );
                self.roots = recovered.clone();
                self.emit(LibEvent::RootsRecovered(recovered));
            }
        }
        match load_all(&db) {
            Ok(ev) => self.emit(ev),
            Err(e) => self.emit(LibEvent::Error(e.to_string())),
        }
        if let Ok(lost) = db.lost_files() {
            self.emit(LibEvent::Lost(lost));
        }
        self.setup_watcher();
        self.prune_and_scan(&mut db, None);

        loop {
            if self.stopping.load(Ordering::Relaxed) {
                break;
            }
            let timeout = match self.last_fs_event {
                Some(t) => DEBOUNCE.saturating_sub(t.elapsed()),
                None => Duration::from_secs(3600),
            };
            match self.cmd_rx.recv_timeout(timeout) {
                Ok(LibCmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(cmd) => {
                    if let Err(e) = self.handle(&mut db, cmd) {
                        self.emit(LibEvent::Error(e.to_string()));
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if self.last_fs_event.is_some_and(|t| t.elapsed() >= DEBOUNCE) {
                self.last_fs_event = None;
                let dirs: Vec<PathBuf> = self.pending.drain().collect();
                if let Err(e) = self.rescan_dirs(&mut db, &dirs) {
                    self.emit(LibEvent::Error(e.to_string()));
                }
            }
        }
    }

    fn setup_watcher(&mut self) {
        self.watcher = None;
        if !self.watch || self.roots.is_empty() {
            return;
        }
        use notify::Watcher;
        let tx = self.cmd_tx.clone();
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(ev) = res
                && !ev.paths.is_empty()
                && !matches!(ev.kind, notify::EventKind::Access(_))
            {
                let _ = tx.send(LibCmd::FsChanged(ev.paths));
            }
        });
        let mut watcher = match watcher {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!("file watcher unavailable: {e}");
                return;
            }
        };
        for r in &self.roots {
            let mode = if r.recursive {
                notify::RecursiveMode::Recursive
            } else {
                notify::RecursiveMode::NonRecursive
            };
            if let Err(e) = watcher.watch(&r.path, mode) {
                let limit = matches!(e.kind, notify::ErrorKind::MaxFilesWatch)
                    || matches!(&e.kind, notify::ErrorKind::Io(io) if io.raw_os_error() == Some(28));
                if limit {
                    self.emit(LibEvent::WatchLimit);
                } else {
                    tracing::warn!("cannot watch {}: {e}", r.path.display());
                }
            }
        }
        self.watcher = Some(watcher);
    }

    fn root_for(&self, path: &Path) -> Option<&WatchedFolder> {
        self.roots
            .iter()
            .filter(|r| path_starts_with(path, &r.path))
            .max_by_key(|r| r.path.components().count())
    }

    /// Sends scan results to the UI. Returns ids of files that were added or changed.
    fn send_changes(&self, ch: ScanChanges, db: &Db) -> Vec<FileId> {
        let ids: Vec<FileId> = ch.upserted.iter().map(|f| f.id).collect();
        let folders = if ch.folders_changed { db.folders().ok() } else { None };
        if !ch.upserted.is_empty() || !ch.removed.is_empty() || folders.is_some() {
            self.emit(LibEvent::Changed {
                upserted: ch.upserted,
                removed: ch.removed,
                folders,
            });
        }
        ids
    }

    /// Restores user data of files that were moved outside the app: a new file with the same
    /// name, size and date as a lost record gets its tags, rating and favourite back.
    fn auto_match_lost(&self, db: &mut Db, candidates: &[FileId]) -> Result<()> {
        if candidates.is_empty() {
            return Ok(());
        }
        let mut lost = db.lost_files()?;
        if lost.is_empty() {
            return Ok(());
        }
        let mut restored = Vec::new();
        for id in candidates {
            let Some(f) = db.file(*id)? else { continue };
            if f.rating > 0 || f.favorite || !f.tags.is_empty() {
                continue;
            }
            let Some(name) = f.path.file_name() else { continue };
            if let Some(lid) = crate::lost::match_lost(&lost, name, f.size, f.mtime)
                && let Some(pos) = lost.iter().position(|l| l.id == lid)
            {
                let record = lost.remove(pos);
                db.restore_lost(&record, f.id)?;
                tracing::info!("restored tags of {} (moved outside the app)", f.path.display());
                restored.push(f.id);
            }
        }
        if !restored.is_empty() {
            self.emit(LibEvent::Tags(db.tags()?));
            self.emit_files(db, &restored)?;
            self.emit(LibEvent::Lost(db.lost_files()?));
        }
        Ok(())
    }

    fn prune_and_scan(&mut self, db: &mut Db, only: Option<&[WatchedFolder]>) {
        match scanner::prune_unwatched(db, &self.roots) {
            Ok(removed) if !removed.is_empty() => self.emit(LibEvent::Changed {
                upserted: Vec::new(),
                removed,
                folders: db.folders().ok(),
            }),
            Ok(_) => {}
            Err(e) => self.emit(LibEvent::Error(e.to_string())),
        }
        // A new scan clears an earlier "stop scanning", but never a shutdown.
        if !self.stopping.load(Ordering::Relaxed) {
            self.cancel.store(false, Ordering::Relaxed);
        }
        let roots: Vec<WatchedFolder> = only.map(<[_]>::to_vec).unwrap_or_else(|| self.roots.clone());
        let mut total = ScanStats::default();
        let started = Instant::now();
        for r in &roots {
            self.emit(LibEvent::Scanning {
                active: true,
                root: Some(r.path.clone()),
            });
            let cancel = Arc::clone(&self.cancel);
            let mut touched = Vec::new();
            match scanner::scan_root(db, r, &cancel, |ch, db| touched.extend(self.send_changes(ch, db))) {
                Ok(stats) => total.merge(&stats),
                Err(e) => self.emit(LibEvent::Error(format!("{}: {e}", r.path.display()))),
            }
            if let Err(e) = self.auto_match_lost(db, &touched) {
                self.emit(LibEvent::Error(e.to_string()));
            }
            if self.cancel.load(Ordering::Relaxed) {
                break;
            }
        }
        tracing::info!(
            "scan: {} folders, {} files, +{} ~{} -{} in {:.0} ms",
            total.folders,
            total.files,
            total.added,
            total.updated,
            total.removed,
            started.elapsed().as_secs_f64() * 1000.0
        );
        self.emit(LibEvent::Scanning {
            active: false,
            root: None,
        });
        self.emit(LibEvent::ScanFinished(total));
        if let Ok(lost) = db.lost_files() {
            self.emit(LibEvent::Lost(lost));
        }
    }

    fn rescan_dirs(&mut self, db: &mut Db, paths: &[PathBuf]) -> Result<()> {
        // Group affected directories by root.
        let mut by_root: Vec<(WatchedFolder, Vec<PathBuf>)> = Vec::new();
        for p in paths {
            let Some(root) = self.root_for(p).cloned() else {
                continue;
            };
            let i = match by_root.iter().position(|(r, _)| r.path == root.path) {
                Some(i) => i,
                None => {
                    by_root.push((root, Vec::new()));
                    by_root.len() - 1
                }
            };
            let dirs = &mut by_root[i].1;
            if !dirs.iter().any(|d| platform::paths_equal(d, p)) {
                dirs.push(p.clone());
            }
        }
        for (root, dirs) in by_root {
            let ch = scanner::scan_dirs(db, &root, &dirs)?;
            let touched = self.send_changes(ch, db);
            self.auto_match_lost(db, &touched)?;
        }
        Ok(())
    }

    fn handle(&mut self, db: &mut Db, cmd: LibCmd) -> Result<()> {
        match cmd {
            LibCmd::SetRoots(roots) => {
                let new: Vec<WatchedFolder> = roots.iter().filter(|r| !self.roots.contains(r)).cloned().collect();
                self.roots = roots;
                self.setup_watcher();
                self.prune_and_scan(db, Some(&new));
            }
            LibCmd::RescanAll => self.prune_and_scan(db, None),
            LibCmd::FsChanged(paths) => {
                for p in paths {
                    // The directory listing that changed: the parent of a file, or a
                    // directory itself (plus its parent for created / removed folders).
                    if p.is_dir() {
                        if let Some(parent) = p.parent() {
                            self.pending.insert(parent.to_path_buf());
                        }
                        self.pending.insert(p);
                    } else if let Some(parent) = p.parent() {
                        self.pending.insert(parent.to_path_buf());
                        if !p.exists() && db.folder_id(&p)?.is_some() {
                            // A removed directory.
                            self.pending.insert(p);
                        }
                    }
                }
                self.last_fs_event = Some(Instant::now());
            }
            LibCmd::SetRating(ids, r) => {
                db.set_rating(&ids, r)?;
                self.emit_files(db, &ids)?;
            }
            LibCmd::SetFavorite(ids, f) => {
                db.set_favorite(&ids, f)?;
                self.emit_files(db, &ids)?;
            }
            LibCmd::SetRotation(id, q) => {
                db.set_rotation(id, q)?;
                self.emit_files(db, &[id])?;
            }
            LibCmd::AddTag(ids, name) => {
                let tag = db.ensure_tag(&name, default_tag_color(&name))?;
                db.add_tag(&ids, tag)?;
                self.emit(LibEvent::Tags(db.tags()?));
                self.emit_files(db, &ids)?;
            }
            LibCmd::RemoveTag(ids, tag) => {
                db.remove_tag(&ids, tag)?;
                self.emit_files(db, &ids)?;
            }
            LibCmd::RenameTag(id, name) => {
                db.rename_tag(id, &name)?;
                self.emit(LibEvent::Tags(db.tags()?));
            }
            LibCmd::SetTagColor(id, c) => {
                db.set_tag_color(id, c)?;
                self.emit(LibEvent::Tags(db.tags()?));
            }
            LibCmd::DeleteTag(id) => {
                db.delete_tag(id)?;
                self.emit(LibEvent::Tags(db.tags()?));
                // Files lose the tag: reload them all (cheap compared to a scan).
                self.emit(load_all(db)?);
            }
            LibCmd::FileMoved { from, to } => self.file_moved(db, &from, &to)?,
            LibCmd::FileDeleted(path) => {
                if let Some(rec) = db.file_by_path(&path)? {
                    Db::delete_file(db.conn(), rec.id)?;
                    self.emit(LibEvent::Changed {
                        upserted: Vec::new(),
                        removed: vec![rec.id],
                        folders: None,
                    });
                }
            }
            LibCmd::ResolveLost { lost, file } => {
                let all = db.lost_files()?;
                if let Some(l) = all.iter().find(|l| l.id == lost) {
                    db.restore_lost(l, file)?;
                    self.emit(LibEvent::Tags(db.tags()?));
                    self.emit_files(db, &[file])?;
                }
                self.emit(LibEvent::Lost(db.lost_files()?));
            }
            LibCmd::DiscardLost(id) => {
                db.delete_lost(id)?;
                self.emit(LibEvent::Lost(db.lost_files()?));
            }
            LibCmd::Shutdown => {}
        }
        Ok(())
    }

    fn emit_files(&self, db: &Db, ids: &[FileId]) -> Result<()> {
        let mut upserted = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(f) = db.file(*id)? {
                upserted.push(f);
            }
        }
        self.emit(LibEvent::Changed {
            upserted,
            removed: Vec::new(),
            folders: None,
        });
        Ok(())
    }

    fn file_moved(&mut self, db: &mut Db, from: &Path, to: &Path) -> Result<()> {
        let Some(rec) = db.file_by_path(from)? else {
            // Not indexed (e.g. opened directly): index the destination if it is watched.
            if let Some(dir) = to.parent() {
                self.pending.insert(dir.to_path_buf());
                self.last_fs_event = Some(Instant::now());
            }
            return Ok(());
        };
        let (Some(dir), Some(name)) = (to.parent(), to.file_name()) else {
            return Ok(());
        };
        if self.root_for(to).is_none() {
            // Moved out of the library.
            Db::delete_file(db.conn(), rec.id)?;
            self.emit(LibEvent::Changed {
                upserted: Vec::new(),
                removed: vec![rec.id],
                folders: None,
            });
            return Ok(());
        }
        let mut folders_changed = false;
        let folder = match db.folder_id(dir)? {
            Some(id) => id,
            None => {
                let parent = dir.parent().map(|p| db.folder_id(p)).transpose()?.flatten();
                folders_changed = true;
                Db::ensure_folder(db.conn(), dir, parent)?
            }
        };
        // Replace a stale record that may already exist at the destination.
        if let Some(existing) = db.file_by_path(to)?
            && existing.id != rec.id
        {
            Db::delete_file(db.conn(), existing.id)?;
        }
        Db::move_file(db.conn(), rec.id, folder, name)?;
        let updated = db.file(rec.id)?;
        self.emit(LibEvent::Changed {
            upserted: updated.into_iter().collect(),
            removed: Vec::new(),
            folders: if folders_changed { Some(db.folders()?) } else { None },
        });
        Ok(())
    }
}

fn load_all(db: &Db) -> Result<LibEvent> {
    Ok(LibEvent::Loaded {
        folders: db.folders()?,
        files: db.all_files()?,
        tags: db.tags()?,
    })
}

/// A pleasant, stable colour for a new tag derived from its name.
pub fn default_tag_color(name: &str) -> [u8; 3] {
    const PALETTE: [[u8; 3]; 8] = [
        [231, 76, 60],
        [230, 126, 34],
        [241, 196, 15],
        [46, 204, 113],
        [26, 188, 156],
        [52, 152, 219],
        [155, 89, 182],
        [236, 112, 160],
    ];
    let h = crate::thumbcache::fnv1a(crate::db::tag_key(name).as_bytes());
    PALETTE[(h % PALETTE.len() as u64) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(path: &Path) {
        let img = glance_imaging::Rgba::filled(8, 8, [1, 2, 3, 255]);
        std::fs::write(path, glance_imaging::thumb::encode_png(&img).unwrap()).unwrap();
    }

    fn wait_for(lib: &Library, mut pred: impl FnMut(&LibEvent) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            for ev in lib.events() {
                if pred(&ev) {
                    return true;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn loads_scans_and_follows_changes() {
        let dir = tempfile::tempdir().unwrap();
        let photos = dir.path().join("photos");
        std::fs::create_dir_all(&photos).unwrap();
        png(&photos.join("a.png"));
        let db = dir.path().join("index.db");
        let lib = Library::start(db.clone(), vec![WatchedFolder::new(photos.clone())], true, || {}).unwrap();
        assert!(wait_for(&lib, |e| matches!(e, LibEvent::Loaded { .. })));
        assert!(wait_for(
            &lib,
            |e| matches!(e, LibEvent::ScanFinished(s) if s.added == 1)
        ));

        // A new file appears without a restart (watcher + debounce).
        png(&photos.join("b.png"));
        assert!(wait_for(&lib, |e| matches!(e, LibEvent::Changed { upserted, .. }
            if upserted.iter().any(|f| f.name == "b.png"))));

        // Rating and rename keep the record.
        let id = Db::open(&db)
            .unwrap()
            .file_by_path(&photos.join("a.png"))
            .unwrap()
            .unwrap()
            .id;
        lib.send(LibCmd::SetRating(vec![id], 5));
        assert!(wait_for(&lib, |e| matches!(e, LibEvent::Changed { upserted, .. }
            if upserted.iter().any(|f| f.id == id && f.rating == 5))));
        std::fs::rename(photos.join("a.png"), photos.join("c.png")).unwrap();
        lib.send(LibCmd::FileMoved {
            from: photos.join("a.png"),
            to: photos.join("c.png"),
        });
        assert!(wait_for(&lib, |e| matches!(e, LibEvent::Changed { upserted, .. }
            if upserted.iter().any(|f| f.id == id && f.name == "c.png" && f.rating == 5))));
        drop(lib);

        // Restart: nothing is re-indexed.
        let lib = Library::start(db, vec![WatchedFolder::new(photos)], false, || {}).unwrap();
        assert!(wait_for(&lib, |e| matches!(e, LibEvent::ScanFinished(s)
            if s.added == 0 && s.updated == 0 && s.removed == 0 && s.files == 2)));
    }

    #[test]
    fn lost_settings_do_not_wipe_the_index() {
        let dir = tempfile::tempdir().unwrap();
        let photos = dir.path().join("photos");
        std::fs::create_dir_all(&photos).unwrap();
        png(&photos.join("a.png"));
        let db = dir.path().join("index.db");
        let lib = Library::start(db.clone(), vec![WatchedFolder::new(photos.clone())], false, || {}).unwrap();
        assert!(wait_for(&lib, |e| matches!(e, LibEvent::ScanFinished(_))));
        let id = Db::open(&db)
            .unwrap()
            .file_by_path(&photos.join("a.png"))
            .unwrap()
            .unwrap()
            .id;
        lib.send(LibCmd::SetRating(vec![id], 5));
        assert!(wait_for(&lib, |e| matches!(e, LibEvent::Changed { upserted, .. }
            if upserted.iter().any(|f| f.id == id && f.rating == 5))));
        drop(lib);

        // Started with an empty folder list (settings lost): the index roots come back.
        let lib = Library::start(db.clone(), Vec::new(), false, || {}).unwrap();
        assert!(wait_for(&lib, |e| matches!(e, LibEvent::RootsRecovered(r)
            if r.len() == 1 && platform::paths_equal(&r[0].path, &photos))));
        assert!(wait_for(&lib, |e| matches!(e, LibEvent::ScanFinished(_))));
        drop(lib);
        let rec = Db::open(&db)
            .unwrap()
            .file_by_path(&photos.join("a.png"))
            .unwrap()
            .unwrap();
        assert_eq!(rec.rating, 5);
    }

    #[test]
    fn files_moved_outside_keep_their_tags() {
        let dir = tempfile::tempdir().unwrap();
        let photos = dir.path().join("photos");
        std::fs::create_dir_all(photos.join("a")).unwrap();
        std::fs::create_dir_all(photos.join("b")).unwrap();
        png(&photos.join("a/x.png"));
        let db = dir.path().join("index.db");
        let lib = Library::start(db.clone(), vec![WatchedFolder::new(photos.clone())], false, || {}).unwrap();
        assert!(wait_for(&lib, |e| matches!(e, LibEvent::ScanFinished(_))));
        let id = Db::open(&db)
            .unwrap()
            .file_by_path(&photos.join("a/x.png"))
            .unwrap()
            .unwrap()
            .id;
        lib.send(LibCmd::AddTag(vec![id], "Отпуск".into()));
        lib.send(LibCmd::SetRating(vec![id], 4));
        assert!(wait_for(&lib, |e| matches!(e, LibEvent::Changed { upserted, .. }
            if upserted.iter().any(|f| f.id == id && f.rating == 4))));
        // Moved by another program (keeps size and mtime), then a rescan.
        std::fs::rename(photos.join("a/x.png"), photos.join("b/x.png")).unwrap();
        lib.send(LibCmd::RescanAll);
        assert!(wait_for(&lib, |e| matches!(e, LibEvent::Changed { upserted, .. }
            if upserted.iter().any(|f| f.name == "x.png" && f.rating == 4 && f.tags.len() == 1))));
        drop(lib);
        let db = Db::open(&db).unwrap();
        assert!(db.lost_files().unwrap().is_empty());
        let rec = db.file_by_path(&photos.join("b/x.png")).unwrap().unwrap();
        assert_eq!(rec.rating, 4);
    }

    #[test]
    fn tag_colors_are_stable() {
        assert_eq!(default_tag_color("Море"), default_tag_color("море"));
    }
}
