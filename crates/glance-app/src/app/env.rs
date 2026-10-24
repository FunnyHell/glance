//! What the screens get from the application: caches, loader, settings and helpers
//! for background work.

use super::*;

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

/// Runs a short background job (EXIF, clipboard, trash, moves, folder checks) on a small
/// shared pool instead of starting a thread per job.
pub fn background(job: impl FnOnce() + Send + 'static) {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    let pool = POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .thread_name(|i| format!("background-{i}"))
            .build()
            .ok()
    });
    match pool {
        Some(pool) => pool.spawn(job),
        None => {
            let _ = std::thread::Builder::new().name("background".into()).spawn(job);
        }
    }
}

pub(super) fn wake_fn(cell: &Arc<OnceLock<egui::Context>>) -> impl Fn() + Send + Sync + 'static {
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
        background(move || {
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
        background(move || {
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
        background(move || {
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

pub(super) fn clipboard(slot: &mut Option<arboard::Clipboard>) -> Option<&mut arboard::Clipboard> {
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
