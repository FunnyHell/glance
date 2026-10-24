//! Drawing one thumbnail cell: picture, decorations, captions, selection tick.
use super::*;

/// Lays out one line of text, cut with an ellipsis to `width`.
pub(super) fn elided(
    painter: &egui::Painter,
    text: &str,
    width: f32,
    color: Color32,
    size: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping {
        max_width: width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    painter.layout_job(job)
}

/// Draws one cell; returns the screen rectangle of the picture, if it has one.
/// The selection tick in the top-left corner of a cell.
pub(super) fn check_rect(cell: Rect) -> Rect {
    Rect::from_min_size(cell.min + vec2(6.0, 6.0), vec2(22.0, 22.0))
}

pub(super) fn draw_check(painter: &egui::Painter, r: Rect, selected: bool, hovered: bool, opacity: f32) {
    let a = |v: u8| (v as f32 * opacity) as u8;
    let c = r.center();
    if selected {
        let ac = crate::style::accent();
        painter.circle_filled(c, 10.0, Color32::from_rgba_unmultiplied(ac.r(), ac.g(), ac.b(), a(255)));
    } else {
        let fill = if hovered { 120 } else { 70 };
        painter.circle_filled(c, 10.0, Color32::from_black_alpha(a(fill)));
        painter.circle_stroke(c, 10.0, Stroke::new(1.5, Color32::from_white_alpha(a(220))));
    }
    if selected || hovered {
        let stroke = Stroke::new(2.0, Color32::from_white_alpha(a(if selected { 255 } else { 150 })));
        painter.line_segment([c + vec2(-4.5, 0.0), c + vec2(-1.5, 3.5)], stroke);
        painter.line_segment([c + vec2(-1.5, 3.5), c + vec2(5.0, -3.5)], stroke);
    }
}

pub(super) fn draw_cell(
    painter: &egui::Painter,
    env: &mut Env<'_>,
    f: &FileRec,
    rect: Rect,
    selected: bool,
    hover: f32,
    // Captions and placeholders follow the brightness of the background.
    light_bg: bool,
) -> Option<Rect> {
    let mut picture = None;
    let g = &env.settings.gallery;
    let fx = crate::style::effects();
    let img_rect = Rect::from_min_size(rect.min, vec2(rect.width(), rect.width()));
    let corner = if g.rounded_thumbs { 6 } else { 2 };
    if selected {
        let a = crate::style::accent();
        painter.rect_filled(
            rect.expand(2.0),
            CornerRadius::same(corner + 1),
            Color32::from_rgba_unmultiplied(a.r(), a.g(), a.b(), 100),
        );
    } else if hover > 0.0 {
        let tint = if light_bg {
            Color32::from_black_alpha((16.0 * hover) as u8)
        } else {
            Color32::from_white_alpha((22.0 * hover) as u8)
        };
        painter.rect_filled(rect.expand(2.0), CornerRadius::same(corner + 1), tint);
    }
    let quarters = f.rotation % 4;
    if let Some(t) = env.thumbs.get(&f.path) {
        let tex_size = t.tex.size_vec2();
        let rotated = if quarters % 2 == 1 {
            vec2(tex_size.y, tex_size.x)
        } else {
            tex_size
        };
        let (dest, uv) = if g.square_thumbs {
            // Fill the square, cropping the centre of the texture.
            let side = tex_size.x.min(tex_size.y);
            let uv = Rect::from_center_size(
                pos2(0.5, 0.5),
                vec2(side / tex_size.x.max(1.0), side / tex_size.y.max(1.0)),
            );
            (img_rect.shrink(2.0), uv)
        } else {
            // Bottom-aligned, so landscape pictures sit right above their captions.
            let scale = (img_rect.width() - 4.0) / rotated.x.max(rotated.y).max(1.0);
            let size = rotated * scale;
            let min = pos2(img_rect.center().x - size.x / 2.0, img_rect.bottom() - 2.0 - size.y);
            (
                Rect::from_min_size(min, size),
                Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            )
        };
        let fade = t.fade();
        if fade < 1.0 {
            painter.ctx().request_repaint();
        }
        // A slight lift under the pointer.
        let dest = if g.hover_zoom && fx && hover > 0.0 {
            Rect::from_center_size(dest.center(), dest.size() * (1.0 + 0.035 * hover))
        } else {
            dest
        };
        let rounding = if g.rounded_thumbs {
            CornerRadius::same(corner)
        } else {
            CornerRadius::ZERO
        };
        if g.thumb_shadow && fx {
            let shadow = egui::epaint::Shadow {
                offset: [0, 3],
                blur: 12,
                spread: 0,
                color: Color32::from_black_alpha(((if light_bg { 60.0 } else { 110.0 }) * fade) as u8),
            };
            painter.add(shadow.as_shape(dest, rounding));
        }
        let tint = Color32::from_white_alpha((fade * 255.0) as u8);
        if g.rounded_thumbs && quarters == 0 {
            painter.add(egui::epaint::RectShape::filled(dest, rounding, tint).with_texture(t.tex.id(), uv));
        } else {
            paint_quad_uv(painter, t.tex.id(), dest, uv, quarters, tint);
        }
        picture = Some(dest);
    } else if let Some(reason) = env.thumbs.failure(&f.path) {
        let bad = if light_bg {
            Color32::from_rgb(244, 226, 222)
        } else {
            Color32::from_rgb(45, 32, 32)
        };
        painter.rect_filled(img_rect.shrink(6.0), corner, bad);
        painter.text(
            img_rect.center() - vec2(0.0, 8.0),
            Align2::CENTER_CENTER,
            icons::WARNING,
            FontId::proportional(22.0),
            Color32::from_rgb(220, 140, 80),
        );
        let gal = elided(
            painter,
            reason,
            img_rect.width() - 16.0,
            if light_bg {
                Color32::from_rgb(150, 70, 50)
            } else {
                Color32::from_rgb(220, 160, 140)
            },
            11.0,
        );
        painter.galley(
            pos2(img_rect.center().x - gal.size().x / 2.0, img_rect.center().y + 12.0),
            gal,
            Color32::WHITE,
        );
    } else {
        let placeholder = if light_bg {
            Color32::from_gray(222)
        } else {
            Color32::from_gray(36)
        };
        painter.rect_filled(img_rect.shrink(6.0), corner, placeholder);
    }
    if f.favorite {
        painter.text(
            img_rect.right_top() + vec2(-8.0, 8.0),
            Align2::RIGHT_TOP,
            icons::HEART,
            FontId::proportional(14.0),
            Color32::from_rgb(240, 90, 110),
        );
    }
    if f.rating > 0 {
        painter.text(
            img_rect.left_bottom() + vec2(6.0, -6.0),
            Align2::LEFT_BOTTOM,
            icons::STAR.repeat(f.rating as usize),
            FontId::proportional(12.0),
            Color32::from_rgb(250, 200, 60),
        );
    }
    let mut y = img_rect.bottom() + 2.0;
    let w = rect.width();
    let mut line = |text: &str, color: Color32| {
        let gal = elided(painter, text, w, color, 12.0);
        painter.galley(pos2(rect.center().x - gal.size().x / 2.0, y), gal, color);
        y += CAPTION_LINE;
    };
    let (main, weak) = if light_bg {
        (Color32::from_gray(35), Color32::from_gray(105))
    } else {
        (Color32::from_gray(210), Color32::GRAY)
    };
    if g.show_name {
        line(&f.name, main);
    }
    if g.show_size {
        line(&format!("{}×{} · {}", f.width, f.height, human_size(f.size)), weak);
    }
    if g.show_date {
        let d = format_timestamp(file_date(f));
        line(d.split(' ').next().unwrap_or(&d), weak);
    }
    if g.show_tags {
        let names: Vec<&str> = f
            .tags
            .iter()
            .filter_map(|t| env.library.tag(*t).map(|t| t.name.as_str()))
            .collect();
        line(&names.join(", "), Color32::from_rgb(140, 180, 230));
    }
    picture
}
