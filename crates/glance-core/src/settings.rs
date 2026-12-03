//! `settings.toml`: human-readable and hand-editable.

use crate::bindings::Controls;
use crate::serde_path;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Current settings format version.
pub const CURRENT_VERSION: u32 = 3;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Format version of this file; older files get new defaults merged in on load.
    /// Missing in files written before versioning, which therefore count as version 0.
    #[serde(default)]
    pub version: u32,
    pub general: GeneralSettings,
    pub library: LibrarySettings,
    pub gallery: GallerySettings,
    pub viewer: ViewerSettings,
    pub compare: CompareSettings,
    pub editor: EditorSettings,
    pub tags: TagSettings,
    pub performance: PerformanceSettings,
    pub controls: Controls,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: CURRENT_VERSION,
            general: GeneralSettings::default(),
            library: LibrarySettings::default(),
            gallery: GallerySettings::default(),
            viewer: ViewerSettings::default(),
            compare: CompareSettings::default(),
            editor: EditorSettings::default(),
            tags: TagSettings::default(),
            performance: PerformanceSettings::default(),
            controls: Controls::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralSettings {
    /// Reuse a running window when a file is opened again.
    pub single_instance: bool,
    /// Opening / closing animations.
    pub animations: bool,
    /// The first-run wizard was completed or skipped.
    pub first_run_done: bool,
    /// Replaced by `theme` (read once by the migration to version 3).
    #[serde(skip_serializing)]
    pub dark_theme: bool,
    pub theme: Theme,
    /// Selection and highlight colour.
    pub accent: [u8; 3],
    /// Size of the interface (text, buttons), 1 = normal.
    pub ui_scale: f32,
    /// No animations, fades, shadows or blur: the lightest drawing.
    pub performance_mode: bool,
    /// Lists and the gallery glide when scrolled with the wheel.
    pub smooth_scroll: bool,
    /// Window size and position at the last exit (normal, not maximized, geometry).
    pub window: Option<WindowState>,
    /// Restore the window size and position at start (`window`).
    pub remember_window: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

impl GeneralSettings {
    /// Animations and other eye candy are on.
    pub fn effects(&self) -> bool {
        self.animations && !self.performance_mode
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    Dark,
    /// Pure black (OLED screens).
    Black,
    /// Dark blue-grey.
    Graphite,
    Light,
    /// Follows the system light / dark setting.
    System,
}

impl Theme {
    pub const ALL: [Theme; 5] = [Theme::Dark, Theme::Black, Theme::Graphite, Theme::Light, Theme::System];

    pub fn label(self) -> &'static str {
        match self {
            Theme::Dark => "Тёмная",
            Theme::Black => "Чёрная (OLED)",
            Theme::Graphite => "Графит",
            Theme::Light => "Светлая",
            Theme::System => "Как в системе",
        }
    }
}

/// Accent colours offered in the settings.
pub const ACCENTS: [(&str, [u8; 3]); 7] = [
    ("Синий", [52, 110, 200]),
    ("Голубой", [30, 150, 200]),
    ("Бирюзовый", [20, 150, 130]),
    ("Зелёный", [60, 150, 70]),
    ("Оранжевый", [210, 120, 40]),
    ("Розовый", [200, 70, 130]),
    ("Фиолетовый", [130, 90, 200]),
];

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            single_instance: true,
            animations: true,
            first_run_done: false,
            dark_theme: true,
            theme: Theme::Dark,
            accent: ACCENTS[0].1,
            ui_scale: 1.0,
            performance_mode: false,
            smooth_scroll: true,
            window: None,
            remember_window: true,
        }
    }
}

/// A folder the library watches.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchedFolder {
    #[serde(with = "serde_path")]
    pub path: PathBuf,
    #[serde(default = "yes")]
    pub recursive: bool,
    #[serde(default, with = "serde_path::vec")]
    pub excludes: Vec<PathBuf>,
}

fn yes() -> bool {
    true
}

impl WatchedFolder {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            recursive: true,
            excludes: Vec::new(),
        }
    }

    /// True if `path` is indexed through this folder.
    pub fn covers(&self, path: &Path) -> bool {
        use crate::platform::{path_starts_with, paths_equal};
        let inside = if self.recursive {
            path_starts_with(path, &self.path)
        } else {
            paths_equal(path, &self.path)
        };
        inside && !self.excludes.iter().any(|e| path_starts_with(path, e))
    }
}

/// Adds a watched folder, keeping the list free of overlaps: a folder already covered by a
/// recursive root is not added, and roots inside a new recursive root are absorbed.
/// Returns false if nothing changed.
pub fn add_root(folders: &mut Vec<WatchedFolder>, new: WatchedFolder) -> bool {
    use crate::platform::{path_starts_with, paths_equal};
    if folders
        .iter()
        .any(|f| paths_equal(&f.path, &new.path) || (f.recursive && path_starts_with(&new.path, &f.path)))
    {
        return false;
    }
    if new.recursive {
        folders.retain(|f| !path_starts_with(&f.path, &new.path));
    }
    folders.push(new);
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LibrarySettings {
    pub folders: Vec<WatchedFolder>,
    /// Watch folders for changes while running.
    pub watch_changes: bool,
    /// Minimum number of images for a folder to be offered by the disk search.
    pub min_images_per_folder: u32,
    /// Images up to this size (px on the long side) or bytes are ignored as icons.
    pub icon_max_px: u32,
    pub icon_max_bytes: u64,
    /// The hint about the inotify watch limit was shown once.
    pub watch_hint_shown: bool,
}

impl Default for LibrarySettings {
    fn default() -> Self {
        Self {
            folders: Vec::new(),
            watch_changes: true,
            min_images_per_folder: 10,
            icon_max_px: 64,
            icon_max_bytes: 8 * 1024,
            watch_hint_shown: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Grouping {
    #[default]
    Folder,
    Date,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SortKey {
    #[default]
    Name,
    Modified,
    Taken,
    Size,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GallerySettings {
    /// Thumbnail cell size in points.
    pub thumb_size: f32,
    pub square_thumbs: bool,
    pub show_name: bool,
    pub show_size: bool,
    pub show_date: bool,
    pub show_tags: bool,
    pub spacing: f32,
    /// `None` follows the theme.
    pub background: Option<[u8; 3]>,
    pub grouping: Grouping,
    pub sort: SortKey,
    pub sort_descending: bool,
    /// Rounded corners of thumbnails.
    pub rounded_thumbs: bool,
    /// A soft shadow under thumbnails.
    pub thumb_shadow: bool,
    /// Thumbnails grow slightly under the pointer.
    pub hover_zoom: bool,
}

impl Default for GallerySettings {
    fn default() -> Self {
        Self {
            thumb_size: 160.0,
            square_thumbs: false,
            show_name: true,
            show_size: false,
            show_date: false,
            show_tags: false,
            spacing: 6.0,
            background: None,
            grouping: Grouping::Folder,
            sort: SortKey::Name,
            sort_descending: false,
            rounded_thumbs: true,
            thumb_shadow: true,
            hover_zoom: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Transition {
    None,
    #[default]
    Fade,
    Slide,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewerSettings {
    pub background: [u8; 3],
    pub show_filmstrip: bool,
    /// Zoom factor per wheel notch / key press.
    pub zoom_step: f32,
    /// Wrap around at the end of the folder.
    pub wrap_around: bool,
    pub slideshow_interval_secs: f32,
    pub slideshow_transition: Transition,
    /// Space pauses an animation instead of starting a slideshow.
    pub space_pauses_animation: bool,
    pub show_info: bool,
    /// Opening a picture from the gallery switches to full screen (as in Picasa).
    pub open_fullscreen: bool,
    /// Leaving or entering full screen in the viewer changes `open_fullscreen`, so the next
    /// picture opens the way the last one was left.
    pub remember_fullscreen: bool,
    /// The desktop shows through around the picture (as in Picasa). Needs a restart: the
    /// window is created transparent.
    pub translucent: bool,
    /// Opacity of the background when `translucent` is on, 0..=255.
    pub translucent_alpha: u8,
}

impl Default for ViewerSettings {
    fn default() -> Self {
        Self {
            background: [12, 12, 12],
            show_filmstrip: true,
            zoom_step: 1.2,
            wrap_around: false,
            slideshow_interval_secs: 4.0,
            slideshow_transition: Transition::Fade,
            space_pauses_animation: true,
            show_info: false,
            open_fullscreen: true,
            remember_fullscreen: true,
            translucent: false,
            translucent_alpha: 160,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CompareLayout {
    #[default]
    Auto,
    SideBySide,
    Stacked,
    Row,
    Grid,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompareSettings {
    pub sync: bool,
    pub layout: CompareLayout,
    pub diff_gain: f32,
}

impl Default for CompareSettings {
    fn default() -> Self {
        Self {
            sync: true,
            layout: CompareLayout::Auto,
            diff_gain: 4.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorSettings {
    pub undo_steps: usize,
    /// Template for "save as copy"; `{name}` is the stem, `{ext}` the extension.
    pub copy_template: String,
    pub jpeg_quality: u8,
    /// Days to keep backups of overwritten originals.
    pub backup_days: u32,
    pub recent_colors: Vec<[u8; 4]>,
    pub default_color: [u8; 4],
    pub brush_size: f32,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            undo_steps: 50,
            copy_template: "{name}_edited".into(),
            jpeg_quality: 92,
            backup_days: 30,
            recent_colors: Vec::new(),
            default_color: [230, 40, 40, 255],
            brush_size: 6.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TagSettings {
    /// Tags assigned by the quick-tag shortcuts 1..=9.
    pub quick_tags: Vec<String>,
}

/// Graphics backend. `Auto` tries the fastest-starting one first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GpuBackend {
    #[default]
    Auto,
    /// wgpu over OpenGL / GLES.
    Gl,
    Vulkan,
    Dx12,
    /// eframe's own OpenGL renderer (glow).
    Glow,
}

impl GpuBackend {
    pub const ALL: [GpuBackend; 5] = [
        GpuBackend::Auto,
        GpuBackend::Gl,
        GpuBackend::Vulkan,
        GpuBackend::Dx12,
        GpuBackend::Glow,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GpuBackend::Auto => "Автоматически",
            GpuBackend::Gl => "wgpu + OpenGL",
            GpuBackend::Vulkan => "wgpu + Vulkan",
            GpuBackend::Dx12 => "wgpu + DirectX 12",
            GpuBackend::Glow => "OpenGL (glow)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PerformanceSettings {
    /// Memory for decoded images and textures, MB.
    pub memory_limit_mb: u32,
    /// Neighbours to preload on each side.
    pub preload_depth: u32,
    /// Disk thumbnail cache size, MB.
    pub thumb_cache_mb: u32,
    /// Decoder threads; 0 = automatic.
    pub decode_threads: u32,
    /// Long side of cached thumbnails, px.
    pub thumb_px: u32,
    /// Graphics backend (applies after restart).
    pub gpu_backend: GpuBackend,
}

impl Default for PerformanceSettings {
    fn default() -> Self {
        Self {
            memory_limit_mb: 512,
            preload_depth: 3,
            thumb_cache_mb: 1024,
            decode_threads: 0,
            thumb_px: 384,
            gpu_backend: GpuBackend::Auto,
        }
    }
}

impl PerformanceSettings {
    pub fn decode_threads(&self) -> usize {
        if self.decode_threads > 0 {
            self.decode_threads as usize
        } else {
            std::thread::available_parallelism()
                .map(|n| n.get().saturating_sub(1).clamp(1, 4))
                .unwrap_or(2)
        }
    }

    pub fn memory_limit_bytes(&self) -> usize {
        self.memory_limit_mb.max(32) as usize * 1024 * 1024
    }
}

impl Settings {
    /// Loads settings. A missing file gives defaults; a broken file is backed up as
    /// `settings.toml.broken` and defaults are used, so the app always starts.
    pub fn load(path: &Path) -> Self {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(e) => {
                tracing::warn!("cannot read {}: {e}", path.display());
                return Self::default();
            }
        };
        match toml::from_str::<Settings>(&text) {
            Ok(s) => s.migrated().sanitized(),
            Err(e) => {
                tracing::warn!("invalid {}: {e}", path.display());
                let _ = std::fs::copy(path, path.with_extension("toml.broken"));
                Self::default()
            }
        }
    }

    /// Saves atomically (write to a temp file, then rename).
    pub fn save(&self, path: &Path) -> crate::Result<()> {
        let text = toml::to_string_pretty(self).map_err(|e| crate::CoreError::Settings(e.to_string()))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| crate::CoreError::io(dir, e))?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).map_err(|e| crate::CoreError::io(&tmp, e))?;
        std::fs::rename(&tmp, path).map_err(|e| crate::CoreError::io(path, e))?;
        Ok(())
    }

    /// Clamps values edited by hand into sane ranges.
    /// Brings settings written by an older version up to date without losing user choices.
    pub fn migrated(mut self) -> Self {
        use crate::bindings::{Action, Input, MouseButton, Trigger};
        if self.version < 1 {
            let v = &mut self.controls.viewer;
            let add = |list: &mut Vec<Trigger>, t: Trigger| {
                if !list.contains(&t) {
                    list.push(t);
                }
            };
            add(
                v.entry(Action::NextImage).or_default(),
                Trigger::with(Default::default(), Input::Click(MouseButton::Forward)),
            );
            add(
                v.entry(Action::PrevImage).or_default(),
                Trigger::with(Default::default(), Input::Click(MouseButton::Back)),
            );
            let dbl = Trigger::with(Default::default(), Input::DoubleClick(MouseButton::Left));
            if let Some(list) = v.get_mut(&Action::ToggleFitActual) {
                list.retain(|t| *t != dbl);
            }
            add(v.entry(Action::ToggleFullscreen).or_default(), dbl);
            // More memory for smooth flipping (the old default was 256 MB, 2 neighbours).
            if self.performance.memory_limit_mb == 256 {
                self.performance.memory_limit_mb = PerformanceSettings::default().memory_limit_mb;
            }
            if self.performance.preload_depth == 2 {
                self.performance.preload_depth = PerformanceSettings::default().preload_depth;
            }
            if self.performance.thumb_px == 320 {
                self.performance.thumb_px = PerformanceSettings::default().thumb_px;
            }
        }
        if self.version < 3 {
            // The light / dark switch became a theme; the stock gallery colour follows it.
            self.general.theme = if self.general.dark_theme {
                Theme::Dark
            } else {
                Theme::Light
            };
            if self.gallery.background == Some([24, 24, 26]) {
                self.gallery.background = None;
            }
        }
        if self.version < 2 {
            use crate::bindings::{nav_back_triggers, nav_forward_triggers};
            // Side mouse buttons navigate like in a browser instead of flipping pictures.
            let side = [
                Trigger::with(Default::default(), Input::Click(MouseButton::Back)),
                Trigger::with(Default::default(), Input::Click(MouseButton::Forward)),
            ];
            let c = &mut self.controls;
            for profile in [&mut c.gallery, &mut c.viewer, &mut c.compare, &mut c.editor] {
                for (action, list) in profile.iter_mut() {
                    if !matches!(action, Action::NavBack | Action::NavForward) {
                        list.retain(|t| !side.contains(t));
                    }
                }
            }
            for profile in [&mut c.gallery, &mut c.viewer, &mut c.compare, &mut c.editor] {
                profile.entry(Action::NavBack).or_insert_with(nav_back_triggers);
            }
            for profile in [&mut c.gallery, &mut c.viewer] {
                profile.entry(Action::NavForward).or_insert_with(nav_forward_triggers);
            }
            // The cache is bounded by the preload window now; the old 768 MB default only
            // made the process look bloated.
            if self.performance.memory_limit_mb == 768 {
                self.performance.memory_limit_mb = PerformanceSettings::default().memory_limit_mb;
            }
        }
        self.version = CURRENT_VERSION;
        self
    }

    pub fn sanitized(mut self) -> Self {
        let g = &mut self.gallery;
        g.thumb_size = g.thumb_size.clamp(48.0, 512.0);
        g.spacing = g.spacing.clamp(0.0, 64.0);
        let v = &mut self.viewer;
        v.zoom_step = v.zoom_step.clamp(1.01, 4.0);
        v.slideshow_interval_secs = v.slideshow_interval_secs.clamp(0.5, 600.0);
        let p = &mut self.performance;
        p.preload_depth = p.preload_depth.min(10);
        p.thumb_px = p.thumb_px.clamp(96, 1024);
        p.memory_limit_mb = p.memory_limit_mb.clamp(32, 65_536);
        let g = &mut self.general;
        if !g.ui_scale.is_finite() {
            g.ui_scale = 1.0;
        }
        g.ui_scale = g.ui_scale.clamp(0.7, 2.0);
        let e = &mut self.editor;
        e.undo_steps = e.undo_steps.clamp(1, 1000);
        e.jpeg_quality = e.jpeg_quality.clamp(1, 100);
        if !e.copy_template.contains("{name}") {
            e.copy_template = EditorSettings::default().copy_template;
        }
        self.tags.quick_tags.truncate(9);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_partial_files() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        let mut s = Settings::default();
        s.library.folders.push(WatchedFolder::new(PathBuf::from("/photos")));
        s.gallery.thumb_size = 200.0;
        s.save(&p).unwrap();
        assert_eq!(Settings::load(&p), s);

        std::fs::write(&p, "[gallery]\nthumb_size = 99.0\n").unwrap();
        let loaded = Settings::load(&p);
        assert_eq!(loaded.gallery.thumb_size, 99.0);
        assert_eq!(loaded.viewer, ViewerSettings::default());
    }

    #[test]
    fn broken_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        std::fs::write(&p, "this is = = not toml").unwrap();
        assert_eq!(Settings::load(&p), Settings::default());
        assert!(p.with_extension("toml.broken").exists());
        assert_eq!(Settings::load(&dir.path().join("missing.toml")), Settings::default());
    }

    #[test]
    fn roots_do_not_overlap() {
        let mut v = vec![WatchedFolder::new(PathBuf::from("/a/b"))];
        assert!(!add_root(&mut v, WatchedFolder::new(PathBuf::from("/a/b/c"))));
        assert!(add_root(&mut v, WatchedFolder::new(PathBuf::from("/a"))));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].path, PathBuf::from("/a"));
        assert!(!add_root(&mut v, WatchedFolder::new(PathBuf::from("/a"))));
        let mut flat = WatchedFolder::new(PathBuf::from("/x"));
        flat.recursive = false;
        assert!(flat.covers(Path::new("/x")));
        assert!(!flat.covers(Path::new("/x/y")));
    }

    #[test]
    fn old_files_get_new_defaults() {
        use crate::bindings::{Action, Input, MouseButton, Trigger};
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        let mut old = Settings {
            version: 0,
            ..Default::default()
        };
        old.performance.memory_limit_mb = 256;
        old.controls.viewer.remove(&Action::NextImage);
        old.save(&p).unwrap();
        let s = Settings::load(&p);
        assert_eq!(s.version, CURRENT_VERSION);
        assert_eq!(s.performance.memory_limit_mb, 512);
        let forward = Trigger::with(Default::default(), Input::Click(MouseButton::Forward));
        let back = Trigger::with(Default::default(), Input::Click(MouseButton::Back));
        // Side buttons navigate like in a browser, they do not flip pictures.
        assert!(!s.controls.viewer[&Action::NextImage].contains(&forward));
        assert!(!s.controls.viewer[&Action::PrevImage].contains(&back));
        assert!(s.controls.viewer[&Action::NavForward].contains(&forward));
        assert!(s.controls.gallery[&Action::NavBack].contains(&back));
        // A file without a version (written before versioning) is migrated as well.
        std::fs::write(&p, "[performance]\nmemory_limit_mb = 256\n").unwrap();
        let s = Settings::load(&p);
        assert_eq!(s.performance.memory_limit_mb, 512);
        assert_eq!(s.version, CURRENT_VERSION);
        // Version 1 bound the side buttons to flipping and used a 768 MB default.
        let mut v1 = Settings {
            version: 1,
            ..Default::default()
        };
        v1.performance.memory_limit_mb = 768;
        v1.controls
            .viewer
            .get_mut(&Action::NextImage)
            .unwrap()
            .push(forward.clone());
        v1.controls.viewer.remove(&Action::NavForward);
        v1.save(&p).unwrap();
        let s = Settings::load(&p);
        assert_eq!(s.performance.memory_limit_mb, 512);
        assert!(!s.controls.viewer[&Action::NextImage].contains(&forward));
        assert!(s.controls.viewer[&Action::NavForward].contains(&forward));
    }

    #[test]
    fn light_theme_and_stock_background_migrate() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        std::fs::write(
            &p,
            "version = 2\n[general]\ndark_theme = false\n[gallery]\nbackground = [24, 24, 26]\n",
        )
        .unwrap();
        let s = Settings::load(&p);
        assert_eq!(s.general.theme, Theme::Light);
        assert_eq!(s.gallery.background, None);
        // A custom colour stays.
        std::fs::write(&p, "version = 2\n[gallery]\nbackground = [1, 2, 3]\n").unwrap();
        let s = Settings::load(&p);
        assert_eq!(s.general.theme, Theme::Dark);
        assert_eq!(s.gallery.background, Some([1, 2, 3]));
        // Written files do not carry the old switch.
        s.save(&p).unwrap();
        assert!(!std::fs::read_to_string(&p).unwrap().contains("dark_theme"));
    }

    #[test]
    fn values_are_clamped() {
        let mut s = Settings::default();
        s.gallery.thumb_size = 5000.0;
        s.editor.copy_template = "nope".into();
        let s = s.sanitized();
        assert_eq!(s.gallery.thumb_size, 512.0);
        assert_eq!(s.editor.copy_template, "{name}_edited");
    }
}
