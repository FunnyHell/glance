//! Comparing 2–4 images: layouts, synchronised zoom and pan, and wipe / overlay / difference
//! modes for two images.

use crate::app::Env;
use crate::icons;
use crate::input::{self, WheelAccumulator};
use crate::loader::{JobKey, JobKind, prio};
use crate::textures::{paint_checker, paint_level, to_color_image};
use crate::view::ViewState;
use crate::viewer::human_size;
use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, TextureOptions, Vec2, pos2, vec2,
};
use glance_core::bindings::{Action, Input};
use glance_core::folder::{list_folder_images, sort_entries};
use glance_core::platform;
use glance_core::settings::{CompareLayout, SortKey};
use glance_imaging::Rgba;
use std::path::{Path, PathBuf};

pub const MAX_ITEMS: usize = 4;
const INFO_H: f32 = 30.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpMode {
    Side,
    Wipe,
    Overlay,
    Diff,
}

pub enum CompareEvent {
    Close,
    ToggleFullscreen,
    Rate(PathBuf, u8),
    ToggleFavorite(PathBuf),
}

struct Pane {
    path: PathBuf,
    view: ViewState,
    size_bytes: u64,
}

struct DiffState {
    a: PathBuf,
    b: PathBuf,
    raw: Option<Rgba>,
    tex: Option<TextureHandle>,
    gain: f32,
    error: Option<String>,
}

pub struct Compare {
    panes: Vec<Pane>,
    pub layout: CompareLayout,
    pub mode: CmpMode,
    pub sync: bool,
    wipe: f32,
    alpha: f32,
    pub gain: f32,
    /// The pane the user interacted with last; others follow it when synchronised.
    leader: usize,
    diff: Option<DiffState>,
    replace: Option<(usize, Vec<PathBuf>)>,
    wheel: WheelAccumulator,
    viewports: Vec<Rect>,
    dragging_wipe: bool,
}

fn file_size(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

impl Compare {
    pub fn new(paths: Vec<PathBuf>, layout: CompareLayout, sync: bool, gain: f32) -> Self {
        let panes = paths
            .into_iter()
            .take(MAX_ITEMS)
            .map(|p| Pane {
                size_bytes: file_size(&p),
                path: p,
                view: ViewState::default(),
            })
            .collect();
        Self {
            panes,
            layout,
            mode: CmpMode::Side,
            sync,
            wipe: 0.5,
            alpha: 0.5,
            gain,
            leader: 0,
            diff: None,
            replace: None,
            wheel: WheelAccumulator::default(),
            viewports: Vec::new(),
            dragging_wipe: false,
        }
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        self.panes.iter().map(|p| p.path.clone()).collect()
    }

    pub fn len(&self) -> usize {
        self.panes.len()
    }

    /// Pane rectangles for the current layout.
    fn layout_rects(&self, area: Rect) -> Vec<Rect> {
        let n = self.panes.len();
        if n == 0 {
            return Vec::new();
        }
        if self.mode != CmpMode::Side {
            return vec![area];
        }
        let layout = match self.layout {
            CompareLayout::Auto => match n {
                1 | 2 => CompareLayout::SideBySide,
                3 => CompareLayout::Row,
                _ => CompareLayout::Grid,
            },
            other => other,
        };
        let gap = 4.0;
        let split = |count: usize, horizontal: bool| -> Vec<Rect> {
            (0..count)
                .map(|i| {
                    if horizontal {
                        let w = (area.width() - gap * (count as f32 - 1.0)) / count as f32;
                        Rect::from_min_size(
                            pos2(area.left() + i as f32 * (w + gap), area.top()),
                            vec2(w, area.height()),
                        )
                    } else {
                        let h = (area.height() - gap * (count as f32 - 1.0)) / count as f32;
                        Rect::from_min_size(
                            pos2(area.left(), area.top() + i as f32 * (h + gap)),
                            vec2(area.width(), h),
                        )
                    }
                })
                .collect()
        };
        match layout {
            CompareLayout::SideBySide | CompareLayout::Row | CompareLayout::Auto => split(n, true),
            CompareLayout::Stacked => split(n, false),
            CompareLayout::Grid => {
                let w = (area.width() - gap) / 2.0;
                let h = (area.height() - gap) / 2.0;
                (0..n)
                    .map(|i| {
                        let (c, r) = (i % 2, i / 2);
                        Rect::from_min_size(
                            pos2(area.left() + c as f32 * (w + gap), area.top() + r as f32 * (h + gap)),
                            vec2(w, h),
                        )
                    })
                    .collect()
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>) -> Vec<CompareEvent> {
        let mut events = Vec::new();
        if self.panes.len() < 2 && self.mode != CmpMode::Side {
            self.mode = CmpMode::Side;
        }
        egui::Panel::top("compare_bar")
            .frame(egui::Frame::new().fill(Color32::from_rgb(20, 20, 22)).inner_margin(6.0))
            .show(ui, |ui| self.toolbar(ui, env, &mut events));

        let bg = env.settings.viewer.background;
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let area = ui.max_rect();
            ui.painter()
                .rect_filled(area, 0.0, Color32::from_rgb(bg[0], bg[1], bg[2]));
            let rects = self.layout_rects(area);
            self.viewports.clear();
            match self.mode {
                CmpMode::Side => {
                    for (i, r) in rects.iter().enumerate() {
                        let img = Rect::from_min_max(r.min, pos2(r.max.x, r.max.y - INFO_H));
                        self.viewports.push(img);
                        self.pane_ui(ui, env, i, img, &mut events);
                        let info = Rect::from_min_max(pos2(r.min.x, r.max.y - INFO_H), r.max);
                        self.info_bar(ui, env, i, info, &mut events);
                    }
                }
                _ => {
                    let r = rects[0];
                    let img = Rect::from_min_max(r.min, pos2(r.max.x, r.max.y - INFO_H));
                    self.viewports.push(img);
                    self.two_image_ui(ui, env, img);
                    let info = Rect::from_min_max(pos2(r.min.x, r.max.y - INFO_H), r.max);
                    let half = info.width() / 2.0;
                    for i in 0..2 {
                        let ir = Rect::from_min_size(info.min + vec2(i as f32 * half, 0.0), vec2(half, INFO_H));
                        self.info_bar(ui, env, i, ir, &mut events);
                    }
                }
            }
        });
        self.keyboard(ui.ctx(), env, &mut events);
        self.replace_popup(ui.ctx(), env);
        self.request_images(env, ui.ctx());
        events
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>, events: &mut Vec<CompareEvent>) {
        ui.horizontal(|ui| {
            if ui
                .button(format!("{} Назад", icons::BACK))
                .on_hover_text("Esc")
                .clicked()
            {
                events.push(CompareEvent::Close);
            }
            ui.separator();
            ui.label(RichText::new(format!("Сравнение: {}", self.panes.len())).strong());
            ui.separator();
            if self.panes.len() == 2 {
                for (m, label) in [
                    (CmpMode::Side, "Рядом"),
                    (CmpMode::Wipe, "Шторка"),
                    (CmpMode::Overlay, "Наложение"),
                    (CmpMode::Diff, "Разница"),
                ] {
                    if ui.selectable_label(self.mode == m, label).clicked() {
                        self.mode = m;
                    }
                }
                ui.separator();
            }
            if self.mode == CmpMode::Side {
                egui::ComboBox::from_id_salt("cmp_layout")
                    .selected_text(layout_label(self.layout))
                    .show_ui(ui, |ui| {
                        for l in [
                            CompareLayout::Auto,
                            CompareLayout::SideBySide,
                            CompareLayout::Stacked,
                            CompareLayout::Row,
                            CompareLayout::Grid,
                        ] {
                            ui.selectable_value(&mut self.layout, l, layout_label(l));
                        }
                    });
                if ui.checkbox(&mut self.sync, "Синхронно").changed() {
                    env.settings.compare.sync = self.sync;
                }
            }
            match self.mode {
                CmpMode::Overlay => {
                    ui.add(egui::Slider::new(&mut self.alpha, 0.0..=1.0).text("Прозрачность"));
                }
                CmpMode::Diff => {
                    if ui
                        .add(
                            egui::Slider::new(&mut self.gain, 1.0..=32.0)
                                .logarithmic(true)
                                .text("Усиление"),
                        )
                        .changed()
                    {
                        env.settings.compare.diff_gain = self.gain;
                    }
                }
                CmpMode::Wipe => {
                    ui.label(RichText::new("Перетаскивайте линию мышью").color(Color32::GRAY));
                }
                CmpMode::Side => {}
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(icons::FULLSCREEN)
                    .on_hover_text("Полный экран (F11)")
                    .clicked()
                {
                    events.push(CompareEvent::ToggleFullscreen);
                }
                if ui.button(icons::FIT).on_hover_text("Вписать (0)").clicked() {
                    for p in &mut self.panes {
                        p.view.reset(p.view.quarters);
                    }
                }
            });
        });
    }

    /// Draws one image of a pane. Returns the image size if known.
    fn draw_image(
        painter: &egui::Painter,
        env: &mut Env<'_>,
        path: &Path,
        view: &ViewState,
        viewport: Rect,
        ppp: f32,
        tint: Color32,
    ) -> Option<Vec2> {
        let (w, h) = env
            .images
            .peek(path)
            .map(|c| (c.full_width, c.full_height))
            .or_else(|| env.thumbs.peek(path).map(|t| (t.source_width, t.source_height)))?;
        let image = vec2(w as f32, h as f32);
        let to_screen = |p: Pos2| view.image_to_screen(p, image, viewport);
        if env.images.peek(path).is_some_and(|c| c.has_alpha) && tint == Color32::WHITE {
            paint_checker(
                painter,
                env.checker,
                view.image_rect(image, viewport).intersect(viewport),
            );
        }
        let display_px = w as f32 * view.zoom * ppp;
        if let Some(c) = env.images.get(path) {
            if c.needs_full(display_px) {
                env.loader.request(
                    JobKey {
                        path: path.to_path_buf(),
                        kind: JobKind::Full,
                    },
                    prio::CURRENT_FULL,
                );
            }
            if let Some(level) = c.best_level(display_px) {
                paint_level(painter, level, w, h, &to_screen, tint);
            }
        } else if let Some(t) = env.thumbs.get(path) {
            let corners = [
                to_screen(pos2(0.0, 0.0)),
                to_screen(pos2(image.x, 0.0)),
                to_screen(image.to_pos2()),
                to_screen(pos2(0.0, image.y)),
            ];
            crate::textures::paint_quad(painter, t.tex.id(), corners, tint);
        }
        Some(image)
    }

    fn image_size(env: &Env<'_>, path: &Path) -> Option<Vec2> {
        env.images
            .peek(path)
            .map(|c| vec2(c.full_width as f32, c.full_height as f32))
            .or_else(|| {
                env.thumbs
                    .peek(path)
                    .map(|t| vec2(t.source_width as f32, t.source_height as f32))
            })
    }

    fn pane_ui(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut Env<'_>,
        i: usize,
        viewport: Rect,
        events: &mut Vec<CompareEvent>,
    ) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|inp| inp.time);
        let ppp = ctx.pixels_per_point();
        let resp = ui.interact(viewport, ui.id().with(("pane", i)), Sense::click_and_drag());
        let path = self.panes[i].path.clone();
        let Some(image) = Self::image_size(env, &path) else {
            ui.painter().text(
                viewport.center(),
                Align2::CENTER_CENTER,
                "…",
                FontId::proportional(24.0),
                Color32::GRAY,
            );
            return;
        };
        if resp.hovered() || resp.dragged() {
            self.leader = i;
        }
        // Pan and zoom of this pane.
        if resp.dragged_by(egui::PointerButton::Primary) {
            self.panes[i].view.pan(resp.drag_delta(), image, viewport);
            self.leader = i;
        }
        if resp.double_clicked() {
            let v = &mut self.panes[i].view;
            v.zoom_to_fit(image, viewport, now, env.settings.general.animations);
        }
        if resp.hovered() {
            let triggers = input::collect(&ctx, &mut self.wheel, true);
            let anchor = resp.hover_pos().unwrap_or(viewport.center());
            for (action, t) in input::actions_for(&triggers.wheel, env.bindings) {
                if matches!(t.input, Input::WheelUp | Input::WheelDown) {
                    let step = env.settings.viewer.zoom_step;
                    let f = match action {
                        Action::ZoomIn => step,
                        Action::ZoomOut => 1.0 / step,
                        _ => continue,
                    };
                    self.panes[i]
                        .view
                        .zoom_by(f, anchor, viewport, now, env.settings.general.animations);
                }
            }
        }
        if resp.middle_clicked() {
            events.push(CompareEvent::Close);
        }
        self.panes[i].view.update(image, viewport, now);
        if self.panes[i].view.is_animating() {
            ctx.request_repaint();
        }
        // Followers copy the leader after its update.
        if self.sync && i == self.leader {
            let (rz, rc) = self.panes[i].view.relative(image, viewport);
            let fit = self.panes[i].view.fit;
            for j in 0..self.panes.len() {
                if j == i {
                    continue;
                }
                let (Some(other), Some(vp)) = (Self::image_size(env, &self.panes[j].path), self.viewport_of(j)) else {
                    continue;
                };
                self.panes[j].view.set_relative(rz, rc, fit, other, vp);
            }
        }
        let painter = ui.painter_at(viewport);
        let view = self.panes[i].view;
        Self::draw_image(&painter, env, &path, &view, viewport, ppp, Color32::WHITE);
        if self.leader == i && self.panes.len() > 1 {
            painter.rect_stroke(
                viewport.shrink(1.0),
                0.0,
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(90, 150, 255, 120)),
                egui::StrokeKind::Inside,
            );
        }
        painter.text(
            viewport.left_top() + vec2(8.0, 6.0),
            Align2::LEFT_TOP,
            format!("{:.0}%", view.zoom * 100.0),
            FontId::proportional(12.0),
            Color32::from_white_alpha(160),
        );
    }

    /// Rectangle of pane `j` from the previous layout pass (used for syncing).
    fn viewport_of(&self, j: usize) -> Option<Rect> {
        self.viewports
            .get(j)
            .copied()
            .or_else(|| self.viewports.first().copied())
    }

    fn two_image_ui(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>, viewport: Rect) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|inp| inp.time);
        let ppp = ctx.pixels_per_point();
        let resp = ui.interact(viewport, ui.id().with("two"), Sense::click_and_drag());
        let (pa, pb) = (self.panes[0].path.clone(), self.panes[1].path.clone());
        let Some(ia) = Self::image_size(env, &pa) else { return };
        let wipe_x = viewport.left() + self.wipe * viewport.width();
        // Drag near the wipe line moves it; elsewhere it pans.
        let press = ctx.input(|inp| inp.pointer.press_origin());
        if resp.drag_started() && self.mode == CmpMode::Wipe && press.is_some_and(|p| (p.x - wipe_x).abs() < 12.0) {
            self.dragging_wipe = true;
        }
        if resp.drag_stopped() {
            self.dragging_wipe = false;
        }
        if resp.dragged_by(egui::PointerButton::Primary) {
            if self.dragging_wipe {
                if let Some(p) = resp.interact_pointer_pos() {
                    self.wipe = ((p.x - viewport.left()) / viewport.width()).clamp(0.0, 1.0);
                }
            } else {
                self.panes[0].view.pan(resp.drag_delta(), ia, viewport);
            }
        }
        if resp.hovered()
            && self.mode == CmpMode::Wipe
            && let Some(p) = resp.hover_pos()
            && (p.x - wipe_x).abs() < 12.0
        {
            ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if resp.double_clicked() {
            self.panes[0]
                .view
                .zoom_to_fit(ia, viewport, now, env.settings.general.animations);
        }
        if resp.hovered() {
            let triggers = input::collect(&ctx, &mut self.wheel, true);
            let anchor = resp.hover_pos().unwrap_or(viewport.center());
            for (action, t) in input::actions_for(&triggers.wheel, env.bindings) {
                if matches!(t.input, Input::WheelUp | Input::WheelDown) {
                    let step = env.settings.viewer.zoom_step;
                    let f = match action {
                        Action::ZoomIn => step,
                        Action::ZoomOut => 1.0 / step,
                        _ => continue,
                    };
                    self.panes[0]
                        .view
                        .zoom_by(f, anchor, viewport, now, env.settings.general.animations);
                }
            }
        }
        self.leader = 0;
        self.panes[0].view.update(ia, viewport, now);
        if self.panes[0].view.is_animating() {
            ctx.request_repaint();
        }
        // B follows A by relative coordinates, so different resolutions line up.
        let (rz, rc) = self.panes[0].view.relative(ia, viewport);
        let fit = self.panes[0].view.fit;
        if let Some(ib) = Self::image_size(env, &pb) {
            self.panes[1].view.set_relative(rz, rc, fit, ib, viewport);
        }
        let painter = ui.painter_at(viewport);
        let (va, vb) = (self.panes[0].view, self.panes[1].view);
        match self.mode {
            CmpMode::Wipe => {
                Self::draw_image(
                    &painter.with_clip_rect(Rect::from_min_max(viewport.min, pos2(wipe_x, viewport.max.y))),
                    env,
                    &pa,
                    &va,
                    viewport,
                    ppp,
                    Color32::WHITE,
                );
                Self::draw_image(
                    &painter.with_clip_rect(Rect::from_min_max(pos2(wipe_x, viewport.min.y), viewport.max)),
                    env,
                    &pb,
                    &vb,
                    viewport,
                    ppp,
                    Color32::WHITE,
                );
                painter.line_segment(
                    [pos2(wipe_x, viewport.top()), pos2(wipe_x, viewport.bottom())],
                    Stroke::new(2.0, Color32::WHITE),
                );
                painter.circle_filled(pos2(wipe_x, viewport.center().y), 9.0, Color32::WHITE);
                painter.text(
                    pos2(wipe_x, viewport.center().y),
                    Align2::CENTER_CENTER,
                    icons::SWAP,
                    FontId::proportional(12.0),
                    Color32::BLACK,
                );
            }
            CmpMode::Overlay => {
                Self::draw_image(&painter, env, &pa, &va, viewport, ppp, Color32::WHITE);
                let a = (self.alpha * 255.0) as u8;
                Self::draw_image(&painter, env, &pb, &vb, viewport, ppp, Color32::from_white_alpha(a));
            }
            CmpMode::Diff => self.draw_diff(&painter, env, &ctx, &va, ia, viewport),
            CmpMode::Side => {}
        }
    }

    fn draw_diff(
        &mut self,
        painter: &egui::Painter,
        env: &mut Env<'_>,
        ctx: &egui::Context,
        view: &ViewState,
        image: Vec2,
        viewport: Rect,
    ) {
        let (pa, pb) = (self.panes[0].path.clone(), self.panes[1].path.clone());
        let stale = self.diff.as_ref().is_none_or(|d| d.a != pa || d.b != pb);
        if stale {
            self.diff = Some(DiffState {
                a: pa.clone(),
                b: pb.clone(),
                raw: None,
                tex: None,
                gain: 0.0,
                error: None,
            });
        }
        let gain = self.gain;
        let Some(d) = &mut self.diff else { return };
        if let Some(err) = &d.error {
            painter.text(
                viewport.center(),
                Align2::CENTER_CENTER,
                err,
                FontId::proportional(15.0),
                Color32::LIGHT_RED,
            );
            return;
        }
        let Some(raw) = &d.raw else {
            env.loader.request(
                JobKey {
                    path: pa,
                    kind: JobKind::Diff {
                        other: pb,
                        max_side: env.display_side(ctx),
                    },
                },
                prio::CURRENT,
            );
            painter.text(
                viewport.center(),
                Align2::CENTER_CENTER,
                "Вычисляю разницу…",
                FontId::proportional(15.0),
                Color32::GRAY,
            );
            return;
        };
        if d.tex.is_none() || (d.gain - gain).abs() > f32::EPSILON {
            let mut img = raw.clone();
            for px in img.pixels.as_chunks_mut::<4>().0 {
                for c in &mut px[..3] {
                    *c = (*c as f32 * gain).min(255.0) as u8;
                }
            }
            let ci = to_color_image(&img);
            match &mut d.tex {
                Some(t) => t.set(ci, TextureOptions::LINEAR),
                None => d.tex = Some(ctx.load_texture("diff", ci, TextureOptions::LINEAR)),
            }
            d.gain = gain;
        }
        if let Some(t) = &d.tex {
            let to_screen = |p: Pos2| view.image_to_screen(p, image, viewport);
            let corners = [
                to_screen(pos2(0.0, 0.0)),
                to_screen(pos2(image.x, 0.0)),
                to_screen(image.to_pos2()),
                to_screen(pos2(0.0, image.y)),
            ];
            crate::textures::paint_quad(painter, t.id(), corners, Color32::WHITE);
        }
    }

    /// Receives a finished difference image.
    pub fn set_diff(&mut self, a: &Path, b: &Path, result: Result<Rgba, String>) {
        if let Some(d) = &mut self.diff
            && d.a == a
            && d.b == b
        {
            match result {
                Ok(raw) => {
                    d.raw = Some(raw);
                    d.tex = None;
                }
                Err(e) => d.error = Some(e),
            }
        }
    }

    fn info_bar(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>, i: usize, rect: Rect, events: &mut Vec<CompareEvent>) {
        let path = self.panes[i].path.clone();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(6.0, 3.0))));
        child.horizontal_centered(|ui| {
            ui.label(RichText::new(platform::display_name(&path)).strong());
            if let Some(c) = env.images.peek(&path) {
                ui.label(RichText::new(format!("{}×{}", c.full_width, c.full_height)).color(Color32::GRAY));
            }
            ui.label(RichText::new(human_size(self.panes[i].size_bytes)).color(Color32::GRAY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button(icons::CLOSE).on_hover_text("Убрать").clicked() {
                    self.remove(i);
                    return;
                }
                if ui.small_button(icons::SWAP).on_hover_text("Заменить").clicked() {
                    let mut list = path
                        .parent()
                        .and_then(|d| list_folder_images(d).ok())
                        .unwrap_or_default();
                    sort_entries(&mut list, SortKey::Name, false);
                    self.replace = Some((i, list.into_iter().map(|e| e.path).collect()));
                }
                if i + 1 < self.panes.len()
                    && ui
                        .small_button(icons::PLAY)
                        .on_hover_text("Поменять местами со следующим")
                        .clicked()
                {
                    self.panes.swap(i, i + 1);
                    self.diff = None;
                }
                if i > 0
                    && ui
                        .small_button(icons::LEFT)
                        .on_hover_text("Поменять местами с предыдущим")
                        .clicked()
                {
                    self.panes.swap(i, i - 1);
                    self.diff = None;
                }
                if let Some(f) = env.library.file_by_path(&path) {
                    let (rating, fav) = (f.rating, f.favorite);
                    let heart = RichText::new(icons::HEART).color(if fav {
                        Color32::from_rgb(240, 90, 110)
                    } else {
                        Color32::from_gray(90)
                    });
                    if ui
                        .add(egui::Button::new(heart).frame(false))
                        .on_hover_text("Избранное")
                        .clicked()
                    {
                        events.push(CompareEvent::ToggleFavorite(path.clone()));
                    }
                    for star in (1..=5u8).rev() {
                        let on = star <= rating;
                        let text = RichText::new(icons::STAR).color(if on {
                            Color32::from_rgb(250, 200, 60)
                        } else {
                            Color32::from_gray(80)
                        });
                        if ui.add(egui::Button::new(text).frame(false)).clicked() {
                            let r = if rating == star { 0 } else { star };
                            events.push(CompareEvent::Rate(path.clone(), r));
                        }
                    }
                }
            });
        });
    }

    fn remove(&mut self, i: usize) {
        if i < self.panes.len() {
            self.panes.remove(i);
            self.leader = 0;
            self.diff = None;
        }
    }

    fn replace_popup(&mut self, ctx: &egui::Context, env: &mut Env<'_>) {
        let Some((i, list)) = &self.replace else { return };
        let i = *i;
        let mut chosen: Option<PathBuf> = None;
        let mut close = false;
        egui::Modal::new(egui::Id::new("cmp_replace")).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.heading("Заменить изображение");
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for p in list {
                        let size = vec2(96.0, 72.0);
                        let resp = match env.thumbs.get(p) {
                            Some(t) => ui.add(egui::Image::new(&t.tex).fit_to_exact_size(size).sense(Sense::click())),
                            None => {
                                env.loader.request(
                                    JobKey {
                                        path: p.clone(),
                                        kind: JobKind::Thumb { size: 160 },
                                    },
                                    prio::THUMB_VISIBLE,
                                );
                                ui.add_sized(size, egui::Button::new("…"))
                            }
                        };
                        if resp.on_hover_text(platform::display_name(p)).clicked() {
                            chosen = Some(p.clone());
                        }
                    }
                });
            });
            if ui.button("Отмена").clicked() || ui.input(|inp| inp.key_pressed(egui::Key::Escape)) {
                close = true;
            }
        });
        if let Some(p) = chosen {
            if let Some(pane) = self.panes.get_mut(i) {
                pane.size_bytes = file_size(&p);
                pane.path = p;
                pane.view = ViewState::default();
            }
            self.diff = None;
            close = true;
        }
        if close {
            self.replace = None;
        }
    }

    fn keyboard(&mut self, ctx: &egui::Context, env: &mut Env<'_>, events: &mut Vec<CompareEvent>) {
        if self.replace.is_some() || env.modal {
            return;
        }
        let now = ctx.input(|i| i.time);
        let animate = env.settings.general.animations;
        for (action, _) in input::actions_for(&input::collect_keys(ctx), env.bindings) {
            let leader = self.leader.min(self.panes.len().saturating_sub(1));
            let Some(vp) = self.viewport_of(leader) else { continue };
            let step = env.settings.viewer.zoom_step;
            match action {
                Action::Close | Action::NavBack => events.push(CompareEvent::Close),
                Action::ToggleFullscreen => events.push(CompareEvent::ToggleFullscreen),
                Action::ZoomIn | Action::ZoomOut => {
                    let f = if action == Action::ZoomIn { step } else { 1.0 / step };
                    if let Some(p) = self.panes.get_mut(leader) {
                        p.view.zoom_by(f, vp.center(), vp, now, animate);
                    }
                }
                Action::FitToWindow => {
                    for p in &mut self.panes {
                        p.view.reset(p.view.quarters);
                    }
                }
                Action::ActualSize => {
                    let target = 1.0 / ctx.pixels_per_point();
                    if let Some(p) = self.panes.get_mut(leader) {
                        p.view.zoom_to(target, vp.center(), vp, now, animate, false);
                    }
                }
                Action::ToggleFavorite => {
                    if let Some(p) = self.panes.get(leader) {
                        events.push(CompareEvent::ToggleFavorite(p.path.clone()));
                    }
                }
                other => {
                    if let (Some(r), Some(p)) = (other.rating(), self.panes.get(leader)) {
                        events.push(CompareEvent::Rate(p.path.clone(), r));
                    }
                }
            }
        }
    }

    fn request_images(&self, env: &mut Env<'_>, ctx: &egui::Context) {
        let side = env.display_side(ctx);
        for p in &self.panes {
            if !env.images.contains(&p.path) {
                env.loader.request(
                    JobKey {
                        path: p.path.clone(),
                        kind: JobKind::Display { max_side: side },
                    },
                    prio::CURRENT,
                );
            }
        }
        let protect: Vec<PathBuf> = self.panes.iter().map(|p| p.path.clone()).collect();
        env.images.evict(&protect);
    }

    /// Paths whose decoding jobs must not be cancelled.
    pub fn wanted(&self, key: &JobKey) -> bool {
        match &key.kind {
            JobKind::Display { .. } | JobKind::Full => self.panes.iter().any(|p| p.path == key.path),
            JobKind::Diff { other, .. } => self.diff.as_ref().is_some_and(|d| d.a == key.path && d.b == *other),
            JobKind::Thumb { .. } => self.replace.is_some(),
        }
    }
}

fn layout_label(l: CompareLayout) -> &'static str {
    match l {
        CompareLayout::Auto => "Авто",
        CompareLayout::SideBySide => "Рядом",
        CompareLayout::Stacked => "Друг под другом",
        CompareLayout::Row => "В ряд",
        CompareLayout::Grid => "2 × 2",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmp(n: usize, layout: CompareLayout) -> Compare {
        let paths = (0..n).map(|i| PathBuf::from(format!("{i}.jpg"))).collect();
        Compare::new(paths, layout, true, 4.0)
    }

    #[test]
    fn layouts_split_the_area() {
        let area = Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0));
        let r = cmp(2, CompareLayout::Auto).layout_rects(area);
        assert_eq!(r.len(), 2);
        assert!(r[0].right() < r[1].left());
        let r = cmp(2, CompareLayout::Stacked).layout_rects(area);
        assert!(r[0].bottom() < r[1].top());
        let r = cmp(4, CompareLayout::Auto).layout_rects(area);
        assert_eq!(r.len(), 4);
        assert!((r[3].center().x - 750.0).abs() < 3.0 && (r[3].center().y - 450.0).abs() < 3.0);
        let r = cmp(3, CompareLayout::Auto).layout_rects(area);
        assert!(r.iter().all(|x| (x.height() - 600.0).abs() < 0.1));
        let mut c = cmp(2, CompareLayout::Auto);
        c.mode = CmpMode::Wipe;
        assert_eq!(c.layout_rects(area), vec![area]);
    }

    #[test]
    fn at_most_four_items() {
        assert_eq!(cmp(6, CompareLayout::Auto).len(), MAX_ITEMS);
    }
}
