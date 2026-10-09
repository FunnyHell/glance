//! Zoom and pan of one image inside a viewport. Pure math, no egui state.
//!
//! Coordinates:
//! * *image space* — full-resolution pixels of the image as stored (after EXIF orientation),
//! * *rotated space* — image space turned by the user's quarter rotation,
//! * *screen space* — egui points.
//!
//! `zoom` is screen points per image pixel.

use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};

/// Smallest and largest zoom relative to 100%.
pub const MIN_ZOOM: f32 = 0.01;
pub const MAX_ZOOM: f32 = 64.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewState {
    /// Screen points per image pixel.
    pub zoom: f32,
    /// Point of rotated space shown at the viewport center.
    pub center: Pos2,
    /// True while the view follows "fit to window".
    pub fit: bool,
    /// Quarter turns clockwise (0..=3).
    pub quarters: u8,
    anim: Option<ZoomAnim>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ZoomAnim {
    from: f32,
    to: f32,
    /// Rotated-space point that stays under `anchor_offset`.
    anchor: Pos2,
    /// Anchor position relative to the viewport center, in points.
    anchor_offset: Vec2,
    start: f64,
    duration: f64,
    end_fit: bool,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            center: Pos2::ZERO,
            fit: true,
            quarters: 0,
            anim: None,
        }
    }
}

/// Size of the image in rotated space.
pub fn rotated_size(size: Vec2, quarters: u8) -> Vec2 {
    if quarters % 2 == 1 { vec2(size.y, size.x) } else { size }
}

/// Zoom that fits `size` into `view`, never enlarging past `max_upscale`.
pub fn fit_zoom(size: Vec2, view: Vec2, max_upscale: f32) -> f32 {
    if size.x <= 0.0 || size.y <= 0.0 || view.x <= 0.0 || view.y <= 0.0 {
        return 1.0;
    }
    (view.x / size.x).min(view.y / size.y).min(max_upscale)
}

/// Image space → rotated space.
pub fn rotate_point(p: Pos2, size: Vec2, quarters: u8) -> Pos2 {
    match quarters % 4 {
        1 => pos2(size.y - p.y, p.x),
        2 => pos2(size.x - p.x, size.y - p.y),
        3 => pos2(p.y, size.x - p.x),
        _ => p,
    }
}

fn ease_out(t: f64) -> f64 {
    1.0 - (1.0 - t).powi(3)
}

impl ViewState {
    /// Resets to fit for a new image.
    pub fn reset(&mut self, quarters: u8) {
        *self = ViewState {
            quarters,
            ..Default::default()
        };
    }

    pub fn is_animating(&self) -> bool {
        self.anim.is_some()
    }

    /// Advances an animation and applies "fit" so the view is consistent for this frame.
    /// `image` is the unrotated image size.
    pub fn update(&mut self, image: Vec2, viewport: Rect, now: f64) {
        let rsize = rotated_size(image, self.quarters);
        if let Some(a) = self.anim {
            let t = ((now - a.start) / a.duration).clamp(0.0, 1.0);
            let k = ease_out(t) as f32;
            // Geometric interpolation feels linear to the eye.
            let z = a.from * (a.to / a.from).powf(k);
            self.zoom = z;
            self.center = a.anchor - a.anchor_offset / z;
            if t >= 1.0 {
                self.anim = None;
                self.fit = a.end_fit;
            }
        }
        if self.fit && self.anim.is_none() {
            self.zoom = fit_zoom(rsize, viewport.size(), 1.0);
            self.center = (rsize / 2.0).to_pos2();
        }
        self.clamp(rsize, viewport.size());
    }

    /// Keeps the image on screen: centered on an axis where it is smaller than the view,
    /// edges not beyond the view where it is larger.
    fn clamp(&mut self, rsize: Vec2, view: Vec2) {
        let half = view / (2.0 * self.zoom);
        for axis in 0..2 {
            let (size, h) = (rsize[axis], half[axis]);
            let c = &mut self.center[axis];
            if size <= 2.0 * h {
                *c = size / 2.0;
            } else {
                *c = c.clamp(h, size - h);
            }
        }
    }

    /// Rotated space → screen.
    pub fn rot_to_screen(&self, p: Pos2, viewport: Rect) -> Pos2 {
        viewport.center() + (p - self.center) * self.zoom
    }

    /// Screen → rotated space.
    pub fn screen_to_rot(&self, p: Pos2, viewport: Rect) -> Pos2 {
        self.center + (p - viewport.center()) / self.zoom
    }

    /// Screen rectangle covered by the image.
    pub fn image_rect(&self, image: Vec2, viewport: Rect) -> Rect {
        let rsize = rotated_size(image, self.quarters);
        Rect::from_min_max(
            self.rot_to_screen(Pos2::ZERO, viewport),
            self.rot_to_screen(rsize.to_pos2(), viewport),
        )
    }

    /// Image space → screen (for painting tiles).
    pub fn image_to_screen(&self, p: Pos2, image: Vec2, viewport: Rect) -> Pos2 {
        self.rot_to_screen(rotate_point(p, image, self.quarters), viewport)
    }

    /// Zooms by `factor` keeping the rotated-space point under `anchor` (screen) fixed.
    pub fn zoom_by(&mut self, factor: f32, anchor: Pos2, viewport: Rect, now: f64, animate: bool) {
        let base = self.anim.map(|a| a.to).unwrap_or(self.zoom);
        let target = (base * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.zoom_to(target, anchor, viewport, now, animate, false);
    }

    /// Zooms to an absolute value keeping the point under `anchor` fixed.
    pub fn zoom_to(&mut self, target: f32, anchor: Pos2, viewport: Rect, now: f64, animate: bool, end_fit: bool) {
        let target = target.clamp(MIN_ZOOM, MAX_ZOOM);
        let anchor_img = self.screen_to_rot(anchor, viewport);
        let offset = anchor - viewport.center();
        self.fit = false;
        if animate {
            self.anim = Some(ZoomAnim {
                from: self.zoom,
                to: target,
                anchor: anchor_img,
                anchor_offset: offset,
                start: now,
                duration: 0.12,
                end_fit,
            });
        } else {
            self.anim = None;
            self.zoom = target;
            self.center = anchor_img - offset / target;
            self.fit = end_fit;
        }
    }

    /// Animated return to "fit".
    pub fn zoom_to_fit(&mut self, image: Vec2, viewport: Rect, now: f64, animate: bool) {
        let rsize = rotated_size(image, self.quarters);
        let target = fit_zoom(rsize, viewport.size(), 1.0);
        if !animate {
            self.anim = None;
            self.fit = true;
            return;
        }
        // Anchor the image center at the viewport center.
        let from_center = self.rot_to_screen((rsize / 2.0).to_pos2(), viewport);
        self.anim = Some(ZoomAnim {
            from: self.zoom,
            to: target,
            anchor: (rsize / 2.0).to_pos2(),
            anchor_offset: Vec2::ZERO,
            start: now,
            duration: 0.12,
            end_fit: true,
        });
        // Start from where the image is now, so there is no jump.
        self.center = (rsize / 2.0).to_pos2() - (from_center - viewport.center()) / self.zoom;
    }

    /// True if the picture is larger than the viewport on some axis.
    pub fn can_pan(&self, image: Vec2, viewport: Rect) -> bool {
        let shown = rotated_size(image, self.quarters) * self.zoom;
        shown.x > viewport.width() + 0.5 || shown.y > viewport.height() + 0.5
    }

    /// Pans by a screen delta. Does nothing on axes where the image fits.
    pub fn pan(&mut self, delta: Vec2, image: Vec2, viewport: Rect) {
        let rsize = rotated_size(image, self.quarters);
        let shown = rsize * self.zoom;
        if shown.x <= viewport.width() + 0.5 && shown.y <= viewport.height() + 0.5 {
            return;
        }
        self.anim = None;
        self.fit = false;
        self.center -= delta / self.zoom;
        self.clamp(rsize, viewport.size());
    }

    /// Relative state for synchronising several views (compare mode): zoom relative to fit
    /// and the center as a fraction of the image size. Different resolutions then show the
    /// same content.
    pub fn relative(&self, image: Vec2, viewport: Rect) -> (f32, Vec2) {
        let rsize = rotated_size(image, self.quarters);
        let fit = fit_zoom(rsize, viewport.size(), 1.0);
        (
            self.zoom / fit,
            vec2(self.center.x / rsize.x.max(1.0), self.center.y / rsize.y.max(1.0)),
        )
    }

    /// Applies a relative state from another view.
    pub fn set_relative(&mut self, rel_zoom: f32, rel_center: Vec2, fit: bool, image: Vec2, viewport: Rect) {
        let rsize = rotated_size(image, self.quarters);
        let fitz = fit_zoom(rsize, viewport.size(), 1.0);
        self.anim = None;
        self.fit = fit;
        self.zoom = (rel_zoom * fitz).clamp(MIN_ZOOM, MAX_ZOOM);
        self.center = pos2(rel_center.x * rsize.x, rel_center.y * rsize.y);
        self.clamp(rsize, viewport.size());
    }

    /// Rotates by quarter turns, keeping fit mode.
    pub fn rotate(&mut self, cw: bool) {
        self.quarters = if cw {
            (self.quarters + 1) % 4
        } else {
            (self.quarters + 3) % 4
        };
        self.anim = None;
        self.fit = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vp() -> Rect {
        Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 500.0))
    }

    #[test]
    fn fit_never_upscales() {
        assert_eq!(fit_zoom(vec2(2000.0, 1000.0), vec2(1000.0, 500.0), 1.0), 0.5);
        assert_eq!(fit_zoom(vec2(100.0, 100.0), vec2(1000.0, 500.0), 1.0), 1.0);
    }

    #[test]
    fn rotation_roundtrip() {
        let size = vec2(400.0, 300.0);
        let p = pos2(10.0, 20.0);
        assert_eq!(rotate_point(rotate_point(p, size, 2), size, 2), p);
        assert_eq!(rotate_point(pos2(0.0, 0.0), size, 1), pos2(300.0, 0.0));
    }

    #[test]
    fn zoom_keeps_anchor_fixed() {
        let img = vec2(4000.0, 2000.0);
        let mut v = ViewState::default();
        v.update(img, vp(), 0.0);
        assert!(v.fit);
        let anchor = pos2(700.0, 300.0);
        let before = v.screen_to_rot(anchor, vp());
        v.zoom_by(2.0, anchor, vp(), 0.0, false);
        v.update(img, vp(), 0.0);
        let after = v.screen_to_rot(anchor, vp());
        assert!((before - after).length() < 0.01, "{before:?} {after:?}");
        assert!(!v.fit);
    }

    #[test]
    fn animation_reaches_target() {
        let img = vec2(4000.0, 2000.0);
        let mut v = ViewState::default();
        v.update(img, vp(), 0.0);
        v.zoom_by(4.0, vp().center(), vp(), 0.0, true);
        v.update(img, vp(), 0.05);
        assert!(v.is_animating());
        v.update(img, vp(), 1.0);
        assert!(!v.is_animating());
        assert!((v.zoom - 1.0).abs() < 1e-4);
    }

    #[test]
    fn relative_sync_matches_content() {
        let a = vec2(4000.0, 2000.0);
        let b = vec2(2000.0, 1000.0);
        let mut va = ViewState::default();
        va.update(a, vp(), 0.0);
        va.zoom_by(3.0, pos2(800.0, 100.0), vp(), 0.0, false);
        va.update(a, vp(), 0.0);
        let (rz, rc) = va.relative(a, vp());
        let mut vb = ViewState::default();
        vb.update(b, vp(), 0.0);
        vb.set_relative(rz, rc, false, b, vp());
        // Same relative content under the same screen point.
        let pa = va.screen_to_rot(pos2(600.0, 250.0), vp());
        let pb = vb.screen_to_rot(pos2(600.0, 250.0), vp());
        assert!((pa.x / a.x - pb.x / b.x).abs() < 1e-3);
        assert!((pa.y / a.y - pb.y / b.y).abs() < 1e-3);
    }

    #[test]
    fn small_image_cannot_be_panned() {
        let img = vec2(200.0, 100.0);
        let mut v = ViewState::default();
        v.update(img, vp(), 0.0);
        let c = v.center;
        v.pan(vec2(50.0, 50.0), img, vp());
        assert_eq!(v.center, c);
        assert!(v.fit);
    }

    #[test]
    fn pan_is_clamped_to_edges() {
        let img = vec2(4000.0, 2000.0);
        let mut v = ViewState::default();
        v.update(img, vp(), 0.0);
        v.zoom_to(1.0, vp().center(), vp(), 0.0, false, false);
        v.pan(vec2(1.0e6, 0.0), img, vp());
        // Left edge of the image is at the left edge of the viewport.
        assert!((v.image_rect(img, vp()).left() - 0.0).abs() < 0.01);
    }
}
