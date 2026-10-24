//! The editor: geometry, annotations, area fill / pixelate / blur and colour corrections.
//!
//! The preview works on a reduced copy (rendered on a background thread); drawn objects stay
//! vectors painted by egui until saving, when everything is rendered at full resolution.

use crate::app::{AppMsg, Env};
use crate::icons;
use crate::input;
use crate::textures::to_color_image;
use crate::view::ViewState;
use crossbeam_channel::{Receiver, Sender};
use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, TextureHandle, TextureOptions, Vec2,
    pos2, vec2,
};
use glance_core::bindings::Action;
use glance_core::platform;
use glance_imaging::Rgba;
use glance_imaging::edit::adjust::{ColorAdjust, auto_levels};
use glance_imaging::edit::doc::{EditDoc, History, RasterOp};
use glance_imaging::edit::draw::{FontKind, Object, Pt, arrow_head, arrow_shaft, text_padding, text_size};
use glance_imaging::resize::{ResizeQuality, downscale_to_fit};
use std::path::PathBuf;
use std::sync::Arc;

mod canvas;
mod output;
mod panels;
mod worker;

use panels::*;
use worker::*;

/// Long side of the preview copy.
const PREVIEW_MAX: u32 = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Crop,
    Brush,
    Line,
    Arrow,
    Rect,
    Ellipse,
    Text,
    Fill,
    Pixelate,
    Blur,
    Eyedropper,
}

impl Tool {
    const ALL: [Tool; 12] = [
        Tool::Select,
        Tool::Crop,
        Tool::Brush,
        Tool::Line,
        Tool::Arrow,
        Tool::Rect,
        Tool::Ellipse,
        Tool::Text,
        Tool::Fill,
        Tool::Pixelate,
        Tool::Blur,
        Tool::Eyedropper,
    ];

    fn label(self) -> &'static str {
        match self {
            Tool::Select => "Выбор",
            Tool::Crop => "Обрезка",
            Tool::Brush => "Кисть",
            Tool::Line => "Линия",
            Tool::Arrow => "Стрелка",
            Tool::Rect => "Прямоугольник",
            Tool::Ellipse => "Эллипс",
            Tool::Text => "Текст",
            Tool::Fill => "Заливка",
            Tool::Pixelate => "Пикселизация",
            Tool::Blur => "Размытие",
            Tool::Eyedropper => "Пипетка",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Aspect {
    Free,
    Original,
    Ratio(f32, f32),
}

pub enum EditorEvent {
    Close,
    /// A file was written (new copy or overwritten original).
    Saved(PathBuf),
}

struct Loaded {
    preview: Arc<Rgba>,
    full_w: u32,
    full_h: u32,
}

/// An object being drawn or a rectangle being dragged.
enum Gesture {
    Stroke(Vec<Pt>),
    Shape(Pt, Pt),
    Area(Pt, Pt),
    Move { index: usize, last: Pt, before: EditDoc },
}

struct TextDialog {
    pos: Pt,
    text: String,
    /// Editing an existing object.
    index: Option<usize>,
}

pub struct Editor {
    pub path: PathBuf,
    load_rx: Receiver<Result<Loaded, String>>,
    loaded: Option<Loaded>,
    error: Option<String>,
    worker: Option<Worker>,
    doc: EditDoc,
    history: History,
    generation: u64,
    shown_gen: u64,
    /// Result of the last auto-levels run, shown under the button.
    levels_note: Option<String>,
    tex: Option<TextureHandle>,
    preview_img: Option<Arc<Rgba>>,
    view: ViewState,
    tool: Tool,
    color: Color32,
    width: f32,
    hardness: f32,
    fill: bool,
    arrow_both: bool,
    font: FontKind,
    text_size: f32,
    text_outline: bool,
    text_bg: bool,
    block: f32,
    radius: f32,
    aspect: Aspect,
    custom_aspect: (f32, f32),
    crop: Option<(Pt, Pt)>,
    gesture: Option<Gesture>,
    selected: Option<usize>,
    text_dialog: Option<TextDialog>,
    straighten: f32,
    resize: (u32, u32, bool),
    saving: Option<Receiver<Result<PathBuf, String>>>,
    confirm_overwrite: bool,
    confirm_close: bool,
    /// Changes since the last save.
    dirty: bool,
    viewport: Rect,
    save_result: Option<Result<PathBuf, String>>,
    /// Eyedropper: colour and image position under the cursor.
    hover_color: Option<([u8; 4], (u32, u32))>,
    close_after_save: bool,
    wheel: crate::input::WheelAccumulator,
}

impl Editor {
    pub fn open(
        path: PathBuf,
        undo_steps: usize,
        color: [u8; 4],
        width: f32,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let p = path.clone();
        let _ = std::thread::Builder::new().name("editor-load".into()).spawn(move || {
            let res = glance_imaging::decode::decode_still(&p, None)
                .map_err(|e| e.short_reason())
                .and_then(|s| {
                    let (w, h) = (s.image.width, s.image.height);
                    let preview =
                        downscale_to_fit(s.image, PREVIEW_MAX, ResizeQuality::Best).map_err(|e| e.short_reason())?;
                    Ok(Loaded {
                        preview: Arc::new(preview),
                        full_w: w,
                        full_h: h,
                    })
                });
            let _ = tx.send(res);
            wake();
        });
        Self {
            path,
            load_rx: rx,
            loaded: None,
            error: None,
            worker: None,
            doc: EditDoc::new(1, 1),
            history: History::new(undo_steps),
            generation: 0,
            shown_gen: 0,
            levels_note: None,
            tex: None,
            preview_img: None,
            view: ViewState::default(),
            tool: Tool::Brush,
            color: Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3]),
            width,
            hardness: 0.8,
            fill: false,
            arrow_both: false,
            font: FontKind::Sans,
            text_size: 48.0,
            text_outline: true,
            text_bg: false,
            block: 16.0,
            radius: 12.0,
            aspect: Aspect::Free,
            custom_aspect: (5.0, 4.0),
            crop: None,
            gesture: None,
            selected: None,
            text_dialog: None,
            straighten: 0.0,
            resize: (0, 0, true),
            saving: None,
            confirm_overwrite: false,
            confirm_close: false,
            dirty: false,
            viewport: Rect::NOTHING,
            save_result: None,
            hover_color: None,
            close_after_save: false,
            wheel: crate::input::WheelAccumulator::default(),
        }
    }

    fn rgba(&self) -> [u8; 4] {
        let [r, g, b, a] = self.color.to_srgba_unmultiplied();
        [r, g, b, a]
    }

    /// Records the current state for undo, then lets the caller change it.
    fn change(&mut self) {
        self.history.record(&self.doc);
        self.dirty = true;
    }

    fn request_render(&mut self) {
        if let Some(w) = &self.worker {
            self.generation += 1;
            let mut doc = self.doc.clone();
            if self.straighten.abs() > 0.01 {
                doc.push_op(RasterOp::Straighten(self.straighten));
            }
            let _ = w.tx.send(WorkerMsg::Render(self.generation, doc));
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if self.loaded.is_none() {
            match self.load_rx.try_recv() {
                Ok(Ok(l)) => {
                    self.doc = EditDoc::new(l.full_w, l.full_h);
                    self.resize = (l.full_w, l.full_h, true);
                    let ctx2 = ctx.clone();
                    self.worker = Some(Worker::start(Arc::clone(&l.preview), move || ctx2.request_repaint()));
                    self.loaded = Some(l);
                    self.request_render();
                }
                Ok(Err(e)) => self.error = Some(e),
                Err(_) => {}
            }
        }
        let outs: Vec<WorkerOut> = self
            .worker
            .as_ref()
            .map(|w| w.rx.try_iter().collect())
            .unwrap_or_default();
        for out in outs {
            match out {
                WorkerOut::Rendered(generation, img) => {
                    if generation >= self.shown_gen {
                        self.shown_gen = generation;
                        let ci = to_color_image(&img);
                        match &mut self.tex {
                            Some(t) if t.size() == ci.size => t.set(ci, TextureOptions::LINEAR),
                            _ => self.tex = Some(ctx.load_texture("editor-preview", ci, TextureOptions::LINEAR)),
                        }
                        self.preview_img = Some(img);
                    }
                }
                WorkerOut::Levels(b, w) => {
                    if (b, w) == ([0; 3], [255; 3]) {
                        self.levels_note = Some("Тона уже занимают весь диапазон — менять нечего".into());
                    } else {
                        self.levels_note =
                            Some(format!("R {}–{}, G {}–{}, B {}–{}", b[0], w[0], b[1], w[1], b[2], w[2]));
                    }
                    if (b, w) != (self.doc.adjust.black, self.doc.adjust.white) {
                        self.change();
                        self.doc.adjust.black = b;
                        self.doc.adjust.white = w;
                        self.request_render();
                    }
                }
            }
        }
        if let Some(rx) = &self.saving
            && let Ok(res) = rx.try_recv()
        {
            self.saving = None;
            self.save_result = Some(res);
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>) -> Vec<EditorEvent> {
        let ctx = ui.ctx().clone();
        let mut events = Vec::new();
        self.poll(&ctx);
        if let Some(res) = self.save_result.take() {
            match res {
                Ok(p) => {
                    env.toast(format!("Сохранено: {}", platform::display_name(&p)));
                    self.dirty = false;
                    events.push(EditorEvent::Saved(p));
                }
                Err(e) => env.toast(format!("Не удалось сохранить: {e}")),
            }
        }

        egui::Panel::top("editor_bar")
            .frame(egui::Frame::new().fill(Color32::from_rgb(20, 20, 22)).inner_margin(6.0))
            .show(ui, |ui| self.toolbar(ui, env, &mut events));
        egui::Panel::right("editor_side")
            .default_size(290.0)
            .resizable(true)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.side_panel(ui, env));
            });
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let rect = ui.max_rect();
            ui.painter().rect_filled(rect, 0.0, Color32::from_rgb(16, 16, 18));
            self.canvas(ui, env, rect);
        });
        self.keyboard(&ctx, env, &mut events);
        self.dialogs(&ctx, env, &mut events);
        events
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>, events: &mut Vec<EditorEvent>) {
        ui.horizontal(|ui| {
            if ui
                .button(format!("{} Назад", icons::BACK))
                .on_hover_text("Esc")
                .clicked()
            {
                self.try_close(events);
            }
            ui.separator();
            ui.label(RichText::new(platform::display_name(&self.path)).strong());
            if self.dirty {
                ui.label(RichText::new("•").color(Color32::from_rgb(240, 180, 80)));
            }
            ui.separator();
            if ui
                .add_enabled(
                    self.history.can_undo(),
                    egui::Button::new(format!("{} Отменить", icons::UNDO)),
                )
                .on_hover_text("Ctrl+Z")
                .clicked()
            {
                self.undo();
            }
            if ui
                .add_enabled(
                    self.history.can_redo(),
                    egui::Button::new(format!("{} Повторить", icons::REDO)),
                )
                .on_hover_text("Ctrl+Y")
                .clicked()
            {
                self.redo();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let busy = self.saving.is_some() || self.loaded.is_none();
                if ui
                    .add_enabled(!busy, egui::Button::new("Перезаписать оригинал…"))
                    .clicked()
                {
                    self.confirm_overwrite = true;
                }
                if ui
                    .add_enabled(!busy, egui::Button::new(format!("{} Сохранить копию", icons::SAVE)))
                    .on_hover_text("Ctrl+S")
                    .clicked()
                {
                    self.save(env, false);
                }
                if ui
                    .add_enabled(!busy, egui::Button::new(format!("{} В буфер", icons::COPY)))
                    .on_hover_text("Ctrl+C: копировать результат без сохранения")
                    .clicked()
                {
                    self.copy_result(env);
                }
                if busy && self.saving.is_some() {
                    ui.spinner();
                } else if self.generation > self.shown_gen {
                    ui.spinner();
                    ui.label(RichText::new("обработка…").color(Color32::GRAY));
                }
                let (w, h) = self.doc.size();
                ui.label(
                    RichText::new(format!("{:.0} × {:.0} px · {:.0}%", w, h, self.view.zoom * 100.0))
                        .color(Color32::GRAY),
                );
            });
        });
    }

    fn undo(&mut self) {
        if self.history.undo(&mut self.doc) {
            self.after_history();
        }
    }

    fn redo(&mut self) {
        if self.history.redo(&mut self.doc) {
            self.after_history();
        }
    }

    fn after_history(&mut self) {
        self.selected = None;
        self.crop = None;
        self.dirty = true;
        self.request_render();
    }

    fn try_close(&mut self, events: &mut Vec<EditorEvent>) {
        if self.dirty && !self.doc.is_unchanged() {
            self.confirm_close = true;
        } else {
            events.push(EditorEvent::Close);
        }
    }

    fn push_op(&mut self, op: RasterOp) {
        // Resizing keeps the zoom so the new size is visible; other operations refit.
        let keep_zoom = matches!(op, RasterOp::Resize { .. }).then_some(self.view.zoom);
        self.change();
        self.doc.push_op(op);
        self.crop = None;
        let (w, h) = self.doc.size();
        self.resize = (w as u32, h as u32, self.resize.2);
        self.view.reset(0);
        if let Some(zoom) = keep_zoom {
            self.view.fit = false;
            self.view.zoom = zoom;
            self.view.center = pos2(w / 2.0, h / 2.0);
        }
        self.request_render();
    }

    fn aspect_ratio(&self) -> Option<f32> {
        match self.aspect {
            Aspect::Free => None,
            Aspect::Original => {
                let (w, h) = self.doc.size();
                Some(w / h.max(1.0))
            }
            Aspect::Ratio(a, b) => Some(a / b.max(0.01)),
        }
    }

    /// Adjusts the crop rectangle's height to the chosen aspect, keeping it inside the image.
    fn constrain_crop(&mut self) {
        let (Some((a, b)), Some(r)) = (self.crop, self.aspect_ratio()) else {
            return;
        };
        let (w, h) = self.doc.size();
        let (x0, y0) = (a.0.min(b.0), a.1.min(b.1));
        let mut cw = (b.0 - a.0).abs();
        let mut ch = cw / r;
        if y0 + ch > h {
            ch = h - y0;
            cw = ch * r;
        }
        cw = cw.min(w - x0);
        ch = cw / r;
        self.crop = Some(((x0, y0), (x0 + cw, y0 + ch)));
    }

    fn apply_crop(&mut self) {
        let Some((a, b)) = self.crop.take() else { return };
        let (w, h) = self.doc.size();
        let x0 = a.0.min(b.0).clamp(0.0, w);
        let y0 = a.1.min(b.1).clamp(0.0, h);
        let x1 = a.0.max(b.0).clamp(0.0, w);
        let y1 = a.1.max(b.1).clamp(0.0, h);
        if x1 - x0 >= 2.0 && y1 - y0 >= 2.0 {
            self.push_op(RasterOp::Crop {
                x: x0.round(),
                y: y0.round(),
                w: (x1 - x0).round(),
                h: (y1 - y0).round(),
            });
        }
    }

    fn remember_color(&self, env: &mut Env<'_>) {
        let c = self.rgba();
        let list = &mut env.settings.editor.recent_colors;
        list.retain(|x| *x != c);
        list.insert(0, c);
        list.truncate(10);
    }

    fn keyboard(&mut self, ctx: &egui::Context, env: &mut Env<'_>, events: &mut Vec<EditorEvent>) {
        if self.text_dialog.is_some() || self.confirm_close || self.confirm_overwrite || env.modal {
            return;
        }
        if self.tool == Tool::Crop && self.crop.is_some() && ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
            self.apply_crop();
        }
        for (action, _) in input::actions_for(&input::collect_keys(ctx), env.bindings) {
            let now = ctx.input(|i| i.time);
            let vp = self.viewport;
            let step = env.settings.viewer.zoom_step;
            match action {
                Action::Undo => self.undo(),
                Action::Redo => self.redo(),
                Action::Save => self.save(env, false),
                Action::CopyResult => self.copy_result(env),
                Action::NavBack => self.try_close(events),
                Action::Close => {
                    // The same Escape press must not also cancel the dialog this may open.
                    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                    if self.crop.is_some() || self.gesture.is_some() {
                        self.crop = None;
                        self.gesture = None;
                    } else {
                        self.try_close(events);
                    }
                }
                Action::DeleteObject => {
                    if let Some(i) = self.selected.take()
                        && i < self.doc.objects.len()
                    {
                        self.change();
                        self.doc.objects.remove(i);
                    }
                }
                Action::ZoomIn => self.view.zoom_by(step, vp.center(), vp, now, false),
                Action::ZoomOut => self.view.zoom_by(1.0 / step, vp.center(), vp, now, false),
                Action::FitToWindow => self.view.reset(0),
                Action::ActualSize => {
                    let t = 1.0 / ctx.pixels_per_point();
                    self.view.zoom_to(t, vp.center(), vp, now, false, false);
                }
                _ => {}
            }
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context, env: &mut Env<'_>, events: &mut Vec<EditorEvent>) {
        if let Some(d) = &mut self.text_dialog {
            let mut done: Option<bool> = None;
            egui::Modal::new(egui::Id::new("editor_text")).show(ctx, |ui| {
                ui.heading("Текст");
                let r = ui.add(
                    egui::TextEdit::multiline(&mut d.text)
                        .desired_rows(3)
                        .desired_width(420.0),
                );
                r.request_focus();
                ui.label(RichText::new("Ctrl+Enter — готово").small().color(Color32::GRAY));
                let ctrl_enter = ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    if ui.button("Готово").clicked() || ctrl_enter {
                        done = Some(true);
                    }
                    if ui.button("Отмена").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        done = Some(false);
                    }
                });
            });
            match done {
                Some(true) => {
                    let text = d.text.trim_end().to_string();
                    let (pos, index) = (d.pos, d.index);
                    self.text_dialog = None;
                    self.change();
                    match index {
                        Some(i) => {
                            if let Some(Object::Text { text: t, .. }) = self.doc.objects.get_mut(i) {
                                *t = text;
                            }
                        }
                        None if !text.is_empty() => {
                            let color = self.rgba();
                            let outline = self.text_outline.then(|| contrast_color(color));
                            let background = self.text_bg.then(|| {
                                let mut c = contrast_color(color);
                                c[3] = 190;
                                c
                            });
                            self.doc.objects.push(Object::Text {
                                pos,
                                text,
                                size: self.text_size,
                                color,
                                font: self.font,
                                outline,
                                background,
                            });
                            self.remember_color(env);
                        }
                        None => {}
                    }
                }
                Some(false) => self.text_dialog = None,
                None => {}
            }
        }
        if self.confirm_overwrite {
            egui::Modal::new(egui::Id::new("editor_overwrite")).show(ctx, |ui| {
                ui.heading("Перезаписать оригинал?");
                ui.label(format!(
                    "Файл {} будет заменён. Оригинал сохранится в резервной папке приложения на {} дн.",
                    platform::display_name(&self.path),
                    env.settings.editor.backup_days
                ));
                ui.horizontal(|ui| {
                    if ui.button("Перезаписать").clicked() {
                        self.confirm_overwrite = false;
                        self.save(env, true);
                    }
                    if ui.button("Отмена").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        self.confirm_overwrite = false;
                    }
                });
            });
        }
        if self.confirm_close {
            egui::Modal::new(egui::Id::new("editor_close")).show(ctx, |ui| {
                ui.heading("Изменения не сохранены");
                ui.horizontal(|ui| {
                    if ui.button("Сохранить копию и выйти").clicked() {
                        self.confirm_close = false;
                        self.save(env, false);
                        self.close_after_save = true;
                    }
                    if ui.button("Выйти без сохранения").clicked() {
                        self.confirm_close = false;
                        events.push(EditorEvent::Close);
                    }
                    if ui.button("Отмена").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        self.confirm_close = false;
                    }
                });
            });
        }
        if self.close_after_save && self.saving.is_none() && !self.dirty {
            self.close_after_save = false;
            events.push(EditorEvent::Close);
        }
    }
}

/// Black or white, whichever reads better against `c`.
fn contrast_color(c: [u8; 4]) -> [u8; 4] {
    let lum = 0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32;
    if lum > 140.0 {
        [0, 0, 0, 255]
    } else {
        [255, 255, 255, 255]
    }
}

fn c32(c: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(ed: &mut Editor, ctx: &egui::Context, until: impl Fn(&Editor) -> bool) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            let mut out = ctx.run_ui(Default::default(), |ui| ed.poll(ui.ctx()));
            out.textures_delta.clear();
            if until(ed) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn preview_follows_edits() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.png");
        let mut img = Rgba::new(200, 100);
        for x in 0..200 {
            for y in 0..100 {
                img.put(x, y, [x as u8, 60, 60, 255]);
            }
        }
        std::fs::write(&p, glance_imaging::thumb::encode_png(&img).unwrap()).unwrap();
        let mut ed = Editor::open(p, 10, [255, 0, 0, 255], 4.0, || {});
        let ctx = egui::Context::default();
        assert!(frames(&mut ed, &ctx, |e| e.preview_img.is_some()));
        assert_eq!(ed.preview_img.as_ref().map(|i| (i.width, i.height)), Some((200, 100)));

        ed.push_op(RasterOp::RotateCw);
        assert!(frames(&mut ed, &ctx, |e| e
            .preview_img
            .as_ref()
            .is_some_and(|i| i.width == 100)));
        // Rotated content: the first column of the original is now the first row.
        let p0 = ed.preview_img.as_ref().unwrap().get(99, 0);
        assert!(p0[0] < 5, "{p0:?}");

        let before = ed.preview_img.as_ref().unwrap().get(50, 50)[1];
        ed.change();
        ed.doc.adjust.brightness = 0.8;
        ed.request_render();
        assert!(frames(&mut ed, &ctx, |e| e
            .preview_img
            .as_ref()
            .is_some_and(|i| i.get(50, 50)[1] > before + 50)));

        assert_eq!(rgb_to_hsv([255, 0, 0, 255]), (0.0, 1.0, 1.0));
        assert_eq!(rgb_to_hsv([0, 0, 255, 255]).0, 240.0);
        ed.straighten = 10.0;
        ed.request_render();
        assert!(frames(&mut ed, &ctx, |e| e
            .preview_img
            .as_ref()
            .is_some_and(|i| i.width < 100)));
    }
}
