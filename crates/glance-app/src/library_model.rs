//! The UI-side mirror of the index, updated from [`LibEvent`]s.

use glance_core::db::{FileId, FileRec, FolderId, FolderRec, LostFile, TagId, TagRec};
use glance_core::folder::FileEntry;
use glance_core::library::LibEvent;
use glance_core::natsort::natural_cmp;
use glance_core::platform;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct LibraryModel {
    pub folders: HashMap<FolderId, FolderRec>,
    /// Children per parent (None = top level), sorted naturally by name.
    pub children: HashMap<Option<FolderId>, Vec<FolderId>>,
    pub files: HashMap<FileId, FileRec>,
    /// Files per folder.
    pub by_folder: HashMap<FolderId, Vec<FileId>>,
    /// Files per folder including subfolders (the tree asks for it every frame).
    recursive: HashMap<FolderId, usize>,
    by_path: HashMap<Vec<u8>, FileId>,
    pub tags: Vec<TagRec>,
    pub lost: Vec<LostFile>,
    pub loaded: bool,
    pub scanning: Option<PathBuf>,
    /// Incremented on every change; views cache on it.
    pub revision: u64,
    pub watch_limit: bool,
    pub last_error: Option<String>,
}

impl LibraryModel {
    /// Applies several events; the derived indexes are rebuilt once at the end (a scan
    /// delivers many small batches per frame).
    pub fn apply_batch(&mut self, events: impl IntoIterator<Item = LibEvent>) {
        let mut reindex = false;
        for ev in events {
            reindex |= matches!(ev, LibEvent::Loaded { .. } | LibEvent::Changed { .. });
            self.apply_one(ev);
        }
        if reindex {
            self.rebuild_by_folder();
            self.rebuild_counts();
        }
    }

    fn apply_one(&mut self, ev: LibEvent) {
        match ev {
            LibEvent::Loaded { folders, files, tags } => {
                self.files.clear();
                self.by_path.clear();
                for f in files {
                    self.insert_file(f);
                }
                self.set_folders(folders);
                self.tags = tags;
                self.loaded = true;
            }
            LibEvent::Changed {
                upserted,
                removed,
                folders,
            } => {
                for id in removed {
                    if let Some(f) = self.files.remove(&id) {
                        self.by_path.remove(&platform::path_key(&f.path));
                    }
                }
                for f in upserted {
                    if let Some(old) = self.files.get(&f.id) {
                        let key = platform::path_key(&old.path);
                        self.by_path.remove(&key);
                    }
                    self.insert_file(f);
                }
                if let Some(folders) = folders {
                    self.set_folders(folders);
                }
            }
            LibEvent::Tags(tags) => self.tags = tags,
            LibEvent::Lost(lost) => self.lost = lost,
            LibEvent::Scanning { active, root } => {
                self.scanning = if active {
                    root.or_else(|| Some(PathBuf::new()))
                } else {
                    None
                };
            }
            LibEvent::ScanFinished(_) => {}
            LibEvent::WatchLimit => self.watch_limit = true,
            LibEvent::RootsRecovered(_) => {}
            LibEvent::Unavailable(e) => {
                tracing::warn!("library unavailable: {e}");
                self.last_error = Some(e);
            }
            LibEvent::Error(e) => {
                tracing::warn!("library: {e}");
                self.last_error = Some(e);
            }
        }
        self.revision += 1;
    }

    fn insert_file(&mut self, f: FileRec) {
        self.by_path.insert(platform::path_key(&f.path), f.id);
        self.files.insert(f.id, f);
    }

    fn set_folders(&mut self, folders: Vec<FolderRec>) {
        self.folders = folders.into_iter().map(|f| (f.id, f)).collect();
        let mut children: HashMap<Option<FolderId>, Vec<FolderId>> = HashMap::new();
        for f in self.folders.values() {
            let parent = f.parent.filter(|p| self.folders.contains_key(p));
            children.entry(parent).or_default().push(f.id);
        }
        for list in children.values_mut() {
            list.sort_by(|a, b| natural_cmp(&self.folder_name(*a), &self.folder_name(*b)));
        }
        self.children = children;
    }

    fn rebuild_by_folder(&mut self) {
        self.by_folder.clear();
        for f in self.files.values() {
            self.by_folder.entry(f.folder).or_default().push(f.id);
        }
    }

    /// Sums the file counts bottom-up in one walk over the tree.
    fn rebuild_counts(&mut self) {
        self.recursive.clear();
        // Depth-first order; children are summed into their parents in reverse.
        let mut order = Vec::with_capacity(self.folders.len());
        let mut stack: Vec<FolderId> = self.children.get(&None).cloned().unwrap_or_default();
        while let Some(id) = stack.pop() {
            order.push(id);
            if let Some(c) = self.children.get(&Some(id)) {
                stack.extend_from_slice(c);
            }
        }
        for &id in order.iter().rev() {
            let own = self.by_folder.get(&id).map_or(0, Vec::len);
            let below: usize = self.children.get(&Some(id)).map_or(0, |c| {
                c.iter().map(|k| self.recursive.get(k).copied().unwrap_or(0)).sum()
            });
            self.recursive.insert(id, own + below);
        }
    }

    pub fn folder_name(&self, id: FolderId) -> String {
        self.folders
            .get(&id)
            .map(|f| platform::display_name(&f.path))
            .unwrap_or_default()
    }

    pub fn file_by_path(&self, path: &Path) -> Option<&FileRec> {
        self.by_path
            .get(&platform::path_key(path))
            .and_then(|id| self.files.get(id))
    }

    /// The folder and all its descendants.
    pub fn subtree(&self, id: FolderId) -> Vec<FolderId> {
        let mut out = vec![id];
        let mut i = 0;
        while i < out.len() {
            if let Some(c) = self.children.get(&Some(out[i])) {
                out.extend_from_slice(c);
            }
            i += 1;
        }
        out
    }

    /// Number of files in a folder including subfolders.
    pub fn count_recursive(&self, id: FolderId) -> usize {
        self.recursive.get(&id).copied().unwrap_or(0)
    }

    pub fn tag(&self, id: TagId) -> Option<&TagRec> {
        self.tags.iter().find(|t| t.id == id)
    }
}

/// Converts index records into the viewer's file list.
pub fn entries(model: &LibraryModel, ids: &[FileId]) -> Vec<FileEntry> {
    ids.iter()
        .filter_map(|id| model.files.get(id))
        .map(|f| FileEntry {
            path: f.path.clone(),
            size: f.size,
            modified: f.mtime,
            kind: f.kind,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(id: FolderId, parent: Option<FolderId>) -> FolderRec {
        FolderRec {
            id,
            path: PathBuf::from(format!("/f{id}")),
            parent,
        }
    }

    fn file(id: FileId, folder: FolderId) -> FileRec {
        FileRec {
            id,
            folder,
            path: PathBuf::from(format!("/f{folder}/{id}.jpg")),
            name: format!("{id}.jpg"),
            size: 1,
            mtime: 0,
            width: 1,
            height: 1,
            taken: None,
            kind: glance_imaging::formats::FileKind::Jpeg,
            rating: 0,
            favorite: false,
            rotation: 0,
            tags: Vec::new(),
        }
    }

    #[test]
    fn recursive_counts_add_up() {
        let mut m = LibraryModel::default();
        m.apply_batch([LibEvent::Loaded {
            // 1 ─ 2 ─ 3, and 4 on its own.
            folders: vec![folder(1, None), folder(2, Some(1)), folder(3, Some(2)), folder(4, None)],
            files: vec![file(10, 1), file(11, 2), file(12, 3), file(13, 3), file(14, 4)],
            tags: Vec::new(),
        }]);
        assert_eq!(m.count_recursive(1), 4);
        assert_eq!(m.count_recursive(2), 3);
        assert_eq!(m.count_recursive(3), 2);
        assert_eq!(m.count_recursive(4), 1);
        m.apply_batch([LibEvent::Changed {
            upserted: Vec::new(),
            removed: vec![12],
            folders: None,
        }]);
        assert_eq!(m.count_recursive(1), 3);
    }
}
