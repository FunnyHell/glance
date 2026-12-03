//! Full-window image viewer: zoom, pan, folder navigation, animations, preloading.

use crate::anim_player::AnimPlayer;
use crate::app::Env;
use crate::filmstrip::{Filmstrip, STRIP_HEIGHT};
use crate::icons;
use crate::input::{self, WheelAccumulator};
use crate::loader::{JobKey, JobKind, prio};
use crate::rename::{RenameDialog, RenameOutcome};
use crate::textures::{paint_checker, paint_level, paint_quad};
use crate::view::ViewState;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Vec2, pos2, vec2};
use glance_core::bindings::Action;
use glance_core::folder::{FileEntry, list_folder_images, sort_entries};
use glance_core::platform;
use glance_imaging::exif_info::ExifInfo;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What the viewer asks the application to do.
#[derive(Debug, Clone)]
pub enum ViewerEvent {
    Close,
    /// A file was renamed (old, new) so the library can follow.
    Renamed(PathBuf, PathBuf),
    /// A file was moved to the trash.
    Deleted(PathBuf),
    /// The user rotated a file (quarter turns clockwise, absolute).
    Rotated(PathBuf, u8),
    AddToCompare(PathBuf),
    OpenEditor(PathBuf),
    Rate(PathBuf, u8),
    ToggleFavorite(PathBuf),
    QuickTag(PathBuf, usize),
    EditTags(PathBuf),
    OpenSettings,
    ToggleFullscreen,
}

/// How the viewer was opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// From the command line / file manager: the folder is listed in the background.
    Direct,
    /// From the gallery with a known list.
    Gallery,
}

pub struct Viewer {
    pub origin: Origin,
    pub files: Vec<FileEntry>,
    pub index: usize,
    listing: Option<crossbeam_channel::Receiver<Vec<FileEntry>>>,
    pub view: ViewState,
    /// User rotation (quarter turns) per file for this session.
    rotations: HashMap<PathBuf, u8>,
    anim: Option<AnimPlayer>,
    errors: HashMap<PathBuf, String>,
    filmstrip: Filmstrip,
    wheel: WheelAccumulator,
    pub show_info: bool,
    exif: Option<(PathBuf, Option<ExifInfo>)>,
    slideshow_next: Option<f64>,
    /// When the current image was selected (for the delayed spinner).
    shown_since: f64,
    rename: Option<RenameDialog>,
    last_viewport: Rect,
    /// Screen rectangle of the shown image (for the closing animation).
    pub last_image_rect: Option<Rect>,
    /// Transition from the previous picture: path, start time, duration and kind.
    slide_from: Option<(PathBuf, f64, f64, glance_core::settings::Transition)>,
    /// Quick cross-fade when changing pictures by hand.
    pub crossfade: bool,
    /// Last time the mouse moved (full screen shows the bars while it moves).
    last_motion: f64,
    /// Direction of the last step: preloading looks further that way.
    direction: i64,
    /// The left button drag moves the window (picture smaller than the window).
    dragging_window: bool,
    /// The id of the last image the view was reset for.
    view_for: Option<PathBuf>,
}

impl Viewer {
    fn new(origin: Origin, files: Vec<FileEntry>, index: usize) -> Self {
        Self {
            origin,
            files,
            index,
            listing: None,
            view: ViewState::default(),
            rotations: HashMap::new(),
            anim: None,
            errors: HashMap::new(),
            filmstrip: Filmstrip::default(),
            wheel: WheelAccumulator::default(),
            show_info: false,
            exif: None,
            slideshow_next: None,
            shown_since: 0.0,
            rename: None,
            last_viewport: Rect::NOTHING,
            last_image_rect: None,
            slide_from: None,
            crossfade: false,
            last_motion: 0.0,
            direction: 1,
            dragging_window: false,
            view_for: None,
        }
    }

    /// Opens one file directly. The image shows at once; its folder is listed in the background.
    pub fn open_direct(
        path: PathBuf,
        sort: glance_core::settings::SortKey,
        desc: bool,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let entry = FileEntry::from_path(&path).unwrap_or_else(|| FileEntry {
            path: path.clone(),
            size: 0,
            modified: 0,
            kind: glance_imaging::formats::kind_from_path(&path).unwrap_or(glance_imaging::formats::FileKind::Jpeg),
        });
        let mut v = Self::new(Origin::Direct, vec![entry], 0);
        let (tx, rx) = crossbeam_channel::bounded(1);
        let dir = path.parent().map(Path::to_path_buf);
        let spawned = std::thread::Builder::new().name("folder-list".into()).spawn(move || {
            let mut list = dir.and_then(|d| list_folder_images(&d).ok()).unwrap_or_default();
            sort_entries(&mut list, sort, desc);
            let _ = tx.send(list);
            wake();
        });
        if spawned.is_ok() {
            v.listing = Some(rx);
        }
        v
    }

    /// Opens a list (from the gallery) at `index`, with the stored rotations.
    pub fn open_list(files: Vec<FileEntry>, index: usize, rotations: HashMap<PathBuf, u8>) -> Self {
        let index = index.min(files.len().saturating_sub(1));
        let mut v = Self::new(Origin::Gallery, files, index);
        v.rotations = rotations;
        v
    }

    pub fn current(&self) -> Option<&FileEntry> {
        self.files.get(self.index)
    }

    pub fn current_path(&self) -> Option<&Path> {
        self.current().map(|f| f.path.as_path())
    }

    /// Replaces the shown file (e.g. a second instance asked to open another file).
    pub fn is_listing(&self) -> bool {
        self.listing.is_some()
    }

    fn quarters(&self, path: &Path) -> u8 {
        self.rotations.get(path).copied().unwrap_or(0)
    }

    fn go_to(&mut self, index: usize, now: f64) {
        if self.files.is_empty() {
            return;
        }
        let index = index.min(self.files.len() - 1);
        if index != self.index {
            if self.crossfade
                && let Some(prev) = self.current_path().map(Path::to_path_buf)
            {
                self.slide_from = Some((prev, now, QUICK_FADE_SECS, glance_core::settings::Transition::Fade));
            }
            self.index = index;
            self.filmstrip.scroll_to_current = true;
            self.shown_since = now;
        }
    }

    fn step(&mut self, delta: i64, wrap: bool, now: f64) {
        self.direction = delta.signum();
        let n = self.files.len() as i64;
        if n == 0 {
            return;
        }
        let mut i = self.index as i64 + delta;
        if wrap {
            i = i.rem_euclid(n);
        } else {
            i = i.clamp(0, n - 1);
        }
        self.go_to(i as usize, now);
    }

    /// Paths around the current one, most important first.
    /// Paths around the current one, most important first: `depth` ahead in the direction
    /// of browsing and about half as many behind.
    fn window(&self, depth: usize) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Some(f) = self.current() {
            out.push(f.path.clone());
        }
        let behind = depth.div_ceil(2).max(1);
        let get = |offset: i64| {
            let i = self.index as i64 + offset;
            (i >= 0).then(|| self.files.get(i as usize)).flatten()
        };
        let dir = if self.direction < 0 { -1 } else { 1 };
        for d in 1..=depth.max(behind) {
            if d <= depth
                && let Some(f) = get(dir * d as i64)
            {
                out.push(f.path.clone());
            }
            if d <= behind
                && let Some(f) = get(-dir * d as i64)
            {
                out.push(f.path.clone());
            }
        }
        out
    }

    fn poll_listing(&mut self) {
        let Some(rx) = &self.listing else { return };
        let Ok(mut list) = rx.try_recv() else { return };
        self.listing = None;
        let Some(current) = self.current().cloned() else {
            self.files = list;
            return;
        };
        match list.iter().position(|f| platform::paths_equal(&f.path, &current.path)) {
            Some(i) => {
                // Keep the exact path object we are already showing (cache keys).
                list[i].path = current.path.clone();
                self.index = i;
            }
            None => {
                list.insert(0, current);
                self.index = 0;
            }
        }
        self.files = list;
        self.filmstrip.scroll_to_current = true;
    }

    /// Requests decoding of the current image and its neighbours, cancels the rest.
    fn schedule(&mut self, env: &mut Env<'_>, display_side: u32, need_full: bool) {
        let depth = env.settings.performance.preload_depth as usize;
        let window = self.window(depth);
        for (i, path) in window.iter().enumerate() {
            if !env.images.contains(path) && !self.errors.contains_key(path) {
                let p = if i == 0 {
                    prio::CURRENT
                } else {
                    prio::PRELOAD + i as u32
                };
                env.loader.request(
                    JobKey {
                        path: path.clone(),
                        kind: JobKind::Display { max_side: display_side },
                    },
                    p,
                );
            }
        }
        // Sharp placeholders while flipping fast: cached thumbnails arrive long before a
        // full decode from a slow disk.
        let fallback_px = env.settings.performance.thumb_px;
        for (i, path) in window.iter().enumerate().take(3) {
            if !env.images.contains(path) && env.thumbs.peek(path).is_none_or(|t| t.wants_bigger(fallback_px)) {
                env.loader.request(
                    JobKey {
                        path: path.clone(),
                        kind: JobKind::Thumb { size: fallback_px },
                    },
                    prio::CURRENT_FULL + i as u32,
                );
            }
        }
        let current = window.first().cloned();
        if need_full && let Some(cur) = &current {
            env.loader.request(
                JobKey {
                    path: cur.clone(),
                    kind: JobKind::Full,
                },
                prio::CURRENT_FULL,
            );
        }
        let visible = &self.filmstrip.visible;
        env.loader.retain(|k| match &k.kind {
            JobKind::Display { .. } => window.contains(&k.path),
            JobKind::Full => need_full && current.as_ref() == Some(&k.path),
            JobKind::Thumb { .. } => visible.contains(&k.path) || env.keep_thumb(&k.path),
            JobKind::Diff { .. } => false,
        });
        if let Some(cur) = &current {
            env.images.drop_full_except(cur);
        }
        env.images.evict(&window);
    }

    /// Records a failed decode for a path.
    pub fn set_error(&mut self, path: PathBuf, reason: String) {
        self.errors.insert(path, reason);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>) -> Vec<ViewerEvent> {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        let mut events = Vec::new();
        self.poll_listing();

        let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        let screen = ctx.content_rect();
        let near_bottom = pointer.is_some_and(|p| p.y > screen.bottom() - STRIP_HEIGHT - 10.0);
        let near_top = pointer.is_some_and(|p| p.y < screen.top() + 44.0);
        // Full screen, as in Picasa: the bars appear while the mouse moves and hide after a pause.
        if ctx.input(|i| i.pointer.delta() != Vec2::ZERO) {
            self.last_motion = now;
        }
        const BARS_SECS: f64 = 2.0;
        let recently_moved = now - self.last_motion < BARS_SECS;
        if fullscreen {
            if recently_moved {
                ctx.request_repaint_after(Duration::from_secs_f64((self.last_motion + BARS_SECS - now).max(0.05)));
            } else if !near_bottom && !near_top && self.rename.is_none() {
                ctx.set_cursor_icon(egui::CursorIcon::None);
            }
        }
        let bars = !fullscreen || recently_moved;
        let show_strip = env.settings.viewer.show_filmstrip && (bars || near_bottom) && self.files.len() > 1;
        let show_bar = bars || near_top;

        // ---- Top bar ----------------------------------------------------------------
        if show_bar {
            egui::Panel::top("viewer_bar")
                .frame(
                    egui::Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(20, 20, 22, 235))
                        .inner_margin(6.0),
                )
                .show(ui, |ui| self.top_bar(ui, env, &mut events, now));
        }

        // ---- Filmstrip -------------------------------------------------------------
        let mut strip_rect = Rect::NOTHING;
        if show_strip {
            let thumb_px = crate::filmstrip::STRIP_THUMB_PX;
            let r = egui::Panel::bottom("viewer_strip")
                .exact_size(STRIP_HEIGHT)
                .frame(egui::Frame::new().fill(Color32::from_rgb(16, 16, 18)).inner_margin(4.0))
                .show(ui, |ui| {
                    self.filmstrip
                        .ui(ui, &self.files, self.index, env.thumbs, env.loader, thumb_px)
                });
            strip_rect = r.response.rect;
            if let Some(i) = r.inner {
                self.go_to(i, now);
            }
        } else {
            self.filmstrip.visible.clear();
        }

        // ---- Info panel ------------------------------------------------------------
        if self.show_info {
            egui::Panel::right("viewer_info")
                .default_size(280.0)
                .frame(
                    egui::Frame::new()
                        .fill(Color32::from_rgb(22, 22, 24))
                        .inner_margin(10.0),
                )
                .show(ui, |ui| self.info_panel(ui, env));
        }

        // ---- Image area ------------------------------------------------------------
        let bg = env.settings.viewer.background;
        let bg = if env.translucent {
            Color32::from_rgba_unmultiplied(bg[0], bg[1], bg[2], env.settings.viewer.translucent_alpha)
        } else {
            Color32::from_rgb(bg[0], bg[1], bg[2])
        };
        let mut image_area = Rect::NOTHING;
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let rect = ui.max_rect();
            image_area = rect;
            ui.painter().rect_filled(rect, 0.0, bg);
            let resp = ui.allocate_rect(rect, Sense::click_and_drag());
            self.image_area(ui, &resp, rect, env, &mut events, now);
        });

        // ---- Keyboard & wheel ------------------------------------------------------
        let wheel_allowed = pointer.is_some_and(|p| image_area.contains(p) && !strip_rect.contains(p));
        let free = self.rename.is_none() && !env.modal;
        let triggers = input::collect(&ctx, &mut self.wheel, wheel_allowed && free);
        if free {
            let mut actions = input::actions_for(&triggers.keys, env.bindings);
            actions.extend(input::actions_for(&triggers.wheel, env.bindings));
            let anchor = pointer
                .filter(|p| image_area.contains(*p))
                .unwrap_or(image_area.center());
            for (action, trigger) in actions {
                let from_wheel = matches!(
                    trigger.input,
                    glance_core::bindings::Input::WheelUp | glance_core::bindings::Input::WheelDown
                );
                let anchor = if from_wheel { anchor } else { image_area.center() };
                self.run_action(action, env, &mut events, now, anchor, &ctx);
            }
        }

        self.rename_dialog(&ctx, env, &mut events);

        // ---- Slideshow -------------------------------------------------------------
        if let Some(next) = self.slideshow_next {
            if now >= next {
                let at_end = self.index + 1 >= self.files.len();
                if at_end && !env.settings.viewer.wrap_around {
                    self.slideshow_next = None;
                } else {
                    let prev = self.current_path().map(Path::to_path_buf);
                    self.step(1, true, now);
                    let kind = env.settings.viewer.slideshow_transition;
                    self.slide_from = if kind == glance_core::settings::Transition::None {
                        None
                    } else {
                        prev.map(|p| (p, now, SLIDE_SECS, kind))
                    };
                    self.slideshow_next = Some(now + env.settings.viewer.slideshow_interval_secs as f64);
                }
            }
            if let Some(next) = self.slideshow_next {
                ctx.request_repaint_after(Duration::from_secs_f64((next - now).max(0.01)));
            }
        }
        events
    }

    fn image_area(
        &mut self,
        ui: &mut egui::Ui,
        resp: &egui::Response,
        viewport: Rect,
        env: &mut Env<'_>,
        events: &mut Vec<ViewerEvent>,
        now: f64,
    ) {
        let ctx = ui.ctx().clone();
        self.last_viewport = viewport;
        let ppp = ctx.pixels_per_point();
        let display_side = env.display_side(&ctx);
        let Some(entry) = self.current().cloned() else {
            ui.painter().text(
                viewport.center(),
                Align2::CENTER_CENTER,
                "Нет изображений",
                FontId::proportional(18.0),
                Color32::GRAY,
            );
            return;
        };
        let path = entry.path.clone();

        // A new image: reset the view.
        if self.view_for.as_ref() != Some(&path) {
            self.view.reset(self.quarters(&path));
            self.view_for = Some(path.clone());
            self.exif = None;
            if self.anim.as_ref().is_some_and(|a| a.path != path) {
                self.anim = None;
            }
        }

        // Source size: real image if decoded, otherwise from the thumbnail.
        let cached_dims = env
            .images
            .peek(&path)
            .map(|c| (c.full_width, c.full_height, c.animated));
        let thumb_dims = env.thumbs.peek(&path).map(|t| (t.source_width, t.source_height));
        let dims = cached_dims.map(|(w, h, _)| (w, h)).or(thumb_dims);
        let animated = cached_dims.is_some_and(|(_, _, a)| a);

        // Animations get their own player.
        if animated && self.anim.is_none() {
            let budget = (env.settings.performance.memory_limit_bytes() / 4).min(128 * 1024 * 1024);
            self.anim = Some(AnimPlayer::start(&ctx, &path, budget, env.max_texture_side(&ctx)));
        }

        let mut need_full = false;
        if let Some((w, h)) = dims {
            let image = vec2(w as f32, h as f32);
            // Panning with the left button.
            let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            if resp.drag_started_by(egui::PointerButton::Primary) && !fullscreen && !self.view.can_pan(image, viewport)
            {
                // Nothing to pan: drag the window instead.
                self.dragging_window = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if resp.drag_stopped() {
                self.dragging_window = false;
            }
            if resp.dragged_by(egui::PointerButton::Primary) && !self.dragging_window {
                self.view.pan(resp.drag_delta(), image, viewport);
            }
            self.view.update(image, viewport, now);
            if self.view.is_animating() {
                ctx.request_repaint();
            }
            let display_px = w as f32 * self.view.zoom * ppp;
            // Slideshow transition: the previous picture fades or slides out.
            let (mut tint, mut offset) = (Color32::WHITE, Vec2::ZERO);
            let painter = ui.painter_at(viewport);
            if let Some((prev, t0, secs, kind)) = self.slide_from.clone() {
                let t = ((now - t0) / secs).clamp(0.0, 1.0) as f32;
                if t >= 1.0 || prev == path {
                    self.slide_from = None;
                } else {
                    ctx.request_repaint();
                    let k = t * t * (3.0 - 2.0 * t);
                    let slide = kind == glance_core::settings::Transition::Slide;
                    let (prev_tint, prev_off) = if slide {
                        offset = vec2(viewport.width() * (1.0 - k), 0.0);
                        (Color32::WHITE, vec2(-viewport.width() * k, 0.0))
                    } else {
                        tint = Color32::from_white_alpha((k * 255.0) as u8);
                        (Color32::from_white_alpha(((1.0 - k) * 255.0) as u8), Vec2::ZERO)
                    };
                    draw_fitted(&painter, env, &prev, viewport, prev_tint, prev_off, ppp);
                }
            }
            let img_to_screen = |p: Pos2| snap(self.view.image_to_screen(p, image, viewport), ppp) + offset;
            let img_rect = self.view.image_rect(image, viewport);
            self.last_image_rect = Some(img_rect);
            let has_alpha = env.images.peek(&path).is_some_and(|c| c.has_alpha) || animated;
            if has_alpha && offset == Vec2::ZERO && tint == Color32::WHITE {
                paint_checker(&painter, env.checker, img_rect.intersect(viewport));
            }

            let mut drawn = false;
            if let Some(player) = self.anim.as_mut().filter(|a| a.path == path) {
                if let Some(next) = player.update(&ctx) {
                    ctx.request_repaint_after(next);
                }
                if let Some(tex) = player.texture() {
                    let corners = [
                        img_to_screen(pos2(0.0, 0.0)),
                        img_to_screen(pos2(image.x, 0.0)),
                        img_to_screen(image.to_pos2()),
                        img_to_screen(pos2(0.0, image.y)),
                    ];
                    paint_quad(&painter, tex.id(), corners, tint);
                    drawn = true;
                }
            }
            if !drawn && let Some(c) = env.images.get(&path) {
                need_full = c.needs_full(display_px);
                if let Some(level) = c.best_level(display_px) {
                    paint_level(&painter, level, w, h, &img_to_screen, tint);
                    drawn = true;
                }
            }
            if !drawn && let Some(t) = env.thumbs.get(&path) {
                // Stretched thumbnail while the full image is decoding: no blank flash.
                let corners = [
                    img_to_screen(pos2(0.0, 0.0)),
                    img_to_screen(pos2(image.x, 0.0)),
                    img_to_screen(image.to_pos2()),
                    img_to_screen(pos2(0.0, image.y)),
                ];
                paint_quad(&painter, t.tex.id(), corners, tint);
                drawn = true;
            }
            if !drawn {
                self.spinner(&painter, viewport, now, &ctx);
            }
            if let Some(err) = self.anim.as_ref().and_then(|a| a.error.clone()) {
                placeholder(&painter, viewport, &format!("Ошибка анимации: {err}"));
            }
        } else if let Some(err) = self.errors.get(&path) {
            placeholder(
                &ui.painter_at(viewport),
                viewport,
                &format!("Не удалось открыть файл\n{err}"),
            );
        } else {
            self.spinner(&ui.painter_at(viewport), viewport, now, &ctx);
        }

        // Mouse button bindings on the image (double click, middle click, extra buttons).
        let mods = input::mods_of(ctx.input(|i| i.modifiers));
        for action in input::pointer_actions(resp, env.bindings, mods) {
            let anchor = resp.interact_pointer_pos().unwrap_or(viewport.center());
            self.run_action(action, env, events, now, anchor, &ctx);
        }
        if resp.dragged() && !self.dragging_window {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        self.context_menu(resp, env, events, now);
        self.schedule(env, display_side, need_full);
    }

    fn spinner(&self, painter: &egui::Painter, viewport: Rect, now: f64, ctx: &egui::Context) {
        // Show nothing for the first 150 ms: most images arrive sooner.
        if now - self.shown_since < 0.15 {
            ctx.request_repaint_after(Duration::from_millis(150));
            return;
        }
        let t = now as f32 * 4.0;
        let c = viewport.center();
        for i in 0..8 {
            let a = t + i as f32 * std::f32::consts::TAU / 8.0;
            let alpha = (i as f32 / 8.0 * 200.0) as u8 + 30;
            painter.circle_filled(c + vec2(a.cos(), a.sin()) * 18.0, 3.0, Color32::from_white_alpha(alpha));
        }
        ctx.request_repaint_after(Duration::from_millis(33));
    }

    fn context_menu(&mut self, resp: &egui::Response, env: &mut Env<'_>, events: &mut Vec<ViewerEvent>, now: f64) {
        if self.current().is_none() {
            return;
        }
        let ctx = resp.ctx.clone();
        let center = self.last_viewport.center();
        resp.context_menu(|ui| {
            let act = |ui: &mut egui::Ui,
                       label: &str,
                       action: Action,
                       this: &mut Self,
                       env: &mut Env<'_>,
                       events: &mut Vec<ViewerEvent>| {
                if ui.button(label).clicked() {
                    this.run_action(action, env, events, now, center, &ctx);
                    ui.close();
                }
            };
            act(ui, "Вписать в окно", Action::FitToWindow, self, env, events);
            act(ui, "Масштаб 100%", Action::ActualSize, self, env, events);
            ui.separator();
            act(ui, "Повернуть по часовой", Action::RotateCw, self, env, events);
            act(ui, "Повернуть против часовой", Action::RotateCcw, self, env, events);
            ui.separator();
            act(ui, "Копировать изображение", Action::CopyImage, self, env, events);
            act(ui, "Копировать путь", Action::CopyPath, self, env, events);
            act(ui, "Показать в папке", Action::ShowInFolder, self, env, events);
            ui.separator();
            act(ui, "Добавить к сравнению (C)", Action::AddToCompare, self, env, events);
            act(ui, "Теги… (T)", Action::EditTags, self, env, events);
            act(ui, "Редактировать (E)", Action::OpenEditor, self, env, events);
            act(ui, "Избранное (H)", Action::ToggleFavorite, self, env, events);
            ui.separator();
            act(ui, "Переименовать…", Action::Rename, self, env, events);
            act(ui, "Удалить в корзину", Action::Delete, self, env, events);
        });
    }

    fn top_bar(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>, events: &mut Vec<ViewerEvent>, now: f64) {
        let ctx = ui.ctx().clone();
        let center = self.last_viewport.center();
        ui.horizontal(|ui| {
            if ui
                .button(format!("{} Назад", icons::BACK))
                .on_hover_text("Esc")
                .clicked()
            {
                events.push(ViewerEvent::Close);
            }
            ui.separator();
            if let Some(f) = self.current() {
                ui.label(
                    egui::RichText::new(f.name_lossy())
                        .strong()
                        .color(Color32::from_gray(230)),
                );
                if !self.files.is_empty() {
                    ui.label(
                        egui::RichText::new(format!("{} / {}", self.index + 1, self.files.len())).color(Color32::GRAY),
                    );
                }
                if let Some(c) = env.images.peek(&f.path) {
                    ui.label(egui::RichText::new(format!("{}×{}", c.full_width, c.full_height)).color(Color32::GRAY));
                }
                ui.label(egui::RichText::new(format!("{:.0}%", self.view.zoom * 100.0)).color(Color32::GRAY));
            }
            if self.is_listing() {
                ui.spinner();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut b = |ui: &mut egui::Ui, text: &str, tip: &str, action: Action, this: &mut Self| {
                    if ui.button(text).on_hover_text(tip).clicked() {
                        this.run_action(action, env, events, now, center, &ctx);
                    }
                };
                b(
                    ui,
                    icons::FULLSCREEN,
                    "Полный экран (F11)",
                    Action::ToggleFullscreen,
                    self,
                );
                b(ui, icons::INFO, "Информация (I)", Action::ToggleInfo, self);
                b(ui, icons::TRASH, "В корзину (Del)", Action::Delete, self);
                b(
                    ui,
                    icons::COMPARE,
                    "Добавить к сравнению (C)",
                    Action::AddToCompare,
                    self,
                );
                b(ui, icons::EDIT, "Редактор (E)", Action::OpenEditor, self);
                b(ui, icons::ROTATE_CW, "Повернуть (R)", Action::RotateCw, self);
                b(ui, icons::ROTATE_CCW, "Повернуть (Shift+R)", Action::RotateCcw, self);
                b(ui, "1:1", "100% (1)", Action::ActualSize, self);
                b(ui, icons::FIT, "Вписать (0)", Action::FitToWindow, self);
                if let Some((paused, count, idx)) =
                    self.anim.as_ref().map(|a| (a.paused, a.frame_count, a.current_index))
                {
                    let label = if paused { icons::PLAY } else { icons::PAUSE };
                    if ui.button(label).on_hover_text("Пауза (Пробел)").clicked() {
                        self.run_action(Action::PlayPause, env, events, now, center, &ctx);
                    }
                    if let Some(n) = count {
                        ui.label(egui::RichText::new(format!("кадр {}/{}", idx + 1, n)).color(Color32::GRAY));
                    }
                }
                if self.slideshow_next.is_some() {
                    ui.label(egui::RichText::new("слайд-шоу").color(Color32::from_rgb(120, 180, 255)));
                }
            });
        });
    }

    fn info_panel(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>) {
        let Some(entry) = self.current().cloned() else { return };
        let path = entry.path.clone();
        if self.exif.as_ref().map(|(p, _)| p) != Some(&path) {
            self.exif = Some((path.clone(), None));
            env.request_exif(path.clone());
        }
        ui.heading("Информация");
        ui.add_space(6.0);
        egui::Grid::new("info_grid")
            .num_columns(2)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                let mut row = |k: &str, v: String| {
                    ui.label(egui::RichText::new(k).color(Color32::GRAY));
                    ui.add(egui::Label::new(v).wrap());
                    ui.end_row();
                };
                row("Имя", entry.name_lossy().into_owned());
                row(
                    "Папка",
                    entry.path.parent().map(platform::display_path).unwrap_or_default(),
                );
                if let Some(c) = env.images.peek(&path) {
                    row("Размеры", format!("{} × {}", c.full_width, c.full_height));
                    let mp = c.full_width as f64 * c.full_height as f64 / 1e6;
                    row("Мегапиксели", format!("{mp:.1}"));
                }
                row("Размер файла", human_size(entry.size));
                row("Тип", entry.kind.label().to_string());
                row("Изменён", glance_imaging::exif_info::format_timestamp(entry.modified));
                if let Some((_, Some(info))) = &self.exif {
                    if let Some(d) = info.date_taken {
                        row("Снято", glance_imaging::exif_info::format_timestamp(d));
                    }
                    if let Some(c) = info.camera() {
                        row("Камера", c);
                    }
                    if let Some(l) = &info.lens {
                        row("Объектив", l.clone());
                    }
                    if let Some(e) = &info.exposure {
                        row("Выдержка", e.clone());
                    }
                    if let Some(f) = &info.f_number {
                        row("Диафрагма", f.clone());
                    }
                    if let Some(i) = &info.iso {
                        row("ISO", i.clone());
                    }
                    if let (Some(lat), Some(lon)) = (info.latitude, info.longitude) {
                        let loc = glance_imaging::exif_info::lookup_location(lat, lon);
                        let gps_str = match loc {
                            Some(loc) => format!("{lat:.4}, {lon:.4} ({loc})"),
                            None => format!("{lat:.4}, {lon:.4}"),
                        };
                        row("GPS", gps_str);
                    }
                    if let Some(f) = &info.focal_length {
                        row("Фокусное", f.clone());
                    }
                }
                for (k, v) in env.file_extra_info(&path) {
                    row(&k, v);
                }
            });
    }

    /// Stores EXIF that was read in the background.
    pub fn set_exif(&mut self, path: PathBuf, info: Option<ExifInfo>) {
        if self.exif.as_ref().is_some_and(|(p, _)| *p == path) {
            self.exif = Some((path, info));
        }
    }

    fn rename_dialog(&mut self, ctx: &egui::Context, env: &mut Env<'_>, events: &mut Vec<ViewerEvent>) {
        let Some(dlg) = &mut self.rename else { return };
        match dlg.ui(ctx) {
            RenameOutcome::Open => {}
            RenameOutcome::Cancelled => self.rename = None,
            RenameOutcome::Submit(target) => match env.rename_file(&dlg.path, &target) {
                Ok(()) => {
                    let old = dlg.path.clone();
                    for f in &mut self.files {
                        if f.path == old {
                            f.path = target.clone();
                        }
                    }
                    env.images.remove(&old);
                    env.thumbs.remove(&old);
                    if self.view_for.as_ref() == Some(&old) {
                        self.view_for = Some(target.clone());
                    }
                    if let Some(q) = self.rotations.remove(&old) {
                        self.rotations.insert(target.clone(), q);
                    }
                    events.push(ViewerEvent::Renamed(old, target));
                    self.rename = None;
                }
                Err(e) => dlg.error = Some(e),
            },
        }
    }

    pub fn run_action(
        &mut self,
        action: Action,
        env: &mut Env<'_>,
        events: &mut Vec<ViewerEvent>,
        now: f64,
        anchor: Pos2,
        ctx: &egui::Context,
    ) {
        let viewport = self.last_viewport;
        let image = self
            .current()
            .and_then(|f| {
                env.images
                    .peek(&f.path)
                    .map(|c| (c.full_width, c.full_height))
                    .or_else(|| env.thumbs.peek(&f.path).map(|t| (t.source_width, t.source_height)))
            })
            .map(|(w, h)| vec2(w as f32, h as f32));
        let animate = env.settings.general.effects();
        let step = env.settings.viewer.zoom_step;
        let wrap = env.settings.viewer.wrap_around;
        let path = self.current_path().map(Path::to_path_buf);
        match action {
            Action::NextImage => self.step(1, wrap, now),
            Action::PrevImage => self.step(-1, wrap, now),
            Action::FirstImage => self.go_to(0, now),
            Action::LastImage => self.go_to(self.files.len().saturating_sub(1), now),
            Action::ZoomIn => self.view.zoom_by(step, anchor, viewport, now, animate),
            Action::ZoomOut => self.view.zoom_by(1.0 / step, anchor, viewport, now, animate),
            Action::FitToWindow => {
                if let Some(img) = image {
                    self.view.zoom_to_fit(img, viewport, now, animate);
                }
            }
            Action::ActualSize => {
                let target = 1.0 / ctx.pixels_per_point();
                self.view.zoom_to(target, anchor, viewport, now, animate, false);
            }
            Action::ToggleFitActual => {
                if let Some(img) = image {
                    if self.view.fit {
                        let target = 1.0 / ctx.pixels_per_point();
                        self.view.zoom_to(target, anchor, viewport, now, animate, false);
                    } else {
                        self.view.zoom_to_fit(img, viewport, now, animate);
                    }
                }
            }
            Action::ToggleFullscreen => events.push(ViewerEvent::ToggleFullscreen),
            // Browser-style "back" always returns to the gallery, even from full screen.
            Action::NavBack => {
                self.slideshow_next = None;
                events.push(ViewerEvent::Close);
            }
            Action::Close => {
                let back_to_gallery = self.origin == Origin::Gallery && env.settings.viewer.open_fullscreen;
                if self.slideshow_next.is_some() {
                    self.slideshow_next = None;
                } else if ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) && !back_to_gallery {
                    events.push(ViewerEvent::ToggleFullscreen);
                } else {
                    events.push(ViewerEvent::Close);
                }
            }
            Action::RotateCw | Action::RotateCcw => {
                if let Some(p) = &path {
                    self.view.rotate(action == Action::RotateCw);
                    self.rotations.insert(p.clone(), self.view.quarters);
                    events.push(ViewerEvent::Rotated(p.clone(), self.view.quarters));
                }
            }
            Action::Delete => {
                if let Some(p) = path {
                    self.delete_current(env, events, p, now);
                }
            }
            Action::PlayPause | Action::Slideshow => {
                let has_anim = self.anim.as_ref().is_some_and(|a| Some(&a.path) == path.as_ref());
                let pauses_anim = env.settings.viewer.space_pauses_animation;
                if action == Action::PlayPause && has_anim && pauses_anim {
                    if let Some(a) = &mut self.anim {
                        a.toggle_pause();
                    }
                } else if action == Action::Slideshow && !(has_anim && pauses_anim) {
                    self.slideshow_next = match self.slideshow_next {
                        Some(_) => None,
                        None => Some(now + env.settings.viewer.slideshow_interval_secs as f64),
                    };
                }
            }
            Action::NextFrame => {
                if let Some(a) = &mut self.anim {
                    a.step_forward(ctx);
                }
            }
            Action::PrevFrame => {
                if let Some(a) = &mut self.anim {
                    a.step_back(ctx);
                }
            }
            Action::ToggleInfo => self.show_info = !self.show_info,
            Action::OpenEditor => {
                if let Some(p) = path {
                    events.push(ViewerEvent::OpenEditor(p));
                }
            }
            Action::AddToCompare => {
                if let Some(p) = path {
                    events.push(ViewerEvent::AddToCompare(p));
                }
            }
            Action::CopyImage => {
                if let Some(p) = path {
                    env.copy_image(p);
                }
            }
            Action::CopyPath => {
                if let Some(p) = path {
                    env.copy_text(platform::display_path(&p));
                }
            }
            Action::ShowInFolder => {
                if let Some(p) = path
                    && let Err(e) = platform::reveal_in_file_manager(&p)
                {
                    env.toast(format!("Не удалось открыть файловый менеджер: {e}"));
                }
            }
            Action::Rename => {
                if let Some(p) = path {
                    self.rename = Some(RenameDialog::new(p));
                }
            }
            Action::ToggleFavorite => {
                if let Some(p) = path {
                    events.push(ViewerEvent::ToggleFavorite(p));
                }
            }
            Action::EditTags => {
                if let Some(p) = path {
                    events.push(ViewerEvent::EditTags(p));
                }
            }
            Action::Settings => events.push(ViewerEvent::OpenSettings),
            other => {
                if let (Some(r), Some(p)) = (other.rating(), path.clone()) {
                    events.push(ViewerEvent::Rate(p, r));
                } else if let (Some(slot), Some(p)) = (other.quick_tag(), path) {
                    events.push(ViewerEvent::QuickTag(p, slot));
                }
            }
        }
    }

    fn delete_current(&mut self, env: &mut Env<'_>, events: &mut Vec<ViewerEvent>, path: PathBuf, now: f64) {
        env.trash_file(path.clone());
        if let Some(i) = self.files.iter().position(|f| f.path == path) {
            self.files.remove(i);
            if self.index >= self.files.len() {
                self.index = self.files.len().saturating_sub(1);
            }
        }
        env.images.remove(&path);
        env.thumbs.remove(&path);
        self.view_for = None;
        self.shown_since = now;
        self.filmstrip.scroll_to_current = true;
        events.push(ViewerEvent::Deleted(path));
        if self.files.is_empty() {
            events.push(ViewerEvent::Close);
        }
    }

    /// Next image without any side effects (benchmarks).
    pub fn bench_next(&mut self, now: f64) {
        self.step(1, true, now);
    }
}

/// Duration of slideshow transitions.
const SLIDE_SECS: f64 = 0.45;
/// Cross-fade when flipping by hand: short enough not to slow fast browsing down.
const QUICK_FADE_SECS: f64 = 0.11;

/// Draws a picture fitted into `viewport` (used for transitions and the opening animation).
pub fn draw_fitted(
    painter: &egui::Painter,
    env: &mut Env<'_>,
    path: &Path,
    viewport: Rect,
    tint: Color32,
    offset: Vec2,
    ppp: f32,
) {
    let dims = env
        .images
        .peek(path)
        .map(|c| (c.full_width, c.full_height))
        .or_else(|| env.thumbs.peek(path).map(|t| (t.source_width, t.source_height)));
    let Some((w, h)) = dims else { return };
    let size = vec2(w as f32, h as f32);
    let zoom = crate::view::fit_zoom(size, viewport.size(), 1.0);
    let rect = Rect::from_center_size(viewport.center() + offset, size * zoom);
    let to_screen = |p: Pos2| rect.min + p.to_vec2() * zoom;
    if let Some(c) = env.images.get(path) {
        if let Some(level) = c.best_level(w as f32 * zoom * ppp) {
            paint_level(painter, level, w, h, &to_screen, tint);
        }
    } else if let Some(t) = env.thumbs.get(path) {
        painter.image(t.tex.id(), rect, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), tint);
    }
}

/// Rounds a screen point to the physical pixel grid (sharp 100% display).
fn snap(p: Pos2, ppp: f32) -> Pos2 {
    pos2((p.x * ppp).round() / ppp, (p.y * ppp).round() / ppp)
}

fn placeholder(painter: &egui::Painter, viewport: Rect, text: &str) {
    let c = viewport.center();
    painter.rect_filled(
        Rect::from_center_size(c, Vec2::new(420.0, 120.0)),
        8.0,
        Color32::from_rgb(40, 30, 30),
    );
    painter.text(
        c,
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(16.0),
        Color32::from_rgb(230, 170, 160),
    );
}

pub fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} Б")
    } else if b < KB * KB {
        format!("{:.1} КБ", b / KB)
    } else if b < KB * KB * KB {
        format!("{:.1} МБ", b / KB / KB)
    } else {
        format!("{:.2} ГБ", b / KB / KB / KB)
    }
}
