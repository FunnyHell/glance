//! The eframe application: owns shared resources and switches between screens.

use crate::cache::{CachedImage, ImageCache, ThumbCache};
use crate::compare::{Compare, CompareEvent};
use crate::folder_picker::{FolderPicker, PickerResult};
use crate::gallery::{Gallery, GalleryEvent};
use crate::library_model::{LibraryModel, entries};
use crate::loader::{JobKind, Loader, Payload};
use crate::textures::{Level, checker_texture};
use crate::toasts::Toasts;
use crate::viewer::{Origin, Viewer, ViewerEvent};
use crate::wizard::{Wizard, WizardResult};
use crossbeam_channel::{Receiver, Sender};
use eframe::egui::{self, Color32, TextureHandle};
use glance_core::bindings::{BindingMap, Mode};
use glance_core::library::{LibCmd, Library};
use glance_core::paths::AppPaths;
use glance_core::platform::{self, InstanceMessage, InstanceServer};
use glance_core::settings::{Settings, WatchedFolder, add_root};
use glance_imaging::Rgba;
use glance_imaging::exif_info::ExifInfo;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

/// Byte budget for thumbnail textures.
const THUMB_TEXTURE_BUDGET: usize = 64 * 1024 * 1024;

/// Messages from background tasks to the UI thread.
pub enum AppMsg {
    Exif(PathBuf, Option<Box<ExifInfo>>),
    ClipboardImage(Rgba),
    Toast(String),
    /// A file could not be moved to the trash.
    TrashFailed(PathBuf, String),
    /// A file was moved to another folder by the app.
    Moved(PathBuf, PathBuf),
}

/// Everything prepared before the window exists.
pub struct Boot {
    pub started: Instant,
    pub paths: AppPaths,
    pub settings: Settings,
    pub loader: Loader,
    pub file: Option<PathBuf>,
    pub ipc_rx: Receiver<InstanceMessage>,
    pub instance: Option<InstanceServer>,
    pub ctx_cell: Arc<OnceLock<egui::Context>>,
    pub bench: Option<crate::bench::Bench>,
    /// Started early (in parallel with window creation) when no file was given.
    pub library: Option<Library>,
}

/// Binding maps per mode, rebuilt when settings change.
pub struct Bindings {
    pub gallery: BindingMap,
    pub viewer: BindingMap,
    pub compare: BindingMap,
    pub editor: BindingMap,
}

impl Bindings {
    pub fn from_settings(s: &Settings) -> Self {
        Self {
            gallery: BindingMap::new(s.controls.profile(Mode::Gallery)),
            viewer: BindingMap::new(s.controls.profile(Mode::Viewer)),
            compare: BindingMap::new(s.controls.profile(Mode::Compare)),
            editor: BindingMap::new(s.controls.profile(Mode::Editor)),
        }
    }
}

/// Shared resources handed to screens for one frame.
pub struct Env<'a> {
    pub loader: &'a Loader,
    pub images: &'a mut ImageCache,
    pub thumbs: &'a mut ThumbCache,
    pub checker: &'a TextureHandle,
    pub settings: &'a mut Settings,
    pub bindings: &'a BindingMap,
    pub msgs: &'a Sender<AppMsg>,
    pub toasts: &'a mut Toasts,
    pub clipboard: &'a mut Option<arboard::Clipboard>,
    pub keep_thumbs: &'a HashSet<PathBuf>,
    pub ctx_cell: &'a Arc<OnceLock<egui::Context>>,
    pub library: &'a LibraryModel,
    /// A modal dialog is open: screens must ignore their shortcuts.
    pub modal: bool,
    /// Where overwritten originals are backed up.
    pub backup_dir: PathBuf,
    /// The window is transparent: the viewer background may let the desktop through.
    pub translucent: bool,
}

fn wake_fn(cell: &Arc<OnceLock<egui::Context>>) -> impl Fn() + Send + Sync + 'static {
    let cell = Arc::clone(cell);
    move || {
        if let Some(c) = cell.get() {
            c.request_repaint();
        }
    }
}

impl Env<'_> {
    /// Long side of screen-sized previews, physical pixels.
    pub fn display_side(&self, ctx: &egui::Context) -> u32 {
        let ppp = ctx.pixels_per_point();
        let monitor = ctx.input(|i| i.viewport().monitor_size).map(|s| s.x.max(s.y) * ppp);
        let side = monitor.unwrap_or(2560.0).clamp(1024.0, 8192.0) as u32;
        side.min(self.max_texture_side(ctx) as u32)
    }

    pub fn max_texture_side(&self, ctx: &egui::Context) -> usize {
        ctx.input(|i| i.max_texture_side).clamp(2048, 16384)
    }

    pub fn keep_thumb(&self, path: &Path) -> bool {
        self.keep_thumbs.contains(path)
    }

    pub fn toast(&mut self, text: impl Into<String>) {
        self.toasts.push(text);
    }

    pub fn request_exif(&self, path: PathBuf) {
        let tx = self.msgs.clone();
        let wake = wake_fn(self.ctx_cell);
        let _ = std::thread::Builder::new().name("exif".into()).spawn(move || {
            let info = glance_imaging::exif_info::read_info(&path).map(Box::new);
            let _ = tx.send(AppMsg::Exif(path, info));
            wake();
        });
    }

    /// Extra rows for the information panel (tags, rating) supplied by the library.
    pub fn file_extra_info(&self, path: &Path) -> Vec<(String, String)> {
        let Some(f) = self.library.file_by_path(path) else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        if f.rating > 0 {
            rows.push(("Рейтинг".to_string(), crate::icons::STAR.repeat(f.rating as usize)));
        }
        if f.favorite {
            rows.push(("Избранное".to_string(), crate::icons::HEART.to_string()));
        }
        let tags: Vec<&str> = f
            .tags
            .iter()
            .filter_map(|t| self.library.tag(*t).map(|t| t.name.as_str()))
            .collect();
        if !tags.is_empty() {
            rows.push(("Теги".to_string(), tags.join(", ")));
        }
        rows
    }

    pub fn rename_file(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        std::fs::rename(from, to).map_err(|e| format!("Не удалось переименовать: {e}"))
    }

    pub fn copy_image(&self, path: PathBuf) {
        let tx = self.msgs.clone();
        let wake = wake_fn(self.ctx_cell);
        let _ = std::thread::Builder::new().name("copy-image".into()).spawn(move || {
            let msg = match glance_imaging::decode::decode_still(&path, None) {
                Ok(s) => AppMsg::ClipboardImage(s.image),
                Err(e) => AppMsg::Toast(format!("Не удалось скопировать: {}", e.short_reason())),
            };
            let _ = tx.send(msg);
            wake();
        });
    }

    pub fn copy_text(&mut self, text: String) {
        match clipboard(self.clipboard).map(|c| c.set_text(text)) {
            Some(Ok(())) => self.toast("Путь скопирован"),
            _ => self.toast("Буфер обмена недоступен"),
        }
    }

    /// Moves files to the trash in the background.
    pub fn trash_files(&self, paths: Vec<PathBuf>) {
        let tx = self.msgs.clone();
        let wake = wake_fn(self.ctx_cell);
        let _ = std::thread::Builder::new().name("trash".into()).spawn(move || {
            let n = paths.len();
            let mut ok = 0;
            for path in paths {
                match platform::move_to_trash(&path) {
                    Ok(()) => ok += 1,
                    Err(e) => {
                        let _ = tx.send(AppMsg::TrashFailed(path, e.to_string()));
                    }
                }
            }
            if ok > 0 {
                let text = if n == 1 {
                    "Файл перемещён в корзину".to_string()
                } else {
                    format!("В корзину перемещено файлов: {ok}")
                };
                let _ = tx.send(AppMsg::Toast(text));
            }
            wake();
        });
    }

    pub fn trash_file(&self, path: PathBuf) {
        self.trash_files(vec![path]);
    }
}

fn clipboard(slot: &mut Option<arboard::Clipboard>) -> Option<&mut arboard::Clipboard> {
    if slot.is_none() {
        match arboard::Clipboard::new() {
            Ok(c) => *slot = Some(c),
            Err(e) => {
                tracing::warn!("clipboard unavailable: {e}");
                return None;
            }
        }
    }
    slot.as_mut()
}

/// Length of the open / close animation.
const OPEN_SECS: f64 = 0.18;

/// The picture growing out of its thumbnail (or shrinking back into it).
struct OpenAnim {
    opening: bool,
    path: PathBuf,
    id: Option<glance_core::db::FileId>,
    from: egui::Rect,
    /// Closing: resolved once the gallery has laid out the cell.
    to: Option<egui::Rect>,
    start: Option<f64>,
}

fn lerp_rect(a: egui::Rect, b: egui::Rect, t: f32) -> egui::Rect {
    egui::Rect::from_min_max(a.min.lerp(b.min, t), a.max.lerp(b.max, t))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Gallery,
    Viewer,
    Compare,
    Editor,
}

pub struct GlanceApp {
    started: Instant,
    /// The window was created transparent (translucent viewer background).
    translucent: bool,
    paths: AppPaths,
    settings: Settings,
    bindings: Bindings,
    loader: Loader,
    images: ImageCache,
    thumbs: ThumbCache,
    checker: TextureHandle,
    msgs_tx: Sender<AppMsg>,
    msgs_rx: Receiver<AppMsg>,
    toasts: Toasts,
    clipboard: Option<arboard::Clipboard>,
    keep_thumbs: HashSet<PathBuf>,
    ctx_cell: Arc<OnceLock<egui::Context>>,
    ipc_rx: Receiver<InstanceMessage>,
    _instance: Option<InstanceServer>,
    screen: Screen,
    viewer: Option<Viewer>,
    gallery: Gallery,
    compare: Option<Compare>,
    editor: Option<crate::editor::Editor>,
    editor_from: Screen,
    /// Where to go back to from the comparison.
    compare_from: Screen,
    basket: Vec<PathBuf>,
    library: Option<Library>,
    model: LibraryModel,
    wizard: Option<Wizard>,
    picker: Option<FolderPicker>,
    /// Files waiting for a destination folder ("Move to…"); `None` = the picker adds a root.
    move_files: Option<Vec<PathBuf>>,
    tag_editor: Option<crate::tags::TagEditor>,
    show_lost: bool,
    settings_window: Option<crate::settings_ui::SettingsWindow>,
    open_anim: Option<OpenAnim>,
    show_watch_hint: bool,
    bench: Option<crate::bench::Bench>,
    first_image_logged: bool,
    title: String,
}

impl GlanceApp {
    pub fn new(cc: &eframe::CreationContext<'_>, boot: Boot) -> Self {
        let ctx = cc.egui_ctx.clone();
        let _ = boot.ctx_cell.set(ctx.clone());
        if boot.bench.is_some() {
            println!("app_created_ms={:.1}", boot.started.elapsed().as_secs_f64() * 1000.0);
        }
        crate::style::apply(&ctx, &boot.settings);
        let (msgs_tx, msgs_rx) = crossbeam_channel::unbounded();
        let budget = boot.settings.performance.memory_limit_bytes();
        let direct = boot.file.is_some();
        let mut app = Self {
            started: boot.started,
            translucent: boot.settings.viewer.translucent,
            bindings: Bindings::from_settings(&boot.settings),
            paths: boot.paths,
            loader: boot.loader,
            images: ImageCache::new(budget),
            thumbs: ThumbCache::new(THUMB_TEXTURE_BUDGET),
            checker: checker_texture(&ctx),
            msgs_tx,
            msgs_rx,
            toasts: Toasts::default(),
            clipboard: None,
            keep_thumbs: HashSet::new(),
            ctx_cell: boot.ctx_cell,
            ipc_rx: boot.ipc_rx,
            _instance: boot.instance,
            screen: Screen::Gallery,
            viewer: None,
            gallery: Gallery::default(),
            compare: None,
            editor: None,
            editor_from: Screen::Gallery,
            compare_from: Screen::Gallery,
            basket: Vec::new(),
            library: boot.library,
            model: LibraryModel::default(),
            wizard: None,
            picker: None,
            move_files: None,
            tag_editor: None,
            show_lost: false,
            settings_window: None,
            open_anim: None,
            show_watch_hint: false,
            bench: boot.bench,
            first_image_logged: false,
            title: String::new(),
            settings: boot.settings,
        };
        app.loader.set_max_texture_side(ctx.input(|i| i.max_texture_side));
        // Backups of overwritten originals are kept for the configured number of days.
        let (backup_dir, days) = (app.paths.backup_dir(), app.settings.editor.backup_days);
        let _ = std::thread::Builder::new()
            .name("backup-cleanup".into())
            .spawn(move || {
                let now = glance_core::folder::unix_seconds(std::time::SystemTime::now());
                let n = glance_core::edits::cleanup_backups(&backup_dir, days, now);
                if n > 0 {
                    tracing::info!("removed {n} old backup folders");
                }
            });
        match boot.file {
            Some(file) => app.open_file(file),
            None => app.start_library(),
        }
        if !direct && !app.settings.general.first_run_done && app.settings.library.folders.is_empty() {
            app.wizard = Some(Wizard::new(&app.settings.library.folders));
        }
        app
    }

    fn start_library(&mut self) {
        if self.library.is_some() {
            return;
        }
        let wake = wake_fn(&self.ctx_cell);
        match Library::start(
            self.paths.db_file(),
            self.settings.library.folders.clone(),
            self.settings.library.watch_changes,
            wake,
        ) {
            Ok(lib) => self.library = Some(lib),
            Err(e) => self.toasts.push(format!("Библиотека недоступна: {e}")),
        }
    }

    fn lib(&self, cmd: LibCmd) {
        if let Some(l) = &self.library {
            l.send(cmd);
        }
    }

    fn save_settings(&mut self) {
        if let Err(e) = self.settings.save(&self.paths.settings_file()) {
            tracing::warn!("cannot save settings: {e}");
            self.toasts.push(format!("Не удалось сохранить настройки: {e}"));
        }
    }

    fn roots_changed(&mut self) {
        self.save_settings();
        self.start_library();
        self.lib(LibCmd::SetRoots(self.settings.library.folders.clone()));
    }

    /// Opens a file directly (command line, second instance, drag and drop).
    pub fn open_file(&mut self, path: PathBuf) {
        let path = platform::canonical(&path);
        let g = &self.settings.gallery;
        self.viewer = Some(Viewer::open_direct(
            path,
            g.sort,
            g.sort_descending,
            wake_fn(&self.ctx_cell),
        ));
        self.screen = Screen::Viewer;
    }

    fn handle_ipc(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.ipc_rx.try_recv() {
            match msg {
                InstanceMessage::Open(p) => self.open_file(p),
                InstanceMessage::Activate => {}
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            // If the OS still refuses focus, at least flash the taskbar button.
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
            ctx.request_repaint();
        }
    }

    fn handle_library(&mut self) {
        let Some(lib) = &self.library else { return };
        let events: Vec<_> = lib.events().collect();
        for ev in events {
            if let glance_core::library::LibEvent::Changed { upserted, .. } = &ev {
                // Changed files get fresh thumbnails.
                for f in upserted {
                    if self
                        .model
                        .files
                        .get(&f.id)
                        .is_some_and(|old| old.mtime != f.mtime || old.size != f.size)
                    {
                        self.thumbs.remove(&f.path);
                        self.images.remove(&f.path);
                    }
                }
            }
            let loaded = matches!(ev, glance_core::library::LibEvent::Loaded { .. });
            self.model.apply(ev);
            if loaded && self.bench.is_some() {
                println!("library_loaded_ms={:.1}", self.started.elapsed().as_secs_f64() * 1000.0);
            }
        }
        if self.model.watch_limit && !self.settings.library.watch_hint_shown {
            self.settings.library.watch_hint_shown = true;
            self.show_watch_hint = true;
            self.save_settings();
        }
    }

    fn handle_loaded(&mut self, ctx: &egui::Context) {
        let results: Vec<_> = self.loader.drain().collect();
        for r in results {
            let path = r.key.path.clone();
            match r.outcome {
                Ok(Payload::Display {
                    levels,
                    full_width,
                    full_height,
                    reduced,
                    animated,
                    has_alpha,
                }) => {
                    let name = platform::display_name(&path);
                    let levels: Vec<Level> = levels.into_iter().map(|l| Level::upload(ctx, &name, l)).collect();
                    self.images.insert(
                        path,
                        CachedImage::new(levels, full_width, full_height, reduced, animated, has_alpha),
                    );
                }
                Ok(Payload::Full(level)) => {
                    let name = platform::display_name(&path);
                    if let Some(c) = self.images.get(&path) {
                        c.full = Some(Level::upload(ctx, &name, level));
                    }
                }
                Ok(Payload::Thumb {
                    image,
                    source_width,
                    source_height,
                }) => {
                    if self.bench.is_some() && !self.first_image_logged {
                        self.first_image_logged = true;
                        println!("first_thumb_ms={:.1}", self.started.elapsed().as_secs_f64() * 1000.0);
                    }
                    self.thumbs.insert(ctx, path, image, source_width, source_height)
                }
                Ok(Payload::Diff(raw)) => {
                    if let (Some(c), JobKind::Diff { other, .. }) = (&mut self.compare, &r.key.kind) {
                        c.set_diff(&path, other, Ok(raw));
                    }
                }
                Err(reason) => match &r.key.kind {
                    JobKind::Diff { other, .. } => {
                        if let Some(c) = &mut self.compare {
                            c.set_diff(&path, other, Err(reason));
                        }
                    }
                    JobKind::Thumb { .. } => self.thumbs.set_failed(path, reason),
                    JobKind::Display { .. } | JobKind::Full => {
                        tracing::warn!("cannot decode {}: {reason}", path.display());
                        if let Some(v) = &mut self.viewer {
                            v.set_error(path, reason);
                        }
                    }
                },
            }
        }
    }

    fn handle_msgs(&mut self) {
        while let Ok(msg) = self.msgs_rx.try_recv() {
            match msg {
                AppMsg::Exif(path, info) => {
                    if let Some(v) = &mut self.viewer {
                        v.set_exif(path, info.map(|b| *b));
                    }
                }
                AppMsg::ClipboardImage(img) => {
                    let data = arboard::ImageData {
                        width: img.width as usize,
                        height: img.height as usize,
                        bytes: std::borrow::Cow::Owned(img.pixels),
                    };
                    match clipboard(&mut self.clipboard).map(|c| c.set_image(data)) {
                        Some(Ok(())) => self.toasts.push("Изображение скопировано"),
                        _ => self.toasts.push("Буфер обмена недоступен"),
                    }
                }
                AppMsg::Toast(t) => self.toasts.push(t),
                AppMsg::Moved(from, to) => {
                    self.thumbs.remove(&from);
                    self.images.remove(&from);
                    self.lib(LibCmd::FileMoved { from, to });
                }
                AppMsg::TrashFailed(path, err) => {
                    self.toasts
                        .push(format!("Не удалось удалить {}: {err}", platform::display_name(&path)));
                    // Put it back into the index if it is still there.
                    self.lib(LibCmd::FsChanged(vec![path]));
                }
            }
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if let Some(p) = dropped.iter().find(|p| glance_imaging::formats::is_supported(p)) {
            self.open_file(p.clone());
        } else if let Some(dir) = dropped.iter().find(|p| p.is_dir()) {
            let mut folders = self.settings.library.folders.clone();
            if add_root(&mut folders, WatchedFolder::new(platform::canonical(dir))) {
                self.settings.library.folders = folders;
                self.roots_changed();
                self.toasts
                    .push(format!("Папка добавлена: {}", platform::display_path(dir)));
            }
        }
    }

    fn close_viewer(&mut self, ctx: &egui::Context) {
        tracing::debug!("viewer: close");
        if let Some(v) = self.viewer.take()
            && let Some(p) = v.current_path()
            && let Some(f) = self.model.file_by_path(p)
        {
            // "Forward" (side mouse button) reopens the picture.
            if v.origin == crate::viewer::Origin::Gallery {
                let ids = v
                    .files
                    .iter()
                    .filter_map(|e| self.model.file_by_path(&e.path).map(|f| f.id))
                    .collect();
                self.gallery.nav_forward = vec![crate::gallery::NavEntry::Viewer { ids, id: f.id }];
            }
            // Pictures decoded for the viewer are not needed in the gallery.
            self.images.retain_only(Some(p));
            self.gallery.selection = HashSet::from([f.id]);
            self.gallery.scroll_to = Some(f.id);
            if let (true, Some(from)) = (self.settings.general.animations, v.last_image_rect) {
                self.open_anim = Some(OpenAnim {
                    opening: false,
                    path: p.to_path_buf(),
                    id: Some(f.id),
                    from,
                    to: None,
                    start: None,
                });
            }
        }
        self.screen = Screen::Gallery;
        self.start_library();
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
    }

    fn handle_viewer_events(&mut self, ctx: &egui::Context, events: Vec<ViewerEvent>) {
        for ev in events {
            match ev {
                ViewerEvent::Close => self.close_viewer(ctx),
                ViewerEvent::ToggleFullscreen => {
                    let fs = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fs));
                }
                ViewerEvent::Deleted(p) => self.lib(LibCmd::FileDeleted(p)),
                ViewerEvent::Renamed(from, to) => self.lib(LibCmd::FileMoved { from, to }),
                ViewerEvent::OpenEditor(path) => self.open_editor(path, Screen::Viewer),
                ViewerEvent::OpenSettings => self.open_settings(),
                ViewerEvent::AddToCompare(path) => {
                    let name = platform::display_name(&path);
                    if crate::basket::add(&mut self.basket, [path]) > 0 {
                        self.toasts.push(format!(
                            "{name} добавлено к сравнению ({}/{})",
                            self.basket.len(),
                            crate::compare::MAX_ITEMS
                        ));
                    } else if self.basket.len() >= crate::compare::MAX_ITEMS {
                        self.toasts.push("В сравнении уже 4 изображения");
                    }
                }
                ViewerEvent::Rate(path, r) => self.with_file(&path, |app, id| app.lib(LibCmd::SetRating(vec![id], r))),
                ViewerEvent::ToggleFavorite(path) => {
                    let fav = self.model.file_by_path(&path).map(|f| f.favorite);
                    self.with_file(&path, |app, id| {
                        app.lib(LibCmd::SetFavorite(vec![id], !fav.unwrap_or(false)))
                    });
                }
                ViewerEvent::QuickTag(path, slot) => self.with_file(&path, |app, id| app.quick_tag(vec![id], slot)),
                ViewerEvent::EditTags(path) => self.with_file(&path, |app, id| {
                    app.tag_editor = Some(crate::tags::TagEditor::new(vec![id]))
                }),
                ViewerEvent::Rotated(path, q) => {
                    if let Some(f) = self.model.file_by_path(&path) {
                        self.lib(LibCmd::SetRotation(f.id, q));
                    }
                }
            }
        }
    }

    fn handle_gallery_events(&mut self, events: Vec<GalleryEvent>) {
        for ev in events {
            match ev {
                GalleryEvent::Open { ids, index } => {
                    tracing::debug!("viewer: open {index} of {}", ids.len());
                    self.gallery.nav_forward.clear();
                    let files = entries(&self.model, &ids);
                    let rotations: HashMap<PathBuf, u8> = ids
                        .iter()
                        .filter_map(|id| self.model.files.get(id))
                        .filter(|f| f.rotation != 0)
                        .map(|f| (f.path.clone(), f.rotation))
                        .collect();
                    let id = ids.get(index).copied();
                    let from = id.and_then(|id| self.gallery.cell_rects.get(&id).copied());
                    if let (true, Some(from), Some(f)) = (self.settings.general.animations, from, files.get(index)) {
                        // Start decoding now: the viewer itself is not drawn during the animation.
                        self.loader.request(
                            crate::loader::JobKey {
                                path: f.path.clone(),
                                kind: JobKind::Display { max_side: 4096 },
                            },
                            crate::loader::prio::CURRENT,
                        );
                        self.open_anim = Some(OpenAnim {
                            opening: true,
                            path: f.path.clone(),
                            id,
                            from,
                            to: None,
                            start: None,
                        });
                    }
                    self.viewer = Some(Viewer::open_list(files, index, rotations));
                    self.screen = Screen::Viewer;
                    if self.settings.viewer.open_fullscreen
                        && let Some(ctx) = self.ctx_cell.get()
                    {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
                    }
                }
                GalleryEvent::Rescan => {
                    self.thumbs.clear_failures();
                    self.start_library();
                    self.lib(LibCmd::RescanAll);
                }
                GalleryEvent::AddRoot => {
                    self.picker = Some(FolderPicker::new("Добавить папку в библиотеку", None));
                }
                GalleryEvent::RemoveRoot(path) => {
                    self.settings
                        .library
                        .folders
                        .retain(|f| !platform::paths_equal(&f.path, &path));
                    self.roots_changed();
                }
                GalleryEvent::SetRecursive(path, rec) => {
                    for f in &mut self.settings.library.folders {
                        if platform::paths_equal(&f.path, &path) {
                            f.recursive = rec;
                        }
                    }
                    self.roots_changed();
                }
                GalleryEvent::Exclude(path) => {
                    if let Some(root) = self
                        .settings
                        .library
                        .folders
                        .iter_mut()
                        .filter(|r| platform::path_starts_with(&path, &r.path))
                        .max_by_key(|r| r.path.components().count())
                    {
                        root.excludes.push(path);
                    }
                    self.roots_changed();
                }
                GalleryEvent::Rotate(ids, cw) => {
                    for id in ids {
                        if let Some(f) = self.model.files.get(&id) {
                            let q = if cw { (f.rotation + 1) % 4 } else { (f.rotation + 3) % 4 };
                            self.lib(LibCmd::SetRotation(id, q));
                        }
                    }
                }
                GalleryEvent::Trash(paths) => {
                    let env_paths = paths.clone();
                    for p in &paths {
                        self.thumbs.remove(p);
                        self.images.remove(p);
                        self.lib(LibCmd::FileDeleted(p.clone()));
                    }
                    self.spawn_trash(env_paths);
                }
                GalleryEvent::Renamed(from, to) => {
                    self.thumbs.remove(&from);
                    self.lib(LibCmd::FileMoved { from, to });
                }
                GalleryEvent::OpenWizard => self.wizard = Some(Wizard::new(&self.settings.library.folders)),
                GalleryEvent::Edit(path) => self.open_editor(path, Screen::Gallery),
                GalleryEvent::Rate(ids, r) => self.lib(LibCmd::SetRating(ids, r)),
                GalleryEvent::Favorite(ids, f) => self.lib(LibCmd::SetFavorite(ids, f)),
                GalleryEvent::EditTags(ids) => self.tag_editor = Some(crate::tags::TagEditor::new(ids)),
                GalleryEvent::QuickTag(ids, slot) => self.quick_tag(ids, slot),
                GalleryEvent::MoveTo(paths) => {
                    self.move_files = Some(paths);
                    self.picker = Some(FolderPicker::new("Переместить в папку", None));
                }
                GalleryEvent::RenameTag(id, name) => self.lib(LibCmd::RenameTag(id, name)),
                GalleryEvent::TagColor(id, c) => self.lib(LibCmd::SetTagColor(id, c)),
                GalleryEvent::DeleteTag(id) => self.lib(LibCmd::DeleteTag(id)),
                GalleryEvent::OpenLost => self.show_lost = true,
                GalleryEvent::OpenSettings => self.open_settings(),
                GalleryEvent::AddToBasket(paths) => {
                    let added = crate::basket::add(&mut self.basket, paths);
                    self.toasts.push(format!(
                        "Добавлено к сравнению: {added} (всего {}/{})",
                        self.basket.len(),
                        crate::compare::MAX_ITEMS
                    ));
                }
                GalleryEvent::Compare(paths) => {
                    if paths.len() >= 2 {
                        self.open_compare(paths, Screen::Gallery);
                    } else {
                        crate::basket::add(&mut self.basket, paths);
                    }
                }
            }
        }
    }

    /// Runs `f` with the index id of `path`, or explains that the file is not in the library.
    fn with_file(&mut self, path: &Path, f: impl FnOnce(&mut Self, glance_core::db::FileId)) {
        match self.model.file_by_path(path).map(|r| r.id) {
            Some(id) => f(self, id),
            None => self
                .toasts
                .push("Теги и рейтинг доступны для файлов из отслеживаемых папок"),
        }
    }

    /// Toggles quick tag `slot` (1..=9) on files: removed if all have it, added otherwise.
    fn quick_tag(&mut self, ids: Vec<glance_core::db::FileId>, slot: usize) {
        let name = self.settings.tags.quick_tags.get(slot - 1).cloned().unwrap_or_default();
        if name.trim().is_empty() {
            self.toasts
                .push(format!("Быстрый тег Alt+{slot} не назначен (назначается в окне тегов)"));
            return;
        }
        let key = glance_core::db::tag_key(&name);
        let tag = self
            .model
            .tags
            .iter()
            .find(|t| glance_core::db::tag_key(&t.name) == key)
            .map(|t| t.id);
        let all_have = tag.is_some_and(|t| {
            ids.iter()
                .all(|id| self.model.files.get(id).is_some_and(|f| f.tags.contains(&t)))
        });
        match (tag, all_have) {
            (Some(t), true) => {
                self.lib(LibCmd::RemoveTag(ids, t));
                self.toasts.push(format!("Тег «{name}» снят"));
            }
            _ => {
                self.lib(LibCmd::AddTag(ids, name.clone()));
                self.toasts.push(format!("Тег «{name}» добавлен"));
            }
        }
    }

    fn move_files_to(&self, paths: Vec<PathBuf>, dir: PathBuf) {
        let tx = self.msgs_tx.clone();
        let wake = wake_fn(&self.ctx_cell);
        let _ = std::thread::Builder::new().name("move".into()).spawn(move || {
            let mut moved = 0;
            for from in paths {
                let Some(name) = from.file_name() else { continue };
                let to = dir.join(name);
                if to.exists() {
                    let _ = tx.send(AppMsg::Toast(format!(
                        "{} уже есть в папке назначения",
                        platform::display_name(&from)
                    )));
                    continue;
                }
                // Across drives `rename` fails: copy, then remove the original.
                let res = std::fs::rename(&from, &to)
                    .or_else(|_| std::fs::copy(&from, &to).and_then(|_| std::fs::remove_file(&from)));
                match res {
                    Ok(()) => {
                        moved += 1;
                        let _ = tx.send(AppMsg::Moved(from, to));
                    }
                    Err(e) => {
                        let _ = tx.send(AppMsg::Toast(format!(
                            "Не удалось переместить {}: {e}",
                            platform::display_name(&from)
                        )));
                    }
                }
            }
            if moved > 0 {
                let _ = tx.send(AppMsg::Toast(format!("Перемещено файлов: {moved}")));
            }
            wake();
        });
    }

    /// Where the viewer will show the picture: fitted into the area between its bars.
    fn viewer_target_rect(&self, ctx: &egui::Context, path: &Path) -> Option<egui::Rect> {
        let dims = self
            .images
            .peek(path)
            .map(|c| (c.full_width, c.full_height))
            .or_else(|| self.thumbs.peek(path).map(|t| (t.source_width, t.source_height)))?;
        let quarters = self.model.file_by_path(path).map_or(0, |f| f.rotation);
        let size = crate::view::rotated_size(egui::vec2(dims.0 as f32, dims.1 as f32), quarters);
        let screen = ctx.content_rect();
        if self.settings.viewer.open_fullscreen {
            // Full screen hides the bars until the mouse moves.
            let zoom = crate::view::fit_zoom(size, screen.size(), 1.0);
            return Some(egui::Rect::from_center_size(screen.center(), size * zoom));
        }
        let strip = if self.settings.viewer.show_filmstrip && self.viewer.as_ref().is_some_and(|v| v.files.len() > 1) {
            crate::filmstrip::STRIP_HEIGHT
        } else {
            0.0
        };
        let area = egui::Rect::from_min_max(screen.min + egui::vec2(0.0, 36.0), screen.max - egui::vec2(0.0, strip));
        let zoom = crate::view::fit_zoom(size, area.size(), 1.0);
        Some(egui::Rect::from_center_size(area.center(), size * zoom))
    }

    fn paint_open_anim(&mut self, ctx: &egui::Context) {
        let Some(anim) = &self.open_anim else { return };
        let now = ctx.input(|i| i.time);
        let start = anim.start.unwrap_or(now);
        let t = ((now - start) / OPEN_SECS).clamp(0.0, 1.0) as f32;
        let k = 1.0 - (1.0 - t).powi(3);
        let (opening, path, id, from) = (anim.opening, anim.path.clone(), anim.id, anim.from);
        let to = if opening {
            self.viewer_target_rect(ctx, &path)
        } else {
            // The window may still be leaving full screen: follow the cell as it settles.
            id.and_then(|id| self.gallery.cell_rects.get(&id).copied()).or(anim.to)
        };
        if let Some(a) = &mut self.open_anim {
            a.start = Some(start);
            a.to = to;
        }
        let Some(to) = to.or_else(|| (!opening).then(|| egui::Rect::from_center_size(from.center(), egui::Vec2::ZERO)))
        else {
            self.open_anim = None;
            return;
        };
        let rect = lerp_rect(from, to, k);
        let dark = if opening { k } else { 1.0 - k };
        let bg = self.settings.viewer.background;
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("open_anim")));
        painter.rect_filled(
            ctx.content_rect(),
            0.0,
            Color32::from_rgba_unmultiplied(bg[0], bg[1], bg[2], (dark * 245.0) as u8),
        );
        let quarters = self.model.file_by_path(&path).map_or(0, |f| f.rotation);
        let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
        if let Some(t) = self.thumbs.get(&path) {
            crate::textures::paint_quad_uv(&painter, t.tex.id(), rect, uv, quarters, Color32::WHITE);
        }
        if t >= 1.0 {
            self.open_anim = None;
        }
        ctx.request_repaint();
    }

    fn open_settings(&mut self) {
        if self.settings_window.is_none() {
            self.settings_window = Some(crate::settings_ui::SettingsWindow::default());
        }
    }

    fn settings_window_ui(&mut self, ctx: &egui::Context) {
        let Some(win) = &mut self.settings_window else { return };
        let (events, open) = win.ui(ctx, &mut self.settings, &self.paths);
        if !open {
            self.settings_window = None;
            self.settings = std::mem::take(&mut self.settings).sanitized();
            self.save_settings();
        }
        for ev in events {
            use crate::settings_ui::SettingsEvent as E;
            match ev {
                E::RootsChanged => self.roots_changed(),
                E::AddRoot => self.picker = Some(FolderPicker::new("Добавить папку в библиотеку", None)),
                E::Rescan => {
                    self.start_library();
                    self.lib(LibCmd::RescanAll);
                }
                E::BindingsChanged => {
                    self.bindings = Bindings::from_settings(&self.settings);
                    self.save_settings();
                }
                E::LimitsChanged => self.images.set_budget(self.settings.performance.memory_limit_bytes()),
                E::ThemeChanged => crate::style::apply(ctx, &self.settings),
                E::RegisterAssociations => self.register_associations(),
            }
        }
    }

    fn register_associations(&self) {
        let tx = self.msgs_tx.clone();
        let wake = wake_fn(&self.ctx_cell);
        let _ = std::thread::Builder::new().name("associations".into()).spawn(move || {
            use glance_imaging::formats::FileKind;
            let mimes: Vec<&str> = FileKind::ALL.iter().map(|k| k.mime()).collect();
            let exts: Vec<&str> = FileKind::ALL
                .iter()
                .flat_map(|k| k.extensions().iter().copied())
                .collect();
            let msg = match std::env::current_exe() {
                Ok(exe) => match platform::register_file_associations(&exe, &mimes, &exts) {
                    Ok(m) => m,
                    Err(e) => format!("Не удалось зарегистрировать: {e}"),
                },
                Err(e) => format!("Не удалось определить путь программы: {e}"),
            };
            let _ = tx.send(AppMsg::Toast(msg));
            wake();
        });
    }

    fn open_editor(&mut self, path: PathBuf, from: Screen) {
        let e = &self.settings.editor;
        self.editor = Some(crate::editor::Editor::open(
            path,
            e.undo_steps,
            e.default_color,
            e.brush_size,
            wake_fn(&self.ctx_cell),
        ));
        self.editor_from = from;
        self.screen = Screen::Editor;
    }

    fn editor_frame(&mut self, ui: &mut egui::Ui) {
        let Some(mut ed) = self.editor.take() else {
            self.screen = Screen::Gallery;
            return;
        };
        let events = {
            let mut env = self.env_for(Mode::Editor);
            ed.ui(ui, &mut env)
        };
        self.loader.retain(|_| false);
        let mut close = false;
        for ev in events {
            match ev {
                crate::editor::EditorEvent::Close => close = true,
                crate::editor::EditorEvent::Saved(p) => {
                    self.images.remove(&p);
                    self.thumbs.remove(&p);
                    self.lib(LibCmd::FsChanged(vec![p]));
                }
            }
        }
        if close {
            self.screen = if self.editor_from == Screen::Viewer && self.viewer.is_some() {
                Screen::Viewer
            } else {
                Screen::Gallery
            };
        } else {
            self.editor = Some(ed);
        }
    }

    fn open_compare(&mut self, paths: Vec<PathBuf>, from: Screen) {
        let c = &self.settings.compare;
        self.compare = Some(Compare::new(paths, c.layout, c.sync, c.diff_gain));
        self.compare_from = from;
        self.screen = Screen::Compare;
    }

    fn compare_frame(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(mut cmp) = self.compare.take() else {
            self.screen = Screen::Gallery;
            return;
        };
        let events = {
            let mut env = self.env_for(Mode::Compare);
            cmp.ui(ui, &mut env)
        };
        self.loader.retain(|k| cmp.wanted(k));
        let mut close = cmp.len() < 2;
        for ev in events {
            match ev {
                CompareEvent::Close => close = true,
                CompareEvent::ToggleFullscreen => {
                    let fs = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fs));
                }
                CompareEvent::Rate(path, r) => {
                    if let Some(f) = self.model.file_by_path(&path) {
                        self.lib(LibCmd::SetRating(vec![f.id], r));
                    }
                }
                CompareEvent::ToggleFavorite(path) => {
                    if let Some(f) = self.model.file_by_path(&path) {
                        self.lib(LibCmd::SetFavorite(vec![f.id], !f.favorite));
                    }
                }
            }
        }
        if close {
            // Keep what is left for the next comparison.
            self.basket = cmp.paths();
            self.screen = if self.compare_from == Screen::Viewer && self.viewer.is_some() {
                Screen::Viewer
            } else {
                Screen::Gallery
            };
        } else {
            self.compare = Some(cmp);
        }
    }

    fn basket_ui(&mut self, ctx: &egui::Context) {
        if matches!(self.screen, Screen::Compare | Screen::Editor) {
            return;
        }
        if let crate::basket::BasketAction::Compare =
            crate::basket::ui(ctx, &mut self.basket, &mut self.thumbs, &self.loader)
        {
            let paths = std::mem::take(&mut self.basket);
            let from = self.screen;
            self.open_compare(paths, from);
        }
    }

    fn spawn_trash(&mut self, paths: Vec<PathBuf>) {
        let env = self.env_for(Mode::Gallery);
        env.trash_files(paths);
    }

    fn env_for(&mut self, mode: Mode) -> Env<'_> {
        Env {
            loader: &self.loader,
            images: &mut self.images,
            thumbs: &mut self.thumbs,
            checker: &self.checker,
            settings: &mut self.settings,
            bindings: match mode {
                Mode::Viewer => &self.bindings.viewer,
                Mode::Compare => &self.bindings.compare,
                Mode::Editor => &self.bindings.editor,
                Mode::Gallery => &self.bindings.gallery,
            },
            msgs: &self.msgs_tx,
            toasts: &mut self.toasts,
            clipboard: &mut self.clipboard,
            keep_thumbs: &self.keep_thumbs,
            ctx_cell: &self.ctx_cell,
            library: &self.model,
            modal: self.wizard.is_some()
                || self.picker.is_some()
                || self.tag_editor.is_some()
                || self.show_lost
                || self.show_watch_hint
                || self.settings_window.as_ref().is_some_and(|w| w.capturing()),
            backup_dir: self.paths.backup_dir(),
            translucent: self.translucent,
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some(w) = &mut self.wizard {
            match w.ui(ctx, &self.settings.library, &mut self.thumbs, &self.loader) {
                WizardResult::Open => {}
                WizardResult::Skipped => {
                    self.wizard = None;
                    self.settings.general.first_run_done = true;
                    self.save_settings();
                }
                WizardResult::Done(folders) => {
                    self.wizard = None;
                    self.settings.general.first_run_done = true;
                    let mut list = self.settings.library.folders.clone();
                    for f in folders {
                        add_root(&mut list, f);
                    }
                    self.settings.library.folders = list;
                    self.roots_changed();
                }
            }
        }
        if let Some(p) = &mut self.picker {
            match p.ui(ctx) {
                PickerResult::Open => {}
                PickerResult::Cancelled => {
                    self.picker = None;
                    self.move_files = None;
                }
                PickerResult::Picked(path) if self.move_files.is_some() => {
                    self.picker = None;
                    if let Some(files) = self.move_files.take() {
                        self.move_files_to(files, path);
                    }
                }
                PickerResult::Picked(path) => {
                    self.picker = None;
                    let mut list = self.settings.library.folders.clone();
                    if add_root(&mut list, WatchedFolder::new(path.clone())) {
                        self.settings.library.folders = list;
                        self.roots_changed();
                    } else {
                        self.toasts
                            .push(format!("{} уже в библиотеке", platform::display_path(&path)));
                    }
                }
            }
        }
        if let Some(ed) = &mut self.tag_editor {
            let (actions, open) = ed.ui(ctx, &self.model, &self.settings.tags.quick_tags);
            if !open {
                self.tag_editor = None;
            }
            for a in actions {
                match a {
                    crate::tags::TagAction::Add(ids, name) => self.lib(LibCmd::AddTag(ids, name)),
                    crate::tags::TagAction::Remove(ids, t) => self.lib(LibCmd::RemoveTag(ids, t)),
                    crate::tags::TagAction::SetQuick(slot, name) => {
                        let q = &mut self.settings.tags.quick_tags;
                        if q.len() < 9 {
                            q.resize(9, String::new());
                        }
                        // One slot per tag.
                        let key = glance_core::db::tag_key(&name);
                        for s in q.iter_mut() {
                            if glance_core::db::tag_key(s) == key {
                                s.clear();
                            }
                        }
                        q[slot - 1] = name;
                        self.save_settings();
                    }
                }
            }
        }
        if self.show_lost {
            let (actions, open) = crate::tags::lost_dialog(ctx, &self.model);
            self.show_lost = open && !self.model.lost.is_empty();
            for a in actions {
                match a {
                    crate::tags::LostAction::Resolve { lost, file } => self.lib(LibCmd::ResolveLost { lost, file }),
                    crate::tags::LostAction::Discard(id) => self.lib(LibCmd::DiscardLost(id)),
                }
            }
        }
        if self.show_watch_hint {
            egui::Modal::new(egui::Id::new("watch_hint")).show(ctx, |ui| {
                ui.heading("Слежение за папками ограничено");
                ui.label(platform::watch_limit_hint().unwrap_or("Слишком много отслеживаемых папок."));
                if ui.button("Понятно").clicked() {
                    self.show_watch_hint = false;
                }
            });
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let title = match (self.screen, &self.viewer) {
            (Screen::Viewer, Some(v)) => v
                .current_path()
                .map(|p| format!("{} — Glance", platform::display_name(p)))
                .unwrap_or_else(|| "Glance".into()),
            _ => "Glance".into(),
        };
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn viewer_frame(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(mut viewer) = self.viewer.take() else {
            self.screen = Screen::Gallery;
            return;
        };
        self.keep_thumbs = self.basket.iter().cloned().collect();
        viewer.crossfade = self.settings.general.animations;
        let events = {
            let mut env = self.env_for(Mode::Viewer);
            viewer.ui(ui, &mut env)
        };
        let shown = viewer.current_path().is_some_and(|p| self.images.contains(p));
        if shown && !self.first_image_logged {
            self.first_image_logged = true;
            let ms = self.started.elapsed().as_secs_f64() * 1000.0;
            tracing::info!("first image on screen after {ms:.0} ms");
        }
        // Opened directly: index the library only once the image is on screen.
        if shown && viewer.origin == Origin::Direct && self.library.is_none() && self.bench.is_none() {
            self.start_library();
        }
        if let Some(bench) = &mut self.bench {
            let idle = self.loader.pending_count() == 0;
            match bench.frame(shown, idle, !viewer.is_listing()) {
                crate::bench::BenchStep::Nothing => ctx.request_repaint_after(std::time::Duration::from_millis(5)),
                crate::bench::BenchStep::Next => {
                    viewer.bench_next(ctx.input(|i| i.time));
                    ctx.request_repaint();
                }
                crate::bench::BenchStep::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            }
        }
        self.viewer = Some(viewer);
        self.handle_viewer_events(ctx, events);
    }

    fn gallery_frame(&mut self, ui: &mut egui::Ui) {
        let mut gallery = std::mem::take(&mut self.gallery);
        let events = {
            let mut env = self.env_for(Mode::Gallery);
            gallery.ui(ui, &mut env)
        };
        // Cancel thumbnails that scrolled out of view; viewer jobs are not needed here.
        let visible: HashSet<&PathBuf> = gallery.visible.iter().collect();
        self.loader.retain(|k| match k.kind {
            JobKind::Thumb { .. } => {
                visible.contains(&k.path) || self.wizard.is_some() || self.basket.contains(&k.path)
            }
            // The picture being opened keeps decoding during the animation.
            JobKind::Display { .. } => self.open_anim.as_ref().is_some_and(|a| a.path == k.path),
            JobKind::Full | JobKind::Diff { .. } => false,
        });
        self.keep_thumbs = gallery.visible.iter().chain(self.basket.iter()).cloned().collect();
        if let Some(bench) = self.bench.as_mut().filter(|b| b.is_gallery()) {
            let ready = self.model.loaded
                && !gallery.on_screen.is_empty()
                && gallery
                    .on_screen
                    .iter()
                    .all(|p| self.thumbs.peek(p).is_some() || self.thumbs.failure(p).is_some());
            let ctx = ui.ctx();
            match bench.gallery_frame(ready) {
                crate::bench::BenchStep::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                _ => ctx.request_repaint_after(std::time::Duration::from_millis(2)),
            }
        }
        self.gallery = gallery;
        self.handle_gallery_events(events);
    }
}

impl eframe::App for GlanceApp {
    /// Runs even while the window is minimized, so a second launch can restore it.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_ipc(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        tracing::trace!("frame {}", ctx.cumulative_frame_nr());
        self.handle_library();
        self.handle_loaded(&ctx);
        self.handle_msgs();
        self.handle_dropped_files(&ctx);

        let opening = self.open_anim.as_ref().is_some_and(|a| a.opening);
        // A transparent window shows the desktop wherever nothing is painted: only the
        // viewer wants that.
        if self.translucent && (self.screen != Screen::Viewer || opening) {
            ctx.layer_painter(egui::LayerId::background()).rect_filled(
                ctx.content_rect(),
                0.0,
                ui.visuals().panel_fill,
            );
        }
        match self.screen {
            // While the picture grows out of its thumbnail the gallery stays underneath.
            Screen::Viewer if opening => self.gallery_frame(ui),
            Screen::Gallery => self.gallery_frame(ui),
            Screen::Compare => self.compare_frame(ui, &ctx),
            Screen::Editor => self.editor_frame(ui),
            Screen::Viewer => self.viewer_frame(ui, &ctx),
        }
        self.paint_open_anim(&ctx);
        self.basket_ui(&ctx);
        self.settings_window_ui(&ctx);
        self.dialogs(&ctx);
        self.update_title(&ctx);
        self.toasts.ui(&ctx);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if self.translucent {
            return [0.0; 4];
        }
        let bg = self.settings.viewer.background;
        Color32::from_rgb(bg[0], bg[1], bg[2]).to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_settings();
        // Stops the library thread cleanly (flushes the index).
        self.library = None;
    }
}
