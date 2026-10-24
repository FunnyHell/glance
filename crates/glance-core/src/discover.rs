//! "Find folders with images on disks": a fast walk over names and sizes, with heuristics
//! that skip junk, system and game/SDK directories. Only image headers are ever read.

use crate::platform::{self, filesystem_id, is_hidden, is_system_dir};
use glance_imaging::formats::kind_from_path;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug)]
pub struct DiscoverOptions {
    /// Minimum number of real (non-icon) images for a folder to be offered.
    pub min_images: u32,
    /// Images up to this long side are icons.
    pub icon_max_px: u32,
    /// Images up to this size are icons.
    pub icon_max_bytes: u64,
    /// Stay on the file system of each root (do not descend into other mounts).
    pub same_filesystem: bool,
}

impl Default for DiscoverOptions {
    fn default() -> Self {
        Self {
            min_images: 10,
            icon_max_px: 64,
            icon_max_bytes: 8 * 1024,
            same_filesystem: true,
        }
    }
}

/// A folder worth offering to the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub path: PathBuf,
    pub images: u32,
    /// Up to three sample images for previews.
    pub samples: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
pub enum DiscoverEvent {
    Progress { dirs: u64, current: PathBuf },
    Found(Candidate),
    Done { dirs: u64, cancelled: bool },
}

/// Directory names that never contain a photo collection.
const JUNK_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    ".svn",
    ".hg",
    "target",
    "venv",
    ".venv",
    "site-packages",
    "__pycache__",
    ".tox",
    ".mypy_cache",
    ".gradle",
    ".idea",
    ".vs",
    "bower_components",
    ".cargo",
    ".rustup",
    ".npm",
    ".nuget",
    "steamapps",
    "steamlibrary",
    "epic games",
    "gog games",
    "origin games",
    "windows kits",
    "android",
    "sdk",
    "sdks",
];

/// File extensions typical of games and SDK assets.
const ASSET_EXTS: &[&str] = &[
    "dds", "tga", "pak", "uasset", "umap", "vpk", "bsa", "ba2", "unity3d", "assets", "bundle", "ktx", "ktx2", "pvr",
    "xnb", "pck", "wad", "vtf", "mip", "rpf",
];

const PROGRAM_EXTS: &[&str] = &["dll", "exe", "so", "pyd", "jar"];

/// True for directories whose name alone says "skip".
pub fn is_junk_dir_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    JUNK_DIRS.contains(&lower.as_str())
}

/// File type counts of one directory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirStats {
    pub images: u32,
    /// Images counted as icons (tiny files or tiny dimensions).
    pub icons: u32,
    pub assets: u32,
    pub programs: u32,
    pub other: u32,
}

impl DirStats {
    pub fn real_images(&self) -> u32 {
        self.images - self.icons
    }
}

/// Game / SDK texture folders: asset files next to images, or program binaries with many
/// small images (installed applications).
pub fn looks_like_assets(s: &DirStats) -> bool {
    if s.assets >= 3 {
        return true;
    }
    if s.programs >= 3 {
        return true;
    }
    s.programs >= 1 && s.images > 20 && s.icons * 2 > s.images
}

/// A folder is offered when it has enough real images and does not look like assets.
pub fn is_candidate(s: &DirStats, opts: &DiscoverOptions) -> bool {
    !looks_like_assets(s) && s.real_images() >= opts.min_images
}

/// Classifies an image as an icon by size, reading the header only when needed.
pub fn is_icon(path: &Path, size: u64, opts: &DiscoverOptions) -> bool {
    if kind_from_path(path) == Some(glance_imaging::formats::FileKind::Ico) || size <= opts.icon_max_bytes {
        return true;
    }
    // Anything larger than this is not an icon in practice; skip reading the header.
    if size > 128 * 1024 {
        return false;
    }
    match glance_imaging::decode::dimensions(path) {
        Ok((w, h)) => w.max(h) <= opts.icon_max_px,
        Err(_) => true,
    }
}

/// Picks up to three items spread over the list, deterministically "random" per folder.
pub fn pick_samples(items: &[PathBuf], seed: u64) -> Vec<PathBuf> {
    if items.len() <= 3 {
        return items.to_vec();
    }
    let mut x = seed | 1;
    let mut out: Vec<PathBuf> = Vec::new();
    let mut guard = 0;
    while out.len() < 3 && guard < 64 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let p = &items[(x % items.len() as u64) as usize];
        if !out.contains(p) {
            out.push(p.clone());
        }
        guard += 1;
    }
    out
}

/// Counts real pictures (not icons) under `dir`, giving up after `max_entries` directory
/// entries so that huge trees do not stall the caller.
pub fn count_images(dir: &Path, opts: &DiscoverOptions, cancel: &AtomicBool, max_entries: usize) -> u32 {
    let mut stack = vec![dir.to_path_buf()];
    let (mut n, mut seen) = (0u32, 0usize);
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > max_entries || cancel.load(Ordering::Relaxed) {
                return n;
            }
            let Ok(ft) = e.file_type() else { continue };
            let p = e.path();
            if ft.is_dir() {
                if !ft.is_symlink() && !is_hidden(&p) && !is_junk_dir_name(&e.file_name().to_string_lossy()) {
                    stack.push(p);
                }
            } else if kind_from_path(&p).is_some() {
                let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                if !is_icon(&p, size, opts) {
                    n += 1;
                }
            }
        }
    }
    n
}

/// Walks `roots` and reports candidate folders. Blocking; run it on a background thread.
pub fn discover(
    roots: &[PathBuf],
    opts: &DiscoverOptions,
    cancel: &AtomicBool,
    mut on_event: impl FnMut(DiscoverEvent),
) {
    let mut dirs = 0u64;
    for root in roots {
        let root_fs = filesystem_id(root);
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                on_event(DiscoverEvent::Done { dirs, cancelled: true });
                return;
            }
            dirs += 1;
            if dirs.is_multiple_of(200) {
                on_event(DiscoverEvent::Progress {
                    dirs,
                    current: dir.clone(),
                });
            }
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let mut stats = DirStats::default();
            let mut images = Vec::new();
            let mut subdirs = Vec::new();
            for entry in rd.flatten() {
                let Ok(ft) = entry.file_type() else { continue };
                let path = entry.path();
                if ft.is_symlink() {
                    // Never follow links: protects against cycles.
                    continue;
                }
                if ft.is_dir() {
                    subdirs.push(path);
                    continue;
                }
                let ext = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                if kind_from_path(&path).is_some() {
                    stats.images += 1;
                    let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    if is_icon(&path, size, opts) {
                        stats.icons += 1;
                    } else {
                        images.push(path);
                    }
                } else if ASSET_EXTS.contains(&ext.as_str()) {
                    stats.assets += 1;
                } else if PROGRAM_EXTS.contains(&ext.as_str()) {
                    stats.programs += 1;
                } else {
                    stats.other += 1;
                }
            }
            if looks_like_assets(&stats) {
                // Installed programs and games: skip the whole subtree.
                continue;
            }
            if is_candidate(&stats, opts) {
                let seed = crate::thumbcache::fnv1a(&platform::path_to_bytes(&dir));
                on_event(DiscoverEvent::Found(Candidate {
                    samples: pick_samples(&images, seed),
                    path: dir.clone(),
                    images: stats.real_images(),
                }));
            }
            for s in subdirs {
                let name = s
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if is_junk_dir_name(&name) || is_hidden(&s) || is_system_dir(&s) {
                    continue;
                }
                if opts.same_filesystem && root_fs.is_some() && filesystem_id(&s) != root_fs {
                    continue;
                }
                stack.push(s);
            }
        }
    }
    on_event(DiscoverEvent::Done { dirs, cancelled: false });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> DiscoverOptions {
        DiscoverOptions {
            min_images: 3,
            ..Default::default()
        }
    }

    #[test]
    fn documents_and_icons_are_not_pictures() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("manual.pdf"), b"%PDF-1.4").unwrap();
        std::fs::write(dir.path().join("app.ico"), [0u8; 4000]).unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub").join("notes.txt"), b"x").unwrap();
        let cancel = AtomicBool::new(false);
        assert_eq!(count_images(dir.path(), &opts(), &cancel, 1000), 0);
        // A real picture deeper down is found.
        let img = glance_imaging::Rgba::filled(400, 300, [10, 20, 30, 255]);
        let png = glance_imaging::thumb::encode_png(&img).unwrap();
        let mut big = png.clone();
        big.resize(png.len().max(20_000), 0);
        std::fs::write(dir.path().join("sub").join("photo.png"), &big).unwrap();
        assert_eq!(count_images(dir.path(), &opts(), &cancel, 1000), 1);
    }

    #[test]
    fn junk_names() {
        assert!(is_junk_dir_name("node_modules"));
        assert!(is_junk_dir_name("SteamApps"));
        assert!(!is_junk_dir_name("Фото 2020"));
    }

    #[test]
    fn asset_heuristics() {
        let game = DirStats {
            images: 200,
            icons: 50,
            assets: 10,
            ..Default::default()
        };
        assert!(looks_like_assets(&game));
        let app = DirStats {
            images: 40,
            icons: 35,
            programs: 1,
            ..Default::default()
        };
        assert!(looks_like_assets(&app));
        let photos = DirStats {
            images: 300,
            icons: 2,
            other: 5,
            ..Default::default()
        };
        assert!(!looks_like_assets(&photos));
        assert!(is_candidate(&photos, &opts()));
        let few = DirStats {
            images: 5,
            icons: 4,
            ..Default::default()
        };
        assert!(!is_candidate(&few, &opts()));
    }

    #[test]
    fn samples_are_distinct_and_bounded() {
        let items: Vec<PathBuf> = (0..50).map(|i| PathBuf::from(format!("{i}.jpg"))).collect();
        let s = pick_samples(&items, 12345);
        assert_eq!(s.len(), 3);
        assert!(s[0] != s[1] && s[1] != s[2] && s[0] != s[2]);
        assert_eq!(pick_samples(&items[..2], 1).len(), 2);
    }

    #[test]
    fn walk_finds_photo_folders_and_skips_junk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let big =
            glance_imaging::thumb::encode_jpeg(&glance_imaging::Rgba::filled(300, 200, [9, 9, 9, 255]), 100, [0, 0, 0])
                .unwrap();
        // JPEG of a flat image compresses well; pad it so it is clearly not an icon by size.
        let mut padded = big.clone();
        padded.extend(std::iter::repeat_n(0u8, 20_000));
        for d in ["photos", "node_modules/pics", "game"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for i in 0..4 {
            std::fs::write(root.join(format!("photos/p{i}.jpg")), &padded).unwrap();
            std::fs::write(root.join(format!("node_modules/pics/p{i}.jpg")), &padded).unwrap();
            std::fs::write(root.join(format!("game/t{i}.jpg")), &padded).unwrap();
            std::fs::write(root.join(format!("game/t{i}.dds")), b"x").unwrap();
        }
        // Icons do not count.
        std::fs::create_dir_all(root.join("icons")).unwrap();
        for i in 0..10 {
            std::fs::write(root.join(format!("icons/i{i}.png")), b"tiny").unwrap();
        }
        let mut found = Vec::new();
        let mut done = false;
        discover(&[root.to_path_buf()], &opts(), &AtomicBool::new(false), |e| match e {
            DiscoverEvent::Found(c) => found.push(c),
            DiscoverEvent::Done { cancelled, .. } => done = !cancelled,
            DiscoverEvent::Progress { .. } => {}
        });
        assert!(done);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].path.ends_with("photos"));
        assert_eq!(found[0].images, 4);
        assert_eq!(found[0].samples.len(), 3);
    }

    #[test]
    fn cancel_stops_early() {
        let dir = tempfile::tempdir().unwrap();
        let mut cancelled = false;
        discover(&[dir.path().to_path_buf()], &opts(), &AtomicBool::new(true), |e| {
            if let DiscoverEvent::Done { cancelled: c, .. } = e {
                cancelled = c;
            }
        });
        assert!(cancelled);
    }
}
