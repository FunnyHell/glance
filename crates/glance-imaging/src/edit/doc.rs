//! The editor document: raster operations, colour corrections and editable objects, plus
//! undo history. Everything is reversible until the document is rendered for saving.
//!
//! Coordinates are in full-resolution pixels of the image *as it is at that step*. The same
//! document renders a reduced preview by passing a smaller source: all parameters are scaled.

use crate::Rgba;
use crate::edit::adjust::ColorAdjust;
use crate::edit::draw::{Object, Pt, draw};
use crate::edit::geometry::{
    crop, flip_horizontal, flip_vertical, inscribed_size, rotate90_ccw, rotate90_cw, rotate180, straighten,
    straighten_point,
};
use crate::edit::region::{IRect, blur, fill, pixelate};
use crate::resize::{ResizeQuality, resize_rgba};

#[derive(Clone, Debug, PartialEq)]
pub enum RasterOp {
    RotateCw,
    RotateCcw,
    Rotate180,
    FlipH,
    FlipV,
    Crop {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
    /// Degrees, positive = clockwise; empty corners are cropped.
    Straighten(f32),
    Resize {
        w: u32,
        h: u32,
    },
    Fill {
        a: Pt,
        b: Pt,
        color: [u8; 4],
    },
    Pixelate {
        a: Pt,
        b: Pt,
        block: f32,
    },
    Blur {
        a: Pt,
        b: Pt,
        radius: f32,
    },
}

impl RasterOp {
    /// Size after the operation (full resolution).
    pub fn out_size(&self, w: f32, h: f32) -> (f32, f32) {
        match self {
            RasterOp::RotateCw | RasterOp::RotateCcw => (h, w),
            RasterOp::Crop { w: cw, h: ch, .. } => (*cw, *ch),
            RasterOp::Straighten(d) => {
                let (ow, oh) = inscribed_size(w, h, d.to_radians());
                (ow.floor().max(1.0), oh.floor().max(1.0))
            }
            RasterOp::Resize { w, h } => (*w as f32, *h as f32),
            _ => (w, h),
        }
    }

    /// Where a point moves (for keeping drawn objects in place).
    pub fn map_point(&self, p: Pt, w: f32, h: f32) -> Pt {
        match self {
            RasterOp::RotateCw => (h - p.1, p.0),
            RasterOp::RotateCcw => (p.1, w - p.0),
            RasterOp::Rotate180 => (w - p.0, h - p.1),
            RasterOp::FlipH => (w - p.0, p.1),
            RasterOp::FlipV => (p.0, h - p.1),
            RasterOp::Crop { x, y, .. } => (p.0 - x, p.1 - y),
            RasterOp::Straighten(d) => straighten_point(p, w, h, *d),
            RasterOp::Resize { w: nw, h: nh } => (p.0 * *nw as f32 / w.max(1.0), p.1 * *nh as f32 / h.max(1.0)),
            _ => p,
        }
    }

    /// How sizes (line widths, font sizes) scale.
    pub fn size_scale(&self, w: f32, h: f32) -> f32 {
        match self {
            RasterOp::Resize { w: nw, h: nh } => ((*nw as f32 / w.max(1.0)) + (*nh as f32 / h.max(1.0))) / 2.0,
            _ => 1.0,
        }
    }

    /// Applies the operation to an image whose size is `scale` × the full size.
    pub fn apply(&self, img: &Rgba, scale: f32) -> Rgba {
        let rect = |a: Pt, b: Pt| {
            IRect::from_f32(
                a.0 * scale,
                a.1 * scale,
                b.0 * scale,
                b.1 * scale,
                img.width,
                img.height,
            )
        };
        match self {
            RasterOp::RotateCw => rotate90_cw(img),
            RasterOp::RotateCcw => rotate90_ccw(img),
            RasterOp::Rotate180 => rotate180(img),
            RasterOp::FlipH => flip_horizontal(img),
            RasterOp::FlipV => flip_vertical(img),
            RasterOp::Crop { x, y, w, h } => match rect((*x, *y), (x + w, y + h)) {
                Some(r) => crop(img, r),
                None => img.clone(),
            },
            RasterOp::Straighten(d) => straighten(img, *d),
            RasterOp::Resize { w, h } => {
                let (tw, th) = (
                    ((*w as f32 * scale).round() as u32).max(1),
                    ((*h as f32 * scale).round() as u32).max(1),
                );
                resize_rgba(img, tw, th, ResizeQuality::Best).unwrap_or_else(|_| img.clone())
            }
            RasterOp::Fill { a, b, color } => {
                let mut out = img.clone();
                if let Some(r) = rect(*a, *b) {
                    fill(&mut out, r, *color);
                }
                out
            }
            RasterOp::Pixelate { a, b, block } => {
                let mut out = img.clone();
                if let Some(r) = rect(*a, *b) {
                    pixelate(&mut out, r, (block * scale).round().max(2.0) as u32);
                }
                out
            }
            RasterOp::Blur { a, b, radius } => {
                let mut out = img.clone();
                if let Some(r) = rect(*a, *b) {
                    blur(&mut out, r, (radius * scale).round().max(1.0) as u32);
                }
                out
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EditDoc {
    /// Full-resolution size of the source (oriented).
    pub src_w: u32,
    pub src_h: u32,
    pub ops: Vec<RasterOp>,
    pub adjust: ColorAdjust,
    pub objects: Vec<Object>,
}

impl EditDoc {
    pub fn new(src_w: u32, src_h: u32) -> Self {
        Self {
            src_w,
            src_h,
            ops: Vec::new(),
            adjust: ColorAdjust::default(),
            objects: Vec::new(),
        }
    }

    pub fn is_unchanged(&self) -> bool {
        self.ops.is_empty() && self.adjust.is_neutral() && self.objects.is_empty()
    }

    /// Current full-resolution size.
    pub fn size(&self) -> (f32, f32) {
        let mut s = (self.src_w as f32, self.src_h as f32);
        for op in &self.ops {
            s = op.out_size(s.0, s.1);
        }
        s
    }

    /// Adds a raster operation; drawn objects move along with the geometry.
    pub fn push_op(&mut self, op: RasterOp) {
        let (w, h) = self.size();
        let k = op.size_scale(w, h);
        for o in &mut self.objects {
            o.map(&|p| op.map_point(p, w, h), k);
        }
        self.ops.push(op);
    }

    /// Raster operations only, on `src` (which may be a reduced copy of the source).
    pub fn render_base(&self, src: &Rgba) -> Rgba {
        let scale = src.width as f32 / self.src_w.max(1) as f32;
        let mut img = src.clone();
        for op in &self.ops {
            img = op.apply(&img, scale);
        }
        img
    }

    /// Colour corrections over a base image.
    pub fn render_adjusted(&self, base: &Rgba) -> Rgba {
        self.adjust.apply(base)
    }

    /// The finished image: operations, corrections and rasterised objects.
    pub fn render(&self, src: &Rgba) -> Rgba {
        let scale = src.width as f32 / self.src_w.max(1) as f32;
        let mut img = self.render_adjusted(&self.render_base(src));
        for o in &self.objects {
            draw(&mut img, o, scale);
        }
        img
    }
}

/// Undo / redo of whole document states (they are small: no pixels).
#[derive(Clone, Debug)]
pub struct History {
    undo: Vec<EditDoc>,
    redo: Vec<EditDoc>,
    limit: usize,
}

impl History {
    pub fn new(limit: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            limit: limit.max(1),
        }
    }

    /// Records the state before a change.
    pub fn record(&mut self, before: &EditDoc) {
        self.undo.push(before.clone());
        if self.undo.len() > self.limit {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn undo(&mut self, current: &mut EditDoc) -> bool {
        match self.undo.pop() {
            Some(prev) => {
                self.redo.push(std::mem::replace(current, prev));
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self, current: &mut EditDoc) -> bool {
        match self.redo.pop() {
            Some(next) => {
                self.undo.push(std::mem::replace(current, next));
                true
            }
            None => false,
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::draw::Object;

    fn src() -> Rgba {
        let mut img = Rgba::new(40, 20);
        for y in 0..20 {
            for x in 0..40 {
                img.put(x, y, [(x * 6) as u8, (y * 12) as u8, 0, 255]);
            }
        }
        img
    }

    #[test]
    fn sizes_follow_geometry() {
        let mut d = EditDoc::new(40, 20);
        d.push_op(RasterOp::RotateCw);
        assert_eq!(d.size(), (20.0, 40.0));
        d.push_op(RasterOp::Crop {
            x: 2.0,
            y: 4.0,
            w: 10.0,
            h: 30.0,
        });
        assert_eq!(d.size(), (10.0, 30.0));
        let out = d.render(&src());
        assert_eq!((out.width, out.height), (10, 30));
    }

    #[test]
    fn preview_and_full_render_agree() {
        let mut d = EditDoc::new(40, 20);
        d.push_op(RasterOp::Crop {
            x: 10.0,
            y: 0.0,
            w: 20.0,
            h: 20.0,
        });
        d.push_op(RasterOp::FlipH);
        let full = d.render(&src());
        let small_src = crate::resize::resize_rgba(&src(), 20, 10, ResizeQuality::Best).unwrap();
        let small = d.render(&small_src);
        assert_eq!((small.width, small.height), (full.width / 2, full.height / 2));
    }

    #[test]
    fn objects_move_with_geometry() {
        let mut d = EditDoc::new(40, 20);
        d.objects.push(Object::Line {
            a: (1.0, 2.0),
            b: (3.0, 4.0),
            color: [255; 4],
            width: 2.0,
        });
        d.push_op(RasterOp::RotateCw);
        d.push_op(RasterOp::Resize { w: 40, h: 80 });
        match &d.objects[0] {
            Object::Line { a, b, width, .. } => {
                assert_eq!(*a, (36.0, 2.0));
                assert_eq!(*b, (32.0, 6.0));
                assert_eq!(*width, 4.0);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn undo_redo() {
        let mut h = History::new(2);
        let mut d = EditDoc::new(10, 10);
        for i in 0..3 {
            h.record(&d);
            d.adjust.brightness = i as f32 + 1.0;
        }
        assert!(h.undo(&mut d));
        assert_eq!(d.adjust.brightness, 2.0);
        assert!(h.undo(&mut d));
        assert!(!h.undo(&mut d), "limited to 2 steps");
        assert!(h.redo(&mut d));
        assert_eq!(d.adjust.brightness, 2.0);
        h.record(&d);
        assert!(!h.can_redo());
    }
}
