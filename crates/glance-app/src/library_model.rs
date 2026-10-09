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
    pub fn apply(&mut self, ev: LibEvent) {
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
                self.rebuild_by_folder();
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
                self.rebuild_by_folder();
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
        self.subtree(id)
            .iter()
            .map(|f| self.by_folder.get(f).map_or(0, Vec::len))
            .sum()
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
