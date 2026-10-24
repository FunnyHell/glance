//! The side panel: tools and their options, geometry, colour corrections, colour info.
use super::*;

pub(super) fn set_color(o: &mut Object, c: [u8; 4]) {
    match o {
        Object::Stroke { color, .. }
        | Object::Line { color, .. }
        | Object::Arrow { color, .. }
        | Object::Rect { color, .. }
        | Object::Ellipse { color, .. }
        | Object::Text { color, .. } => *color = c,
    }
}

pub(super) fn set_width(o: &mut Object, w: f32) {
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
pub(super) fn color_info_ui(ui: &mut egui::Ui, c: [u8; 4], pos: Option<(u32, u32)>) {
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

impl Editor {
    pub(super) fn side_panel(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>) {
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

    pub(super) fn color_row(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>) {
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
    pub(super) fn apply_to_selected<T: Copy>(&mut self, f: impl Fn(&mut Object, T), v: T) {
        if let Some(i) = self.selected
            && i < self.doc.objects.len()
        {
            self.change();
            f(&mut self.doc.objects[i], v);
        }
    }

    pub(super) fn tool_options(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>) {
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

    pub(super) fn geometry_ui(&mut self, ui: &mut egui::Ui) {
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

    pub(super) fn color_ui(&mut self, ui: &mut egui::Ui) {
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
}
