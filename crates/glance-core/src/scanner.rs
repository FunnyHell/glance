//! Incremental indexing of watched folders.
//!
//! Only size and modification time are compared with the index. New and changed files get
//! their dimensions and capture date read (headers only, in parallel); vanished files are
//! removed, and their user data is kept as "lost" for later matching.

use crate::Result;
use crate::db::{Db, DiskFile, FileMeta, FileRec, FolderId, FolderRec};
use crate::folder::unix_seconds;
use crate::platform::{self, is_hidden, path_key, path_starts_with};
use crate::settings::WatchedFolder;
use glance_imaging::formats::kind_from_path;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Totals of one scan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanStats {
    pub folders: usize,
    pub files: usize,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
}

impl ScanStats {
    pub fn merge(&mut self, o: &ScanStats) {
        self.folders += o.folders;
        self.files += o.files;
        self.added += o.added;
        self.updated += o.updated;
        self.removed += o.removed;
    }
}

/// Changes produced by a scan, for updating the UI without reloading everything.
#[derive(Clone, Debug, Default)]
pub struct ScanChanges {
    pub stats: ScanStats,
    pub upserted: Vec<FileRec>,
    pub removed: Vec<crate::db::FileId>,
    pub folders_changed: bool,
}

/// Reads metadata needed by the index: oriented dimensions and capture date.
/// Only headers are read, never the compressed image data.
/// [`read_meta`], or nothing once `cancel` is set (the result is then thrown away).
fn read_meta_unless(path: &Path, cancel: &AtomicBool) -> FileMeta {
    if cancel.load(Ordering::Relaxed) {
        return FileMeta::default();
    }
    read_meta(path)
}

pub fn read_meta(path: &Path) -> FileMeta {
    match glance_imaging::decode::header_info(path) {
        Ok((width, height, exif)) => FileMeta {
            width,
            height,
            taken: exif.and_then(|e| e.date_taken),
        },
        Err(_) => FileMeta::default(),
    }
}

/// Thread pool for metadata reads (I/O bound, kept apart from CPU work).
fn io_pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .thread_name(|i| format!("scan-io-{i}"))
            .build()
            .ok()
    })
    .as_ref()
}

/// Directories are processed in chunks of about this many files, so that results reach the
/// UI while a large folder is still being indexed.
const CHUNK_FILES: usize = 1000;

/// One directory as found on disk.
struct DirListing {
    path: PathBuf,
    files: Vec<DiskFile>,
}

fn is_excluded(path: &Path, root: &WatchedFolder) -> bool {
    root.excludes.iter().any(|e| path_starts_with(path, e))
}

/// Lists image files of one directory (not recursive).
fn list_dir(dir: &Path) -> std::io::Result<(Vec<DiskFile>, Vec<PathBuf>)> {
    let mut files = Vec::new();
    let mut subdirs = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let Ok(ft) = entry.file_type() else { continue };
        let path = entry.path();
        if ft.is_dir() {
            subdirs.push(path);
            continue;
        }
        // .ico files are application and shortcut icons, not pictures: the viewer opens them
        // directly, but the library leaves them out.
        if !kind_from_path(&path).is_some_and(|k| k != glance_imaging::formats::FileKind::Ico) {
            continue;
        }
        let meta = if ft.is_symlink() {
            match std::fs::metadata(&path) {
                Ok(m) if m.is_file() => m,
                _ => continue,
            }
        } else {
            match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            }
        };
        files.push(DiskFile {
            name: entry.file_name(),
            size: meta.len(),
            mtime: meta.modified().map(unix_seconds).unwrap_or(0),
        });
    }
    Ok((files, subdirs))
}

/// Walks a watched folder. Hidden directories are skipped unless they are the root itself;
/// symlinked directories are not followed (no cycles).
fn walk(root: &WatchedFolder, cancel: &AtomicBool) -> Vec<DirListing> {
    let mut out = Vec::new();
    let mut stack = vec![root.path.clone()];
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok((files, subdirs)) = list_dir(&dir) else {
            continue;
        };
        if root.recursive {
            for s in subdirs {
                if is_hidden(&s) || is_excluded(&s, root) || platform::is_system_dir(&s) {
                    continue;
                }
                stack.push(s);
            }
        }
        out.push(DirListing { path: dir, files });
    }
    out
}

/// Scans one watched folder against the index. `on_changes` receives results chunk by chunk.
pub fn scan_root(
    db: &mut Db,
    root: &WatchedFolder,
    cancel: &AtomicBool,
    mut on_changes: impl FnMut(ScanChanges, &Db),
) -> Result<ScanStats> {
    let mut stats = ScanStats::default();
    if !root.path.is_dir() {
        // Unplugged drive or deleted folder: keep the index as is, it may come back.
        return Ok(stats);
    }
    let mut listings = walk(root, cancel);
    if cancel.load(Ordering::Relaxed) {
        return Ok(stats);
    }
    // Parents before children so parent ids exist when a child chunk is written.
    listings.sort_by_key(|l| l.path.components().count());
    let seen: HashSet<Vec<u8>> = listings.iter().map(|l| path_key(&l.path)).collect();
    let mut chunk = Vec::new();
    let mut chunk_files = 0;
    let mut iter = listings.into_iter().peekable();
    while let Some(l) = iter.next() {
        chunk_files += l.files.len();
        chunk.push(l);
        if chunk_files >= CHUNK_FILES || iter.peek().is_none() {
            let ch = apply_listings(db, root, std::mem::take(&mut chunk), cancel)?;
            stats.merge(&ch.stats);
            on_changes(ch, db);
            chunk_files = 0;
            if cancel.load(Ordering::Relaxed) {
                return Ok(stats);
            }
        }
    }
    let ch = prune_missing_folders(db, root, &seen)?;
    stats.merge(&ch.stats);
    on_changes(ch, db);
    Ok(stats)
}

/// Rescans single directories (after file system events). Subdirectories are walked only if
/// they are not in the index yet.
pub fn scan_dirs(db: &mut Db, root: &WatchedFolder, dirs: &[PathBuf]) -> Result<ScanChanges> {
    let mut listings = Vec::new();
    let mut gone = Vec::new();
    for d in dirs {
        if !path_starts_with(d, &root.path) || is_excluded(d, root) {
            continue;
        }
        if !d.is_dir() {
            gone.push(d.clone());
            continue;
        }
        let Ok((files, subdirs)) = list_dir(d) else { continue };
        listings.push(DirListing { path: d.clone(), files });
        if root.recursive {
            for s in subdirs {
                if db.folder_id(&s)?.is_none() && !is_hidden(&s) && !is_excluded(&s, root) {
                    let sub = WatchedFolder {
                        path: s,
                        recursive: true,
                        excludes: root.excludes.clone(),
                    };
                    listings.extend(walk(&sub, &AtomicBool::new(false)));
                }
            }
        }
    }
    let mut changes = apply_listings(db, root, listings, &AtomicBool::new(false))?;
    for g in gone {
        if let Some(id) = db.folder_id(&g)? {
            let removed = remove_folder_tree(db, id)?;
            changes.stats.removed += removed.len();
            changes.removed.extend(removed);
            changes.folders_changed = true;
        }
    }
    Ok(changes)
}

/// Removes a folder subtree from the index, remembering user data of its files.
pub fn remove_folder_tree(db: &mut Db, id: FolderId) -> Result<Vec<crate::db::FileId>> {
    let folders = db.folders()?;
    let mut ids = vec![id];
    let mut i = 0;
    while i < ids.len() {
        let cur = ids[i];
        ids.extend(folders.iter().filter(|f| f.parent == Some(cur)).map(|f| f.id));
        i += 1;
    }
    let now = unix_seconds(std::time::SystemTime::now());
    let tx = db.transaction()?;
    let mut removed = Vec::new();
    for fid in &ids {
        for f in Db::stored_files(&tx, *fid)? {
            Db::remember_lost(&tx, f.id, now)?;
            removed.push(f.id);
        }
    }
    Db::delete_folder(&tx, id)?;
    tx.commit()?;
    Ok(removed)
}

fn parent_folder_id(known: &HashMap<Vec<u8>, FolderId>, path: &Path, root: &Path) -> Option<FolderId> {
    if platform::paths_equal(path, root) {
        return None;
    }
    path.parent().and_then(|p| known.get(&path_key(p)).copied())
}

fn apply_listings(
    db: &mut Db,
    root: &WatchedFolder,
    mut listings: Vec<DirListing>,
    cancel: &AtomicBool,
) -> Result<ScanChanges> {
    // Parents before children so parent ids exist.
    listings.sort_by_key(|l| l.path.components().count());
    let existing: Vec<FolderRec> = db.folders()?;
    let mut known: HashMap<Vec<u8>, FolderId> = existing.iter().map(|f| (path_key(&f.path), f.id)).collect();
    let mut changes = ScanChanges::default();

    // Work out what changed per directory before touching the database.
    struct DirWork {
        folder: Option<FolderId>,
        path: PathBuf,
        to_index: Vec<DiskFile>,
        to_remove: Vec<crate::db::FileId>,
        seen: usize,
    }
    let mut work = Vec::with_capacity(listings.len());
    for l in listings {
        let folder = known.get(&path_key(&l.path)).copied();
        let stored: HashMap<Vec<u8>, crate::db::StoredFile> = match folder {
            Some(id) => Db::stored_files(db.conn(), id)?
                .into_iter()
                .map(|s| (s.name_key.clone(), s))
                .collect(),
            None => HashMap::new(),
        };
        let mut seen_keys = HashSet::with_capacity(l.files.len());
        let mut to_index = Vec::new();
        for f in &l.files {
            let key = path_key(Path::new(&f.name));
            match stored.get(&key) {
                Some(s) if s.size == f.size && s.mtime == f.mtime => {}
                _ => to_index.push(f.clone()),
            }
            seen_keys.insert(key);
        }
        let to_remove = stored
            .values()
            .filter(|s| !seen_keys.contains(&s.name_key))
            .map(|s| s.id)
            .collect();
        work.push(DirWork {
            folder,
            path: l.path,
            to_index,
            to_remove,
            seen: l.files.len(),
        });
    }

    // Read metadata of new / changed files in parallel (headers only).
    let jobs: Vec<(usize, PathBuf)> = work
        .iter()
        .enumerate()
        .flat_map(|(i, w)| w.to_index.iter().map(move |f| (i, w.path.join(&f.name))))
        .collect();
    // A dedicated pool: header reads block on disk I/O and must not occupy the global
    // rayon pool that the editor and decoders use for CPU work.
    let metas: Vec<FileMeta> = match io_pool() {
        Some(pool) => pool.install(|| jobs.par_iter().map(|(_, p)| read_meta_unless(p, cancel)).collect()),
        None => jobs.iter().map(|(_, p)| read_meta_unless(p, cancel)).collect(),
    };
    // Stopped half-way: write nothing, the next scan picks the batch up again.
    if cancel.load(Ordering::Relaxed) {
        return Ok(ScanChanges::default());
    }
    let mut meta_iter = metas.into_iter();

    let now = unix_seconds(std::time::SystemTime::now());
    let tx = db.transaction()?;
    let mut touched: Vec<crate::db::FileId> = Vec::new();
    for w in &mut work {
        changes.stats.folders += 1;
        changes.stats.files += w.seen;
        let folder = match w.folder {
            Some(id) => id,
            None => {
                let parent = parent_folder_id(&known, &w.path, &root.path);
                let id = Db::ensure_folder(&tx, &w.path, parent)?;
                known.insert(path_key(&w.path), id);
                changes.folders_changed = true;
                id
            }
        };
        let existed: HashSet<Vec<u8>> = if w.folder.is_some() {
            Db::stored_files(&tx, folder)?.into_iter().map(|s| s.name_key).collect()
        } else {
            HashSet::new()
        };
        for f in &w.to_index {
            let meta = meta_iter.next().unwrap_or_default();
            if existed.contains(&path_key(Path::new(&f.name))) {
                changes.stats.updated += 1;
            } else {
                changes.stats.added += 1;
            }
            touched.push(Db::upsert_file(&tx, folder, f, meta)?);
        }
        for id in &w.to_remove {
            Db::remember_lost(&tx, *id, now)?;
            Db::delete_file(&tx, *id)?;
            changes.stats.removed += 1;
            changes.removed.push(*id);
        }
    }

    tx.commit()?;
    for id in touched {
        if let Some(rec) = db.file(id)? {
            changes.upserted.push(rec);
        }
    }
    Ok(changes)
}

/// After a full walk: drops indexed folders under this root that no longer exist on disk.
fn prune_missing_folders(db: &mut Db, root: &WatchedFolder, seen: &HashSet<Vec<u8>>) -> Result<ScanChanges> {
    let mut changes = ScanChanges::default();
    let now = unix_seconds(std::time::SystemTime::now());
    let existing = db.folders()?;
    let tx = db.transaction()?;
    for f in &existing {
        if path_starts_with(&f.path, &root.path)
            && !seen.contains(&path_key(&f.path))
            && !f.path.is_dir()
            && !is_excluded(&f.path, root)
        {
            for s in Db::stored_files(&tx, f.id)? {
                Db::remember_lost(&tx, s.id, now)?;
                changes.removed.push(s.id);
                changes.stats.removed += 1;
            }
            Db::delete_folder(&tx, f.id)?;
            changes.folders_changed = true;
        }
    }
    tx.commit()?;
    Ok(changes)
}

/// Removes index entries of folders that are no longer watched (or became excluded).
pub fn prune_unwatched(db: &mut Db, roots: &[WatchedFolder]) -> Result<Vec<crate::db::FileId>> {
    let folders = db.folders()?;
    let mut removed = Vec::new();
    for f in folders {
        let covered = roots.iter().any(|r| {
            let inside = if r.recursive {
                path_starts_with(&f.path, &r.path)
            } else {
                platform::paths_equal(&f.path, &r.path)
            };
            inside && !is_excluded(&f.path, r)
        });
        if !covered && db.folder_id(&f.path)?.is_some() {
            removed.extend(remove_folder_tree(db, f.id)?);
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(path: &Path, w: u32, h: u32) {
        let img = glance_imaging::Rgba::filled(w, h, [1, 2, 3, 255]);
        std::fs::write(path, glance_imaging::thumb::encode_png(&img).unwrap()).unwrap();
    }

    /// Full scan collecting all chunks into one set of changes.
    fn scan_all(db: &mut Db, root: &WatchedFolder) -> ScanChanges {
        let mut all = ScanChanges::default();
        let stats = scan_root(db, root, &AtomicBool::new(false), |ch, _| {
            all.upserted.extend(ch.upserted);
            all.removed.extend(ch.removed);
            all.folders_changed |= ch.folders_changed;
        })
        .unwrap();
        all.stats = stats;
        all
    }

    fn setup() -> (tempfile::TempDir, WatchedFolder) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("photos");
        std::fs::create_dir_all(root.join("2020/summer")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        png(&root.join("a.png"), 40, 30);
        png(&root.join("2020/b.png"), 10, 20);
        png(&root.join("2020/summer/c.png"), 5, 5);
        png(&root.join(".hidden/d.png"), 5, 5);
        std::fs::write(root.join("notes.txt"), "x").unwrap();
        (dir, WatchedFolder::new(root))
    }

    #[test]
    fn initial_scan_indexes_everything_visible() {
        let (_dir, root) = setup();
        let mut db = Db::open_in_memory().unwrap();
        let ch = scan_all(&mut db, &root);
        assert_eq!(ch.stats.added, 3);
        assert_eq!(ch.stats.folders, 3);
        let files = db.all_files().unwrap();
        assert_eq!(files.len(), 3);
        let a = files.iter().find(|f| f.name == "a.png").unwrap();
        assert_eq!((a.width, a.height), (40, 30));
        // Folder tree has parents.
        let folders = db.folders().unwrap();
        let summer = folders.iter().find(|f| f.path.ends_with("summer")).unwrap();
        assert!(summer.parent.is_some());
    }

    #[test]
    fn rescan_without_changes_does_nothing() {
        let (_dir, root) = setup();
        let mut db = Db::open_in_memory().unwrap();
        scan_all(&mut db, &root);
        let ch = scan_all(&mut db, &root);
        assert_eq!((ch.stats.added, ch.stats.updated, ch.stats.removed), (0, 0, 0));
        assert!(ch.upserted.is_empty());
    }

    #[test]
    fn changes_are_detected() {
        let (_dir, root) = setup();
        let mut db = Db::open_in_memory().unwrap();
        scan_all(&mut db, &root);
        png(&root.path.join("new.png"), 7, 7);
        std::fs::remove_file(root.path.join("2020/b.png")).unwrap();
        png(&root.path.join("a.png"), 41, 30);
        std::fs::remove_dir_all(root.path.join("2020/summer")).unwrap();
        let ch = scan_all(&mut db, &root);
        assert_eq!(ch.stats.added, 1);
        assert_eq!(ch.stats.updated, 1);
        assert_eq!(ch.stats.removed, 2);
        let names: HashSet<String> = db.all_files().unwrap().into_iter().map(|f| f.name).collect();
        assert_eq!(names, HashSet::from(["a.png".to_string(), "new.png".to_string()]));
        assert!(db.folders().unwrap().iter().all(|f| !f.path.ends_with("summer")));
    }

    #[test]
    fn single_directory_rescan() {
        let (_dir, root) = setup();
        let mut db = Db::open_in_memory().unwrap();
        scan_all(&mut db, &root);
        std::fs::create_dir_all(root.path.join("2020/new_sub")).unwrap();
        png(&root.path.join("2020/new_sub/x.png"), 3, 3);
        png(&root.path.join("2020/y.png"), 3, 3);
        let ch = scan_dirs(&mut db, &root, &[root.path.join("2020")]).unwrap();
        assert_eq!(ch.stats.added, 2);
        assert_eq!(db.all_files().unwrap().len(), 5);
    }

    #[test]
    fn icons_are_not_indexed() {
        let (_dir, root) = setup();
        png(&root.path.join("app.ico"), 32, 32);
        let mut db = Db::open_in_memory().unwrap();
        scan_all(&mut db, &root);
        assert!(db.all_files().unwrap().iter().all(|f| f.name != "app.ico"));
    }

    #[test]
    fn excludes_and_non_recursive_roots() {
        let (_dir, mut root) = setup();
        root.excludes.push(root.path.join("2020"));
        let mut db = Db::open_in_memory().unwrap();
        scan_all(&mut db, &root);
        assert_eq!(db.all_files().unwrap().len(), 1);
        root.excludes.clear();
        root.recursive = false;
        let mut db = Db::open_in_memory().unwrap();
        scan_all(&mut db, &root);
        assert_eq!(db.all_files().unwrap().len(), 1);
    }

    #[test]
    fn pruning_removed_roots() {
        let (_dir, root) = setup();
        let mut db = Db::open_in_memory().unwrap();
        scan_all(&mut db, &root);
        let removed = prune_unwatched(&mut db, &[]).unwrap();
        assert_eq!(removed.len(), 3);
        assert!(db.all_files().unwrap().is_empty());
    }
}
