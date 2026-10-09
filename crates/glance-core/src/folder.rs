//! Listing the images of a single folder (used by the viewer's filmstrip).

use crate::natsort::natural_cmp;
use crate::settings::SortKey;
use glance_imaging::formats::{FileKind, kind_from_path};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub path: PathBuf,
    pub size: u64,
    /// Modification time, Unix seconds.
    pub modified: i64,
    pub kind: FileKind,
}

impl FileEntry {
    /// Reads metadata of one file; `None` if it is not a supported image.
    pub fn from_path(path: &Path) -> Option<Self> {
        let kind = kind_from_path(path)?;
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() {
            return None;
        }
        Some(Self {
            path: path.to_path_buf(),
            size: meta.len(),
            modified: meta.modified().map(unix_seconds).unwrap_or(0),
            kind,
        })
    }

    pub fn name_lossy(&self) -> std::borrow::Cow<'_, str> {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_else(|| self.path.to_string_lossy())
    }
}

pub fn unix_seconds(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    }
}

/// All supported images directly inside `dir` (not recursive).
pub fn list_folder_images(dir: &Path) -> std::io::Result<Vec<FileEntry>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let Some(kind) = kind_from_path(&path) else {
            continue;
        };
        // DirEntry::metadata does not follow symlinks; follow them for files.
        let meta = match entry.metadata() {
            Ok(m) if m.file_type().is_symlink() => match std::fs::metadata(&path) {
                Ok(m) => m,
                Err(_) => continue,
            },
            Ok(m) => m,
            Err(_) => continue,
        };
        if !meta.is_file() {
            continue;
        }
        out.push(FileEntry {
            path,
            size: meta.len(),
            modified: meta.modified().map(unix_seconds).unwrap_or(0),
            kind,
        });
    }
    Ok(out)
}

/// Sorts entries. `Taken` falls back to the modification time here (no EXIF in this list).
pub fn sort_entries(entries: &mut [FileEntry], key: SortKey, descending: bool) {
    match key {
        SortKey::Name => entries.sort_by(|a, b| natural_cmp(&a.name_lossy(), &b.name_lossy())),
        SortKey::Modified | SortKey::Taken => entries.sort_by(|a, b| {
            a.modified
                .cmp(&b.modified)
                .then_with(|| natural_cmp(&a.name_lossy(), &b.name_lossy()))
        }),
        SortKey::Size => entries.sort_by(|a, b| {
            a.size
                .cmp(&b.size)
                .then_with(|| natural_cmp(&a.name_lossy(), &b.name_lossy()))
        }),
    }
    if descending {
        entries.reverse();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_only_images_naturally_sorted() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["img10.jpg", "img2.png", "notes.txt", "img1.GIF"] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        std::fs::create_dir(dir.path().join("sub.jpg")).unwrap();
        let mut v = list_folder_images(dir.path()).unwrap();
        sort_entries(&mut v, SortKey::Name, false);
        let names: Vec<String> = v.iter().map(|e| e.name_lossy().into_owned()).collect();
        assert_eq!(names, vec!["img1.GIF", "img2.png", "img10.jpg"]);
        sort_entries(&mut v, SortKey::Name, true);
        assert_eq!(v[0].name_lossy(), "img10.jpg");
    }
}
