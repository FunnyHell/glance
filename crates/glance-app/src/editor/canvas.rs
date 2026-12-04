//! The editing canvas: zoom and pan, tool gestures, drawing objects over the preview.
use super::*;

/// Paints an object as egui shapes (the live preview of what will be rasterised on save).
pub(super) fn paint_object(painter: &egui::Painter, o: &Object, to_screen: &dyn Fn(Pt) -> Pos2, zoom: f32) {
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

impl Editor {
    pub(super) fn canvas(&mut self, ui: &mut egui::Ui, env: &mut Env<'_>, viewport: Rect) {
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
                    Stroke::new(1.0, crate::style::accent().lerp_to_gamma(Color32::WHITE, 0.2)),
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
            // The frame alone changes nothing: a button right at it (besides Enter and the
            // side panel) makes that obvious.
            if self.gesture.is_none() {
                let size = vec2(110.0, 26.0);
                let mut min = r.right_bottom() + vec2(-size.x, 8.0);
                if min.y + size.y > viewport.bottom() - 4.0 {
                    min.y = r.bottom() - size.y - 8.0;
                }
                min.x = min.x.clamp(viewport.left() + 4.0, viewport.right() - size.x - 4.0);
                min.y = min.y.clamp(viewport.top() + 4.0, viewport.bottom() - size.y - 4.0);
                if ui
                    .put(Rect::from_min_size(min, size), egui::Button::new("Применить"))
                    .on_hover_text("Обрезать по рамке (Enter)")
                    .clicked()
                {
                    self.apply_crop();
                }
            }
        }
    }

    pub(super) fn shape_object(&self, a: Pt, b: Pt) -> Option<Object> {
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

    pub(super) fn handle_tool(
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
}
