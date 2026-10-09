//! Editable drawing objects and their anti-aliased rasterisation.

use crate::Rgba;
use ab_glyph::{Font, FontRef, PxScale, ScaleFont};

pub type Pt = (f32, f32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontKind {
    Sans,
    Mono,
}

impl FontKind {
    pub fn data(self) -> &'static [u8] {
        match self {
            FontKind::Sans => epaint_default_fonts::UBUNTU_LIGHT,
            FontKind::Mono => epaint_default_fonts::HACK_REGULAR,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Object {
    /// Freehand brush stroke.
    Stroke {
        points: Vec<Pt>,
        color: [u8; 4],
        width: f32,
        /// 0 = soft edge, 1 = hard edge.
        hardness: f32,
    },
    Line {
        a: Pt,
        b: Pt,
        color: [u8; 4],
        width: f32,
    },
    Arrow {
        a: Pt,
        b: Pt,
        color: [u8; 4],
        width: f32,
        /// Heads at both ends.
        both: bool,
    },
    Rect {
        a: Pt,
        b: Pt,
        color: [u8; 4],
        width: f32,
        fill: bool,
    },
    Ellipse {
        a: Pt,
        b: Pt,
        color: [u8; 4],
        width: f32,
        fill: bool,
    },
    Text {
        /// Top-left corner.
        pos: Pt,
        text: String,
        size: f32,
        color: [u8; 4],
        font: FontKind,
        outline: Option<[u8; 4]>,
        background: Option<[u8; 4]>,
    },
}

/// Arrow head polygon for a shaft from `a` to `b`.
pub fn arrow_head(a: Pt, b: Pt, width: f32) -> [Pt; 3] {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
    let (ux, uy) = (dx / len, dy / len);
    let head = (width * 3.5).max(10.0).min(len);
    let half = head * 0.45;
    let base = (b.0 - ux * head, b.1 - uy * head);
    [
        b,
        (base.0 - uy * half, base.1 + ux * half),
        (base.0 + uy * half, base.1 - ux * half),
    ]
}

/// The shaft of an arrow: it stops at the base of the head(s), so the line never sticks out
/// past the tip.
pub fn arrow_shaft(a: Pt, b: Pt, width: f32, both: bool) -> (Pt, Pt) {
    let base = |from: Pt, to: Pt| {
        let h = arrow_head(from, to, width);
        // Slightly inside the head so the joint has no gap.
        let m = ((h[1].0 + h[2].0) / 2.0, (h[1].1 + h[2].1) / 2.0);
        (m.0 + (to.0 - m.0) * 0.15, m.1 + (to.1 - m.1) * 0.15)
    };
    let end = base(a, b);
    let start = if both { base(b, a) } else { a };
    (start, end)
}

/// Text block metrics: (width, height) in pixels.
pub fn text_size(text: &str, size: f32, font: FontKind) -> (f32, f32) {
    let Ok(f) = FontRef::try_from_slice(font.data()) else {
        return (0.0, 0.0);
    };
    let sf = f.as_scaled(PxScale::from(size));
    let line_h = sf.height() + sf.line_gap();
    let mut w: f32 = 0.0;
    let mut lines = 0;
    for line in text.split('\n') {
        lines += 1;
        let mut x = 0.0;
        let mut prev = None;
        for ch in line.chars() {
            let g = sf.glyph_id(ch);
            if let Some(p) = prev {
                x += sf.kern(p, g);
            }
            x += sf.h_advance(g);
            prev = Some(g);
        }
        w = w.max(x);
    }
    (w, line_h * lines.max(1) as f32)
}

/// Padding of the text background box.
pub fn text_padding(size: f32) -> f32 {
    (size * 0.25).max(2.0)
}

impl Object {
    /// Moves every coordinate through `f` and scales sizes by `s`.
    pub fn map(&mut self, f: &dyn Fn(Pt) -> Pt, s: f32) {
        match self {
            Object::Stroke { points, width, .. } => {
                for p in points.iter_mut() {
                    *p = f(*p);
                }
                *width *= s;
            }
            Object::Line { a, b, width, .. } | Object::Arrow { a, b, width, .. } => {
                *a = f(*a);
                *b = f(*b);
                *width *= s;
            }
            Object::Rect { a, b, width, .. } | Object::Ellipse { a, b, width, .. } => {
                let (p, q) = (f(*a), f(*b));
                *a = (p.0.min(q.0), p.1.min(q.1));
                *b = (p.0.max(q.0), p.1.max(q.1));
                *width *= s;
            }
            Object::Text { pos, size, .. } => {
                *pos = f(*pos);
                *size *= s;
            }
        }
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        self.map(&|p| (p.0 + dx, p.1 + dy), 1.0);
    }

    /// Bounding box (min, max).
    pub fn bounds(&self) -> (Pt, Pt) {
        let grow = |(a, b): (Pt, Pt), r: f32| ((a.0 - r, a.1 - r), (b.0 + r, b.1 + r));
        let bbox = |pts: &[Pt]| {
            let mut lo = (f32::MAX, f32::MAX);
            let mut hi = (f32::MIN, f32::MIN);
            for p in pts {
                lo = (lo.0.min(p.0), lo.1.min(p.1));
                hi = (hi.0.max(p.0), hi.1.max(p.1));
            }
            (lo, hi)
        };
        match self {
            Object::Stroke { points, width, .. } => grow(bbox(points), width / 2.0 + 1.0),
            Object::Line { a, b, width, .. } => grow(bbox(&[*a, *b]), width / 2.0 + 1.0),
            Object::Arrow { a, b, width, .. } => {
                let mut pts = vec![*a, *b];
                pts.extend(arrow_head(*a, *b, *width));
                pts.extend(arrow_head(*b, *a, *width));
                grow(bbox(&pts), width / 2.0 + 1.0)
            }
            Object::Rect { a, b, width, .. } | Object::Ellipse { a, b, width, .. } => {
                grow(bbox(&[*a, *b]), width / 2.0 + 1.0)
            }
            Object::Text {
                pos, text, size, font, ..
            } => {
                let (w, h) = text_size(text, *size, *font);
                grow((*pos, (pos.0 + w, pos.1 + h)), text_padding(*size))
            }
        }
    }

    pub fn contains(&self, p: Pt, slack: f32) -> bool {
        let (lo, hi) = self.bounds();
        p.0 >= lo.0 - slack && p.0 <= hi.0 + slack && p.1 >= lo.1 - slack && p.1 <= hi.1 + slack
    }

    pub fn color(&self) -> [u8; 4] {
        match self {
            Object::Stroke { color, .. }
            | Object::Line { color, .. }
            | Object::Arrow { color, .. }
            | Object::Rect { color, .. }
            | Object::Ellipse { color, .. }
            | Object::Text { color, .. } => *color,
        }
    }
}

/// Coverage accumulated over an object's bounding box, then composited once.
struct Mask {
    x0: i64,
    y0: i64,
    w: usize,
    h: usize,
    a: Vec<f32>,
}

impl Mask {
    fn new(lo: Pt, hi: Pt, img: &Rgba) -> Option<Self> {
        let x0 = (lo.0.floor() as i64).max(0);
        let y0 = (lo.1.floor() as i64).max(0);
        let x1 = (hi.0.ceil() as i64).min(img.width as i64);
        let y1 = (hi.1.ceil() as i64).min(img.height as i64);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
        Some(Self {
            x0,
            y0,
            w,
            h,
            a: vec![0.0; w * h],
        })
    }

    fn for_each(&mut self, mut f: impl FnMut(f32, f32) -> f32) {
        for j in 0..self.h {
            for i in 0..self.w {
                let (x, y) = (self.x0 as f32 + i as f32 + 0.5, self.y0 as f32 + j as f32 + 0.5);
                let v = f(x, y);
                let a = &mut self.a[j * self.w + i];
                *a = a.max(v);
            }
        }
    }

    fn composite(&self, img: &mut Rgba, color: [u8; 4]) {
        let ca = color[3] as f32 / 255.0;
        for j in 0..self.h {
            for i in 0..self.w {
                let cov = self.a[j * self.w + i].clamp(0.0, 1.0) * ca;
                if cov <= 0.0 {
                    continue;
                }
                let (x, y) = ((self.x0 + i as i64) as u32, (self.y0 + j as i64) as u32);
                let p = img.get(x, y);
                let pa = p[3] as f32 / 255.0;
                let oa = cov + pa * (1.0 - cov);
                let mut o = [0u8; 4];
                for c in 0..3 {
                    let v = (color[c] as f32 * cov + p[c] as f32 * pa * (1.0 - cov)) / oa.max(1e-6);
                    o[c] = v.clamp(0.0, 255.0) as u8;
                }
                o[3] = (oa * 255.0 + 0.5) as u8;
                img.put(x, y, o);
            }
        }
    }
}

fn seg_dist(p: Pt, a: Pt, b: Pt) -> f32 {
    let (vx, vy) = (b.0 - a.0, b.1 - a.1);
    let (wx, wy) = (p.0 - a.0, p.1 - a.1);
    let l2 = vx * vx + vy * vy;
    let t = if l2 > 0.0 {
        ((wx * vx + wy * vy) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (dx, dy) = (wx - t * vx, wy - t * vy);
    (dx * dx + dy * dy).sqrt()
}

/// Coverage of a round-capped line of radius `r` at distance `d`, with an edge softness.
fn edge(d: f32, r: f32, softness: f32) -> f32 {
    let s = softness.max(0.5);
    ((r - d) / s + 0.5).clamp(0.0, 1.0)
}

fn polyline(mask: &mut Mask, pts: &[Pt], width: f32, hardness: f32) {
    let r = width / 2.0;
    let soft = (1.0 - hardness.clamp(0.0, 1.0)) * r + 0.5;
    mask.for_each(|x, y| {
        let mut d = f32::MAX;
        if pts.len() == 1 {
            d = seg_dist((x, y), pts[0], pts[0]);
        }
        for w in pts.windows(2) {
            d = d.min(seg_dist((x, y), w[0], w[1]));
        }
        edge(d, r, soft)
    });
}

fn triangle(mask: &mut Mask, t: [Pt; 3]) {
    let edge_fn = |a: Pt, b: Pt, p: Pt| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
    let area = edge_fn(t[0], t[1], t[2]);
    mask.for_each(|x, y| {
        let p = (x, y);
        let inside = [edge_fn(t[0], t[1], p), edge_fn(t[1], t[2], p), edge_fn(t[2], t[0], p)]
            .iter()
            .all(|e| e * area >= 0.0);
        if inside {
            1.0
        } else {
            let d = seg_dist(p, t[0], t[1])
                .min(seg_dist(p, t[1], t[2]))
                .min(seg_dist(p, t[2], t[0]));
            (1.0 - d).clamp(0.0, 1.0) * 0.5
        }
    });
}

/// Draws one object onto the image. Coordinates are multiplied by `scale` (for previews).
pub fn draw(img: &mut Rgba, obj: &Object, scale: f32) {
    let mut o = obj.clone();
    if (scale - 1.0).abs() > f32::EPSILON {
        o.map(&|p| (p.0 * scale, p.1 * scale), scale);
    }
    let (lo, hi) = o.bounds();
    let Some(mut mask) = Mask::new(lo, hi, img) else { return };
    match &o {
        Object::Stroke {
            points,
            color,
            width,
            hardness,
        } => {
            polyline(&mut mask, points, *width, *hardness);
            mask.composite(img, *color);
        }
        Object::Line { a, b, color, width } => {
            polyline(&mut mask, &[*a, *b], *width, 1.0);
            mask.composite(img, *color);
        }
        Object::Arrow {
            a,
            b,
            color,
            width,
            both,
        } => {
            let (s0, s1) = arrow_shaft(*a, *b, *width, *both);
            // Butt end at the head: a round cap would poke out of the narrow head.
            polyline(&mut mask, &[s0, s1], *width, 1.0);
            triangle(&mut mask, arrow_head(*a, *b, *width));
            if *both {
                triangle(&mut mask, arrow_head(*b, *a, *width));
            }
            mask.composite(img, *color);
        }
        Object::Rect {
            a,
            b,
            color,
            width,
            fill,
        } => {
            if *fill {
                let (a, b) = (*a, *b);
                mask.for_each(|x, y| {
                    let dx = (x - a.0).min(b.0 - x);
                    let dy = (y - a.1).min(b.1 - y);
                    (dx.min(dy) + 0.5).clamp(0.0, 1.0)
                });
            } else {
                let corners = [*a, (b.0, a.1), *b, (a.0, b.1), *a];
                polyline(&mut mask, &corners, *width, 1.0);
            }
            mask.composite(img, *color);
        }
        Object::Ellipse {
            a,
            b,
            color,
            width,
            fill,
        } => {
            let (cx, cy) = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
            let (rx, ry) = (((b.0 - a.0) / 2.0).abs().max(0.5), ((b.1 - a.1) / 2.0).abs().max(0.5));
            let (fill, width) = (*fill, *width);
            mask.for_each(|x, y| {
                let (nx, ny) = ((x - cx) / rx, (y - cy) / ry);
                let f = nx * nx + ny * ny - 1.0;
                let gx = 2.0 * nx / rx;
                let gy = 2.0 * ny / ry;
                // Signed distance (approximate) to the ellipse outline.
                let d = f / (gx * gx + gy * gy).sqrt().max(1e-6);
                if fill {
                    (0.5 - d).clamp(0.0, 1.0)
                } else {
                    edge(d.abs(), width / 2.0, 0.5)
                }
            });
            mask.composite(img, *color);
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
            if let Some(bg) = background {
                let (w, h) = text_size(text, *size, *font);
                let p = text_padding(*size);
                let r = Object::Rect {
                    a: (pos.0 - p, pos.1 - p),
                    b: (pos.0 + w + p, pos.1 + h + p),
                    color: *bg,
                    width: 0.0,
                    fill: true,
                };
                draw(img, &r, 1.0);
            }
            let glyphs = text_coverage(text, *size, *font, *pos, &mut mask);
            if let (Some(oc), true) = (outline, glyphs) {
                // Outline: dilate the glyph coverage, paint it first, then the text on top.
                let radius = (*size / 14.0).clamp(1.0, 6.0);
                let base = mask.a.clone();
                let mut dil = base.clone();
                let ri = radius.ceil() as i64;
                for j in 0..mask.h as i64 {
                    for i in 0..mask.w as i64 {
                        let mut m: f32 = 0.0;
                        for dy in -ri..=ri {
                            for dx in -ri..=ri {
                                let d = ((dx * dx + dy * dy) as f32).sqrt();
                                if d > radius + 0.5 {
                                    continue;
                                }
                                let (x, y) = (i + dx, j + dy);
                                if x < 0 || y < 0 || x >= mask.w as i64 || y >= mask.h as i64 {
                                    continue;
                                }
                                let w = (radius + 0.5 - d).clamp(0.0, 1.0);
                                m = m.max(base[(y as usize) * mask.w + x as usize] * w);
                            }
                        }
                        dil[(j as usize) * mask.w + i as usize] = m;
                    }
                }
                mask.a = dil;
                mask.composite(img, *oc);
                mask.a = base;
            }
            mask.composite(img, *color);
        }
    }
}

/// Fills the mask with glyph coverage. Returns false if the font failed to load.
fn text_coverage(text: &str, size: f32, font: FontKind, pos: Pt, mask: &mut Mask) -> bool {
    let Ok(f) = FontRef::try_from_slice(font.data()) else {
        return false;
    };
    let scale = PxScale::from(size);
    let sf = f.as_scaled(scale);
    let line_h = sf.height() + sf.line_gap();
    for (li, line) in text.split('\n').enumerate() {
        let mut x = pos.0;
        let baseline = pos.1 + sf.ascent() + li as f32 * line_h;
        let mut prev = None;
        for ch in line.chars() {
            let id = sf.glyph_id(ch);
            if let Some(p) = prev {
                x += sf.kern(p, id);
            }
            let glyph = id.with_scale_and_position(scale, ab_glyph::point(x, baseline));
            x += sf.h_advance(id);
            prev = Some(id);
            if let Some(outlined) = f.outline_glyph(glyph) {
                let b = outlined.px_bounds();
                outlined.draw(|gx, gy, c| {
                    let px = b.min.x as i64 + gx as i64 - mask.x0;
                    let py = b.min.y as i64 + gy as i64 - mask.y0;
                    if px >= 0 && py >= 0 && (px as usize) < mask.w && (py as usize) < mask.h {
                        let a = &mut mask.a[py as usize * mask.w + px as usize];
                        *a = a.max(c);
                    }
                });
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 4] = [255, 0, 0, 255];

    #[test]
    fn line_covers_its_path_only() {
        let mut img = Rgba::filled(40, 20, [0, 0, 0, 255]);
        draw(
            &mut img,
            &Object::Line {
                a: (5.0, 10.0),
                b: (35.0, 10.0),
                color: RED,
                width: 4.0,
            },
            1.0,
        );
        assert_eq!(img.get(20, 10), RED);
        assert_eq!(img.get(20, 2), [0, 0, 0, 255]);
    }

    #[test]
    fn filled_shapes() {
        let mut img = Rgba::filled(50, 50, [0, 0, 0, 255]);
        draw(
            &mut img,
            &Object::Ellipse {
                a: (10.0, 10.0),
                b: (40.0, 40.0),
                color: RED,
                width: 2.0,
                fill: true,
            },
            1.0,
        );
        assert_eq!(img.get(25, 25), RED);
        assert_eq!(img.get(11, 11), [0, 0, 0, 255]);
        let mut img = Rgba::filled(50, 50, [0, 0, 0, 255]);
        draw(
            &mut img,
            &Object::Rect {
                a: (10.0, 10.0),
                b: (40.0, 40.0),
                color: RED,
                width: 2.0,
                fill: false,
            },
            1.0,
        );
        assert_eq!(img.get(10, 25), RED);
        assert_eq!(img.get(25, 25), [0, 0, 0, 255]);
    }

    #[test]
    fn arrow_has_a_head() {
        let mut img = Rgba::filled(60, 40, [0, 0, 0, 255]);
        draw(
            &mut img,
            &Object::Arrow {
                a: (5.0, 20.0),
                b: (55.0, 20.0),
                color: RED,
                width: 2.0,
                both: false,
            },
            1.0,
        );
        // Wider near the tip than the shaft.
        assert_eq!(img.get(47, 22), RED);
        assert_eq!(img.get(15, 22), [0, 0, 0, 255]);
        // Nothing beyond the tip.
        assert_eq!(img.get(57, 20), [0, 0, 0, 255]);
        let (s0, s1) = arrow_shaft((0.0, 0.0), (100.0, 0.0), 4.0, true);
        assert!(s0.0 > 5.0 && s1.0 < 95.0);
    }

    #[test]
    fn text_with_background_and_cyrillic() {
        let mut img = Rgba::filled(200, 60, [0, 0, 0, 255]);
        let t = Object::Text {
            pos: (10.0, 10.0),
            text: "Привет".into(),
            size: 24.0,
            color: [255, 255, 255, 255],
            font: FontKind::Sans,
            outline: Some([0, 0, 255, 255]),
            background: Some([0, 128, 0, 255]),
        };
        draw(&mut img, &t, 1.0);
        let white = img
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 200 && p[1] > 200)
            .count();
        let green = img
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| **p == [0, 128, 0, 255])
            .count();
        assert!(white > 30, "white {white}");
        assert!(green > 100);
        let (w, h) = text_size("Привет", 24.0, FontKind::Sans);
        assert!(w > 40.0 && h > 20.0);
    }

    #[test]
    fn map_and_scale() {
        let mut o = Object::Rect {
            a: (10.0, 10.0),
            b: (20.0, 30.0),
            color: RED,
            width: 2.0,
            fill: false,
        };
        o.map(&|p| (100.0 - p.1, p.0), 2.0);
        assert_eq!(
            o,
            Object::Rect {
                a: (70.0, 10.0),
                b: (90.0, 20.0),
                color: RED,
                width: 4.0,
                fill: false
            }
        );
        assert!(o.contains((80.0, 15.0), 0.0));
    }
}
