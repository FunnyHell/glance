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

enum WorkerMsg {
    Render(u64, EditDoc),
    AutoLevels(EditDoc),
}

enum WorkerOut {
    Rendered(u64, Arc<Rgba>),
    Levels([u8; 3], [u8; 3]),
}

/// Renders previews on a background thread, always the latest request only.
struct Worker {
    tx: Sender<WorkerMsg>,
    rx: Receiver<WorkerOut>,
}

impl Worker {
    fn start(src: Arc<Rgba>, wake: impl Fn() + Send + 'static) -> Self {
        let (tx, in_rx) = crossbeam_channel::unbounded::<WorkerMsg>();
        let (out_tx, rx) = crossbeam_channel::unbounded();
        let _ = std::thread::Builder::new()
            .name("editor-preview".into())
            .spawn(move || {
                let mut base_cache: Option<(Vec<RasterOp>, Arc<Rgba>)> = None;
                while let Ok(first) = in_rx.recv() {
                    // Skip to the newest render request; keep other messages in order.
                    let mut msgs = vec![first];
                    msgs.extend(in_rx.try_iter());
                    let last_render = msgs.iter().rposition(|m| matches!(m, WorkerMsg::Render(..)));
                    for (i, m) in msgs.into_iter().enumerate() {
                        let doc = match &m {
                            WorkerMsg::Render(_, d) | WorkerMsg::AutoLevels(d) => d,
                        };
                        let base = match &base_cache {
                            Some((ops, img)) if *ops == doc.ops => Arc::clone(img),
                            _ => {
                                let img = Arc::new(doc.render_base(&src));
                                base_cache = Some((doc.ops.clone(), Arc::clone(&img)));
                                img
                            }
                        };
                        match m {
                            WorkerMsg::Render(generation, doc) if Some(i) == last_render => {
                                let out = Arc::new(doc.render_adjusted(&base));
                                let _ = out_tx.send(WorkerOut::Rendered(generation, out));
                            }
                            WorkerMsg::Render(..) => {}
                            WorkerMsg::AutoLevels(_) => {
                                let (b, w) = auto_levels(&base, 0.005);
                                let _ = out_tx.send(WorkerOut::Levels(b, w));
                            }
                        }
                        wake();
                    }
                }
            });
        Self { tx, rx }
    }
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

    fn side_panel(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>) {
        ui.add_space(4.0);
        ui.label(RichText::new("Инструмент").strong());
        egui::Grid::new("tools")
            .num_columns(3)
            .spacing([4.0, 4.0])
            .show(ui, |ui| {
                for (i, t) in Tool::ALL.iter().enumerate() {
                    if ui.selectable_label(self.tool == *t, t.label()).clicked() {
                        self.tool = *t;
                        self.gesture = None;
                        if *t != Tool::Crop {
                            self.crop = None;
                        }
                    }
                    if i % 3 == 2 {
                        ui.end_row();
                    }
                }
            });
        ui.separator();
        self.tool_options(ui, env);
        ui.separator();
        egui::CollapsingHeader::new(RichText::new("Геометрия").strong())
            .default_open(true)
            .show(ui, |ui| self.geometry_ui(ui));
        egui::CollapsingHeader::new(RichText::new("Цвет").strong())
            .default_open(true)
            .show(ui, |ui| self.color_ui(ui));
    }

    fn color_row(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>) {
        ui.horizontal(|ui| {
            ui.label("Цвет");
            let before = self.color;
            egui::color_picker::color_edit_button_srgba(ui, &mut self.color, egui::color_picker::Alpha::OnlyBlend);
            if self.color != before {
                self.apply_to_selected(set_color, self.rgba());
            }
        });
        let recent = env.settings.editor.recent_colors.clone();
        if !recent.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for c in recent {
                    let col = Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]);
                    let (r, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
                    ui.painter().rect_filled(r, 3.0, col);
                    if resp.clicked() {
                        self.color = col;
                        self.apply_to_selected(set_color, c);
                    }
                }
            });
        }
    }

    /// Changes the selected object (recording undo).
    fn apply_to_selected<T: Copy>(&mut self, f: impl Fn(&mut Object, T), v: T) {
        if let Some(i) = self.selected
            && i < self.doc.objects.len()
        {
            self.change();
            f(&mut self.doc.objects[i], v);
        }
    }

    fn tool_options(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>) {
        match self.tool {
            Tool::Brush | Tool::Line | Tool::Arrow | Tool::Rect | Tool::Ellipse | Tool::Select => {
                self.color_row(ui, env);
                let r = ui.add(egui::Slider::new(&mut self.width, 1.0..=80.0).text("Толщина"));
                if r.changed() {
                    let w = self.width;
                    self.apply_to_selected(set_width, w);
                }
                if self.tool == Tool::Brush {
                    ui.add(egui::Slider::new(&mut self.hardness, 0.0..=1.0).text("Жёсткость"));
                }
                if matches!(self.tool, Tool::Rect | Tool::Ellipse) {
                    ui.checkbox(&mut self.fill, "С заливкой");
                }
                if self.tool == Tool::Arrow {
                    ui.checkbox(&mut self.arrow_both, "В обе стороны");
                }
                if self.tool == Tool::Select {
                    ui.label(RichText::new("Щелчок — выбрать, перетаскивание — переместить, Del — удалить, двойной щелчок по тексту — изменить.").small().color(Color32::GRAY));
                }
            }
            Tool::Text => {
                self.color_row(ui, env);
                egui::ComboBox::from_label("Шрифт")
                    .selected_text(match self.font {
                        FontKind::Sans => "Без засечек",
                        FontKind::Mono => "Моноширинный",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.font, FontKind::Sans, "Без засечек");
                        ui.selectable_value(&mut self.font, FontKind::Mono, "Моноширинный");
                    });
                ui.add(
                    egui::Slider::new(&mut self.text_size, 8.0..=400.0)
                        .logarithmic(true)
                        .text("Размер"),
                );
                ui.checkbox(&mut self.text_outline, "Обводка");
                ui.checkbox(&mut self.text_bg, "Подложка");
                ui.label(
                    RichText::new("Щёлкните по изображению, чтобы добавить текст.")
                        .small()
                        .color(Color32::GRAY),
                );
            }
            Tool::Fill => {
                self.color_row(ui, env);
                ui.label(RichText::new("Выделите область мышью.").small().color(Color32::GRAY));
            }
            Tool::Pixelate => {
                ui.add(egui::Slider::new(&mut self.block, 4.0..=128.0).text("Размер блока"));
                ui.label(RichText::new("Выделите область мышью.").small().color(Color32::GRAY));
            }
            Tool::Blur => {
                ui.add(egui::Slider::new(&mut self.radius, 2.0..=100.0).text("Радиус"));
                ui.label(RichText::new("Выделите область мышью.").small().color(Color32::GRAY));
            }
            Tool::Eyedropper => {
                self.color_row(ui, env);
                ui.label(
                    RichText::new("Наведите — увидите цвет, щелчок — взять его.")
                        .small()
                        .color(Color32::GRAY),
                );
                let picked = self.rgba();
                ui.label(RichText::new("Выбранный цвет").strong());
                color_info_ui(ui, picked, None);
                if let Some((c, pos)) = self.hover_color {
                    ui.label(RichText::new("Под курсором").strong());
                    color_info_ui(ui, c, Some(pos));
                }
            }
            Tool::Crop => {
                ui.horizontal_wrapped(|ui| {
                    for (a, label) in [
                        (Aspect::Free, "Свободно"),
                        (Aspect::Ratio(1.0, 1.0), "1:1"),
                        (Aspect::Ratio(4.0, 3.0), "4:3"),
                        (Aspect::Ratio(3.0, 2.0), "3:2"),
                        (Aspect::Ratio(16.0, 9.0), "16:9"),
                        (Aspect::Original, "Исходные"),
                    ] {
                        if ui.selectable_label(self.aspect == a, label).clicked() {
                            self.aspect = a;
                            self.constrain_crop();
                        }
                    }
                });
                ui.horizontal(|ui| {
                    let custom = Aspect::Ratio(self.custom_aspect.0, self.custom_aspect.1);
                    if ui.selectable_label(self.aspect == custom, "Своя").clicked() {
                        self.aspect = custom;
                        self.constrain_crop();
                    }
                    let a = ui.add(
                        egui::DragValue::new(&mut self.custom_aspect.0)
                            .range(0.1..=100.0)
                            .speed(0.1),
                    );
                    ui.label(":");
                    let b = ui.add(
                        egui::DragValue::new(&mut self.custom_aspect.1)
                            .range(0.1..=100.0)
                            .speed(0.1),
                    );
                    if a.changed() || b.changed() {
                        self.aspect = Aspect::Ratio(self.custom_aspect.0, self.custom_aspect.1);
                        self.constrain_crop();
                    }
                });
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(self.crop.is_some(), egui::Button::new("Применить (Enter)"))
                        .clicked()
                    {
                        self.apply_crop();
                    }
                    if ui
                        .add_enabled(self.crop.is_some(), egui::Button::new("Сбросить"))
                        .clicked()
                    {
                        self.crop = None;
                    }
                });
                if let Some((a, b)) = self.crop {
                    ui.label(
                        RichText::new(format!("{:.0} × {:.0}", (b.0 - a.0).abs(), (b.1 - a.1).abs()))
                            .color(Color32::GRAY),
                    );
                }
            }
        }
    }

    fn geometry_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for (label, op) in [
                (icons::ROTATE_CCW, RasterOp::RotateCcw),
                (icons::ROTATE_CW, RasterOp::RotateCw),
                (icons::FLIP_H, RasterOp::FlipH),
                (icons::FLIP_V, RasterOp::FlipV),
            ] {
                let tip = match op {
                    RasterOp::RotateCcw => "Повернуть против часовой",
                    RasterOp::RotateCw => "Повернуть по часовой",
                    RasterOp::FlipH => "Отразить по горизонтали",
                    _ => "Отразить по вертикали",
                };
                if ui.button(label).on_hover_text(tip).clicked() {
                    self.push_op(op);
                }
            }
        });
        ui.label("Выравнивание горизонта");
        let r = ui.add(
            egui::Slider::new(&mut self.straighten, -45.0..=45.0)
                .suffix("°")
                .step_by(0.1),
        );
        if r.double_clicked() {
            self.straighten = 0.0;
        }
        if r.changed() || r.double_clicked() {
            self.request_render();
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.straighten.abs() > 0.01, egui::Button::new("Применить"))
                .clicked()
            {
                let a = self.straighten;
                self.straighten = 0.0;
                self.push_op(RasterOp::Straighten(a));
            }
        });
        ui.separator();
        ui.label("Размер");
        let (w, h) = self.doc.size();
        if self.resize.0 == 0 {
            self.resize = (w as u32, h as u32, true);
        }
        ui.horizontal(|ui| {
            let (mut rw, mut rh, keep) = self.resize;
            let cw = ui.add(egui::DragValue::new(&mut rw).range(1..=65_535).suffix(" px"));
            ui.label("×");
            let ch = ui.add(egui::DragValue::new(&mut rh).range(1..=65_535).suffix(" px"));
            if keep && cw.changed() {
                rh = ((rw as f32 * h / w.max(1.0)).round() as u32).max(1);
            }
            if keep && ch.changed() {
                rw = ((rh as f32 * w / h.max(1.0)).round() as u32).max(1);
            }
            self.resize = (rw, rh, keep);
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.resize.2, "Пропорционально");
            for pct in [25u32, 50, 75] {
                if ui.small_button(format!("{pct}%")).clicked() {
                    self.resize.0 = ((w * pct as f32 / 100.0).round() as u32).max(1);
                    self.resize.1 = ((h * pct as f32 / 100.0).round() as u32).max(1);
                }
            }
        });
        let changed = (self.resize.0, self.resize.1) != (w as u32, h as u32);
        if ui.add_enabled(changed, egui::Button::new("Изменить размер")).clicked() {
            let (rw, rh, _) = self.resize;
            self.push_op(RasterOp::Resize { w: rw, h: rh });
        }
    }

    fn color_ui(&mut self, ui: &mut egui::Ui) {
        let mut a = self.doc.adjust;
        let mut touched = false;
        let mut start = false;
        let mut slider =
            |ui: &mut egui::Ui, v: &mut f32, range: std::ops::RangeInclusive<f32>, label: &str, neutral: f32| {
                let r = ui.add(egui::Slider::new(v, range).text(label));
                if r.double_clicked() {
                    *v = neutral;
                    start = true;
                    touched = true;
                }
                if r.drag_started() || (r.changed() && !r.dragged()) {
                    start = true;
                }
                touched |= r.changed();
            };
        slider(ui, &mut a.brightness, -1.0..=1.0, "Яркость", 0.0);
        slider(ui, &mut a.contrast, -1.0..=1.0, "Контраст", 0.0);
        slider(ui, &mut a.saturation, -1.0..=1.0, "Насыщенность", 0.0);
        slider(ui, &mut a.exposure, -3.0..=3.0, "Экспозиция", 0.0);
        slider(ui, &mut a.gamma, 0.2..=5.0, "Гамма", 1.0);
        slider(ui, &mut a.temperature, -1.0..=1.0, "Температура", 0.0);
        slider(ui, &mut a.tint, -1.0..=1.0, "Оттенок", 0.0);
        slider(ui, &mut a.shadows, -1.0..=1.0, "Тени", 0.0);
        slider(ui, &mut a.highlights, -1.0..=1.0, "Света", 0.0);
        slider(ui, &mut a.sharpen, 0.0..=1.0, "Резкость", 0.0);
        slider(ui, &mut a.vignette, -1.0..=1.0, "Виньетка", 0.0);
        // Levels: one slider moves all channels; auto-levels may set them per channel.
        let avg = |v: [u8; 3]| (v.iter().map(|&x| x as f32).sum::<f32>() / 3.0).round();
        let mut black = avg(a.black);
        let mut white = avg(a.white);
        let (b0, w0) = (black, white);
        slider(ui, &mut black, 0.0..=250.0, "Чёрная точка", 0.0);
        slider(ui, &mut white, 5.0..=255.0, "Белая точка", 255.0);
        if black != b0 {
            a.black = [black.min(white - 1.0) as u8; 3];
        }
        if white != w0 {
            a.white = [white.max(black + 1.0) as u8; 3];
        }
        ui.label(
            RichText::new("Двойной щелчок по ползунку — сброс")
                .small()
                .color(Color32::GRAY),
        );
        if start {
            self.history.record(&self.doc);
            self.dirty = true;
        }
        if touched {
            self.doc.adjust = a;
            self.request_render();
        }
        ui.horizontal(|ui| {
            if ui.button("Авто-уровни").clicked()
                && let Some(w) = &self.worker
            {
                let _ = w.tx.send(WorkerMsg::AutoLevels(self.doc.clone()));
                self.levels_note = Some("подбираю уровни…".into());
            }
            if ui
                .add_enabled(!self.doc.adjust.is_neutral(), egui::Button::new("Сбросить цвет"))
                .clicked()
            {
                self.change();
                self.doc.adjust = ColorAdjust::default();
                self.levels_note = None;
                self.request_render();
            }
        });
        if let Some(note) = &self.levels_note {
            ui.label(
                RichText::new(format!("Авто-уровни: {note}"))
                    .small()
                    .color(Color32::GRAY),
            );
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

    fn canvas(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>, viewport: Rect) {
        let ctx = ui.ctx().clone();
        self.viewport = viewport;
        if let Some(e) = &self.error {
            ui.painter().text(
                viewport.center(),
                Align2::CENTER_CENTER,
                format!("Не удалось открыть: {e}"),
                FontId::proportional(16.0),
                Color32::LIGHT_RED,
            );
            return;
        }
        let Some(tex) = self.tex.clone() else {
            ui.painter().text(
                viewport.center(),
                Align2::CENTER_CENTER,
                "Загрузка…",
                FontId::proportional(16.0),
                Color32::GRAY,
            );
            return;
        };
        let now = ctx.input(|i| i.time);
        let (dw, dh) = {
            let mut d = self.doc.clone();
            if self.straighten.abs() > 0.01 {
                d.push_op(RasterOp::Straighten(self.straighten));
            }
            d.size()
        };
        let image = vec2(dw, dh);
        let resp = ui.interact(viewport, ui.id().with("editor_canvas"), Sense::click_and_drag());
        // Zoom (Ctrl + wheel by default) and pan with the right or middle button.
        if resp.hovered() {
            let trig = input::collect(&ctx, &mut self.wheel, true);
            let anchor = resp.hover_pos().unwrap_or(viewport.center());
            for (a, _) in input::actions_for(&trig.wheel, env.bindings) {
                let step = env.settings.viewer.zoom_step;
                match a {
                    Action::ZoomIn => self.view.zoom_by(step, anchor, viewport, now, false),
                    Action::ZoomOut => self.view.zoom_by(1.0 / step, anchor, viewport, now, false),
                    _ => {}
                }
            }
        }
        if resp.dragged_by(egui::PointerButton::Secondary) || resp.dragged_by(egui::PointerButton::Middle) {
            self.view.pan(resp.drag_delta(), image, viewport);
        }
        self.view.update(image, viewport, now);
        let view = self.view;
        let to_screen = |p: Pt| view.rot_to_screen(pos2(p.0, p.1), viewport);
        let to_doc = |p: Pos2| {
            let q = view.screen_to_rot(p, viewport);
            (q.x, q.y)
        };
        let painter = ui.painter_at(viewport);
        let img_rect = Rect::from_min_max(to_screen((0.0, 0.0)), to_screen((dw, dh)));
        crate::textures::paint_checker(&painter, env.checker, img_rect.intersect(viewport));
        painter.image(
            tex.id(),
            img_rect,
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        // Objects outside the picture are cut off when saving: show them that way.
        let obj_painter = painter.with_clip_rect(img_rect.intersect(viewport));
        for (i, o) in self.doc.objects.iter().enumerate() {
            paint_object(&obj_painter, o, &to_screen, view.zoom);
            if self.selected == Some(i) {
                let (lo, hi) = o.bounds();
                painter.rect_stroke(
                    Rect::from_two_pos(to_screen(lo), to_screen(hi)),
                    0.0,
                    Stroke::new(1.0, Color32::from_rgb(90, 160, 255)),
                    egui::StrokeKind::Outside,
                );
            }
        }
        self.handle_tool(&resp, env, &to_doc, &ctx);
        // Gesture previews.
        match &self.gesture {
            Some(Gesture::Stroke(pts)) => {
                let o = Object::Stroke {
                    points: pts.clone(),
                    color: self.rgba(),
                    width: self.width,
                    hardness: self.hardness,
                };
                paint_object(&painter, &o, &to_screen, view.zoom);
            }
            Some(Gesture::Shape(a, b)) => {
                if let Some(o) = self.shape_object(*a, *b) {
                    paint_object(&painter, &o, &to_screen, view.zoom);
                }
            }
            Some(Gesture::Area(a, b)) => {
                let r = Rect::from_two_pos(to_screen(*a), to_screen(*b));
                painter.rect(
                    r,
                    0.0,
                    Color32::from_rgba_unmultiplied(80, 140, 255, 40),
                    Stroke::new(1.0, Color32::from_rgb(90, 150, 255)),
                    egui::StrokeKind::Inside,
                );
            }
            _ => {}
        }
        if let Some((a, b)) = self.crop {
            let r = Rect::from_two_pos(to_screen(a), to_screen(b));
            let shade = Color32::from_black_alpha(140);
            for s in [
                Rect::from_min_max(img_rect.min, pos2(img_rect.max.x, r.min.y)),
                Rect::from_min_max(pos2(img_rect.min.x, r.max.y), img_rect.max),
                Rect::from_min_max(pos2(img_rect.min.x, r.min.y), pos2(r.min.x, r.max.y)),
                Rect::from_min_max(pos2(r.max.x, r.min.y), pos2(img_rect.max.x, r.max.y)),
            ] {
                painter.rect_filled(s, 0.0, shade);
            }
            let st = Stroke::new(1.0, Color32::from_white_alpha(200));
            painter.rect_stroke(r, 0.0, Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Inside);
            for k in 1..3 {
                let x = r.left() + r.width() * k as f32 / 3.0;
                let y = r.top() + r.height() * k as f32 / 3.0;
                painter.line_segment([pos2(x, r.top()), pos2(x, r.bottom())], st);
                painter.line_segment([pos2(r.left(), y), pos2(r.right(), y)], st);
            }
            for c in [r.left_top(), r.right_top(), r.left_bottom(), r.right_bottom()] {
                painter.rect_filled(Rect::from_center_size(c, vec2(10.0, 10.0)), 1.0, Color32::WHITE);
            }
        }
    }

    fn shape_object(&self, a: Pt, b: Pt) -> Option<Object> {
        let color = self.rgba();
        let width = self.width;
        Some(match self.tool {
            Tool::Line => Object::Line { a, b, color, width },
            Tool::Arrow => Object::Arrow {
                a,
                b,
                color,
                width,
                both: self.arrow_both,
            },
            Tool::Rect => Object::Rect {
                a: (a.0.min(b.0), a.1.min(b.1)),
                b: (a.0.max(b.0), a.1.max(b.1)),
                color,
                width,
                fill: self.fill,
            },
            Tool::Ellipse => Object::Ellipse {
                a: (a.0.min(b.0), a.1.min(b.1)),
                b: (a.0.max(b.0), a.1.max(b.1)),
                color,
                width,
                fill: self.fill,
            },
            _ => return None,
        })
    }

    fn handle_tool(
        &mut self,
        resp: &egui::Response,
        env: &mut Env<'_>,
        to_doc: &dyn Fn(Pos2) -> Pt,
        ctx: &egui::Context,
    ) {
        let primary = egui::PointerButton::Primary;
        let press = ctx.input(|i| i.pointer.press_origin());
        let pos = resp.interact_pointer_pos();
        let zoom = self.view.zoom.max(1e-3);
        match self.tool {
            Tool::Brush => {
                if resp.drag_started_by(primary)
                    && let Some(p) = press.or(pos)
                {
                    self.gesture = Some(Gesture::Stroke(vec![to_doc(p)]));
                }
                if resp.dragged_by(primary)
                    && let (Some(Gesture::Stroke(pts)), Some(p)) = (&mut self.gesture, pos)
                {
                    let q = to_doc(p);
                    if pts.last().is_none_or(|l| (l.0 - q.0).hypot(l.1 - q.1) > 1.5 / zoom) {
                        pts.push(q);
                    }
                }
                if resp.clicked_by(primary)
                    && let Some(p) = pos
                {
                    self.gesture = Some(Gesture::Stroke(vec![to_doc(p)]));
                }
                if (resp.drag_stopped() || resp.clicked_by(primary))
                    && let Some(Gesture::Stroke(pts)) = self.gesture.take()
                {
                    self.change();
                    self.doc.objects.push(Object::Stroke {
                        points: pts,
                        color: self.rgba(),
                        width: self.width,
                        hardness: self.hardness,
                    });
                    self.remember_color(env);
                }
            }
            Tool::Line
            | Tool::Arrow
            | Tool::Rect
            | Tool::Ellipse
            | Tool::Fill
            | Tool::Pixelate
            | Tool::Blur
            | Tool::Crop => {
                let area = matches!(self.tool, Tool::Fill | Tool::Pixelate | Tool::Blur | Tool::Crop);
                if resp.drag_started_by(primary)
                    && let Some(p) = press.or(pos)
                {
                    let a = to_doc(p);
                    self.gesture = Some(if area {
                        Gesture::Area(a, a)
                    } else {
                        Gesture::Shape(a, a)
                    });
                }
                if resp.dragged_by(primary)
                    && let Some(p) = pos
                {
                    let mut b = to_doc(p);
                    let ratio = self.aspect_ratio();
                    match &mut self.gesture {
                        Some(Gesture::Area(a, end)) => {
                            if self.tool == Tool::Crop
                                && let Some(r) = ratio
                            {
                                let w = b.0 - a.0;
                                let h = (w.abs() / r).copysign(b.1 - a.1);
                                b = (b.0, a.1 + h);
                            }
                            *end = b;
                            if self.tool == Tool::Crop {
                                self.crop = Some((*a, b));
                            }
                        }
                        Some(Gesture::Shape(_, end)) => *end = b,
                        _ => {}
                    }
                }
                if resp.drag_stopped() {
                    match self.gesture.take() {
                        Some(Gesture::Shape(a, b)) => {
                            if let Some(o) = self.shape_object(a, b) {
                                self.change();
                                self.doc.objects.push(o);
                                self.remember_color(env);
                            }
                        }
                        Some(Gesture::Area(a, b)) => {
                            let big = (b.0 - a.0).abs() > 2.0 && (b.1 - a.1).abs() > 2.0;
                            match self.tool {
                                Tool::Crop => {
                                    if big {
                                        let (lo, hi) = ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)));
                                        self.crop = Some((lo, hi));
                                    }
                                }
                                Tool::Fill if big => {
                                    let color = self.rgba();
                                    self.push_op(RasterOp::Fill { a, b, color });
                                    self.remember_color(env);
                                }
                                Tool::Pixelate if big => self.push_op(RasterOp::Pixelate {
                                    a,
                                    b,
                                    block: self.block,
                                }),
                                Tool::Blur if big => self.push_op(RasterOp::Blur {
                                    a,
                                    b,
                                    radius: self.radius,
                                }),
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
            }
            Tool::Text => {
                if resp.clicked_by(primary)
                    && let Some(p) = pos
                {
                    self.text_dialog = Some(TextDialog {
                        pos: to_doc(p),
                        text: String::new(),
                        index: None,
                    });
                }
            }
            Tool::Eyedropper => {
                self.hover_color = None;
                let hover = resp.hover_pos();
                if let (Some(p), Some(img)) = (hover, &self.preview_img) {
                    let (x, y) = to_doc(p);
                    let (dw, _) = self.doc.size();
                    let s = img.width as f32 / dw.max(1.0);
                    let (px, py) = ((x * s) as i64, (y * s) as i64);
                    if px >= 0 && py >= 0 && (px as u32) < img.width && (py as u32) < img.height {
                        let c = img.get(px as u32, py as u32);
                        self.hover_color = Some((c, (x.max(0.0) as u32, y.max(0.0) as u32)));
                        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                        // A loupe next to the cursor.
                        let painter =
                            ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("eyedropper")));
                        let origin = p + vec2(18.0, 18.0);
                        let card = Rect::from_min_size(origin, vec2(176.0, 64.0));
                        painter.rect_filled(card, 6.0, Color32::from_rgba_unmultiplied(28, 28, 32, 240));
                        let sw = Rect::from_min_size(origin + vec2(8.0, 8.0), vec2(48.0, 48.0));
                        painter.rect_filled(sw, 4.0, Color32::from_rgb(c[0], c[1], c[2]));
                        painter.rect_stroke(sw, 4.0, Stroke::new(1.0, Color32::WHITE), egui::StrokeKind::Outside);
                        let (h, sv, v) = rgb_to_hsv(c);
                        let text = format!(
                            "#{:02X}{:02X}{:02X}\nRGB {} {} {}\nHSV {:.0}° {:.0}% {:.0}%",
                            c[0],
                            c[1],
                            c[2],
                            c[0],
                            c[1],
                            c[2],
                            h,
                            sv * 100.0,
                            v * 100.0
                        );
                        painter.text(
                            origin + vec2(64.0, 8.0),
                            Align2::LEFT_TOP,
                            text,
                            FontId::monospace(11.5),
                            Color32::from_gray(230),
                        );
                    }
                }
                if resp.clicked_by(primary)
                    && let Some((c, _)) = self.hover_color
                {
                    self.color = Color32::from_rgba_unmultiplied(c[0], c[1], c[2], 255);
                    self.remember_color(env);
                    ctx.copy_text(format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]));
                    env.toast(format!(
                        "Цвет #{:02X}{:02X}{:02X} выбран и скопирован",
                        c[0], c[1], c[2]
                    ));
                }
            }
            Tool::Select => {
                let hit = |doc: &EditDoc, p: Pt| doc.objects.iter().rposition(|o| o.contains(p, 4.0 / zoom));
                if resp.clicked_by(primary)
                    && let Some(p) = pos
                {
                    self.selected = hit(&self.doc, to_doc(p));
                }
                if resp.double_clicked()
                    && let Some(i) = self.selected
                    && let Some(Object::Text { pos, text, .. }) = self.doc.objects.get(i)
                {
                    self.text_dialog = Some(TextDialog {
                        pos: *pos,
                        text: text.clone(),
                        index: Some(i),
                    });
                }
                if resp.drag_started_by(primary)
                    && let Some(p) = press.or(pos)
                {
                    let q = to_doc(p);
                    if let Some(i) = hit(&self.doc, q) {
                        self.selected = Some(i);
                        self.gesture = Some(Gesture::Move {
                            index: i,
                            last: q,
                            before: self.doc.clone(),
                        });
                    }
                }
                if resp.dragged_by(primary)
                    && let (Some(Gesture::Move { index, last, .. }), Some(p)) = (&mut self.gesture, pos)
                {
                    let q = to_doc(p);
                    if let Some(o) = self.doc.objects.get_mut(*index) {
                        o.translate(q.0 - last.0, q.1 - last.1);
                    }
                    *last = q;
                }
                if resp.drag_stopped()
                    && let Some(Gesture::Move { before, .. }) = self.gesture.take()
                {
                    self.history.record(&before);
                    self.dirty = true;
                }
            }
        }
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

    /// Renders at full resolution on a background thread and writes the file.
    fn save(&mut self, env: &mut Env<'_>, overwrite: bool) {
        if self.saving.is_some() || self.loaded.is_none() {
            return;
        }
        let doc = self.doc.clone();
        let source = self.path.clone();
        let target = if overwrite {
            source.clone()
        } else {
            glance_core::edits::copy_path(&source, &env.settings.editor.copy_template)
        };
        let quality = env.settings.editor.jpeg_quality;
        let backup_dir = env.backup_dir.clone();
        let (tx, rx) = crossbeam_channel::bounded(1);
        let ctx = env.ctx_cell.get().cloned();
        let _ = std::thread::Builder::new().name("editor-save".into()).spawn(move || {
            let res = (|| -> Result<PathBuf, String> {
                let full = glance_imaging::decode::decode_still(&source, None).map_err(|e| e.short_reason())?;
                let out = doc.render(&full.image);
                let exif = glance_imaging::edit::save::exif_for_copy(&source);
                let bytes =
                    glance_imaging::edit::save::encode_for(&out, &target, quality, exif).map_err(|e| e.to_string())?;
                if overwrite {
                    glance_core::edits::backup_original(&source, &backup_dir)
                        .map_err(|e| format!("резервная копия: {e}"))?;
                }
                glance_core::edits::write_atomic(&target, &bytes).map_err(|e| e.to_string())?;
                Ok(target)
            })();
            let _ = tx.send(res);
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
        self.saving = Some(rx);
    }

    fn copy_result(&self, env: &mut Env<'_>) {
        if self.loaded.is_none() {
            return;
        }
        let doc = self.doc.clone();
        let source = self.path.clone();
        let tx = env.msgs.clone();
        let ctx = env.ctx_cell.get().cloned();
        let _ = std::thread::Builder::new().name("editor-copy".into()).spawn(move || {
            let msg = match glance_imaging::decode::decode_still(&source, None) {
                Ok(full) => AppMsg::ClipboardImage(doc.render(&full.image)),
                Err(e) => AppMsg::Toast(format!("Не удалось скопировать: {}", e.short_reason())),
            };
            let _ = tx.send(msg);
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }
}

fn set_color(o: &mut Object, c: [u8; 4]) {
    match o {
        Object::Stroke { color, .. }
        | Object::Line { color, .. }
        | Object::Arrow { color, .. }
        | Object::Rect { color, .. }
        | Object::Ellipse { color, .. }
        | Object::Text { color, .. } => *color = c,
    }
}

fn set_width(o: &mut Object, w: f32) {
    match o {
        Object::Stroke { width, .. }
        | Object::Line { width, .. }
        | Object::Arrow { width, .. }
        | Object::Rect { width, .. }
        | Object::Ellipse { width, .. } => *width = w,
        Object::Text { .. } => {}
    }
}

/// Hue (degrees), saturation and value (0..1).
pub fn rgb_to_hsv(c: [u8; 4]) -> (f32, f32, f32) {
    let (r, g, b) = (c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if max == 0.0 { 0.0 } else { d / max };
    (h, s, max)
}

/// Swatch and numbers of a colour in the side panel.
fn color_info_ui(ui: &mut egui::Ui, c: [u8; 4], pos: Option<(u32, u32)>) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
        ui.painter().rect_filled(r, 4.0, Color32::from_rgb(c[0], c[1], c[2]));
        let (h, s, v) = rgb_to_hsv(c);
        let mut text = format!(
            "#{:02X}{:02X}{:02X}   RGB {} {} {}\nHSV {:.0}° {:.0}% {:.0}%",
            c[0],
            c[1],
            c[2],
            c[0],
            c[1],
            c[2],
            h,
            s * 100.0,
            v * 100.0
        );
        if let Some((x, y)) = pos {
            text.push_str(&format!("\nточка {x}, {y}"));
        }
        ui.label(RichText::new(text).monospace().small());
    });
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

/// Paints an object as egui shapes (the live preview of what will be rasterised on save).
fn paint_object(painter: &egui::Painter, o: &Object, to_screen: &dyn Fn(Pt) -> Pos2, zoom: f32) {
    match o {
        Object::Stroke {
            points,
            color,
            width,
            hardness,
        } => {
            let mut c = c32(*color);
            if *hardness < 0.5 {
                c = c.gamma_multiply(0.85);
            }
            let w = (width * zoom).max(1.0);
            if points.len() == 1 {
                painter.circle_filled(to_screen(points[0]), w / 2.0, c);
            } else {
                let pts: Vec<Pos2> = points.iter().map(|p| to_screen(*p)).collect();
                painter.add(Shape::line(pts.clone(), Stroke::new(w, c)));
                // Round joins and caps.
                for p in [pts[0], pts[pts.len() - 1]] {
                    painter.circle_filled(p, w / 2.0, c);
                }
            }
        }
        Object::Line { a, b, color, width } => {
            painter.line_segment(
                [to_screen(*a), to_screen(*b)],
                Stroke::new((width * zoom).max(1.0), c32(*color)),
            );
        }
        Object::Arrow {
            a,
            b,
            color,
            width,
            both,
        } => {
            let c = c32(*color);
            let (s0, s1) = arrow_shaft(*a, *b, *width, *both);
            painter.line_segment([to_screen(s0), to_screen(s1)], Stroke::new((width * zoom).max(1.0), c));
            let mut heads = vec![arrow_head(*a, *b, *width)];
            if *both {
                heads.push(arrow_head(*b, *a, *width));
            }
            for h in heads {
                painter.add(Shape::convex_polygon(
                    h.iter().map(|p| to_screen(*p)).collect(),
                    c,
                    Stroke::NONE,
                ));
            }
        }
        Object::Rect {
            a,
            b,
            color,
            width,
            fill,
        } => {
            let r = Rect::from_two_pos(to_screen(*a), to_screen(*b));
            if *fill {
                painter.rect_filled(r, 0.0, c32(*color));
            } else {
                painter.rect_stroke(
                    r,
                    0.0,
                    Stroke::new((width * zoom).max(1.0), c32(*color)),
                    egui::StrokeKind::Middle,
                );
            }
        }
        Object::Ellipse {
            a,
            b,
            color,
            width,
            fill,
        } => {
            let r = Rect::from_two_pos(to_screen(*a), to_screen(*b));
            let radius = r.size() / 2.0;
            if *fill {
                painter.add(Shape::ellipse_filled(r.center(), radius, c32(*color)));
            } else {
                painter.add(Shape::ellipse_stroke(
                    r.center(),
                    radius,
                    Stroke::new((width * zoom).max(1.0), c32(*color)),
                ));
            }
        }
        Object::Text {
            pos,
            text,
            size,
            color,
            font,
            outline,
            background,
        } => {
            let family = match font {
                FontKind::Sans => FontId::proportional(size * zoom * 0.95),
                FontKind::Mono => FontId::monospace(size * zoom * 0.95),
            };
            let p = to_screen(*pos);
            if let Some(bg) = background {
                let (w, h) = text_size(text, *size, *font);
                let pad = text_padding(*size) * zoom;
                painter.rect_filled(
                    Rect::from_min_size(p - Vec2::splat(pad), vec2(w * zoom, h * zoom) + Vec2::splat(2.0 * pad)),
                    0.0,
                    c32(*bg),
                );
            }
            if let Some(oc) = outline {
                let r = (size * zoom / 14.0).clamp(1.0, 6.0);
                for k in 0..8 {
                    let a = k as f32 * std::f32::consts::TAU / 8.0;
                    painter.text(
                        p + vec2(a.cos(), a.sin()) * r,
                        Align2::LEFT_TOP,
                        text,
                        family.clone(),
                        c32(*oc),
                    );
                }
            }
            painter.text(p, Align2::LEFT_TOP, text, family, c32(*color));
        }
    }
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
