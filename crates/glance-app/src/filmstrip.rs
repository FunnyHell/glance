//! The horizontal strip of folder thumbnails under the viewer. Only visible cells are drawn.

use crate::cache::ThumbCache;
use crate::loader::{JobKey, JobKind, Loader, prio};
use eframe::egui::{self, Color32, CornerRadius, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use glance_core::folder::FileEntry;
use std::path::PathBuf;

pub const STRIP_HEIGHT: f32 = 86.0;
const CELL: f32 = 76.0;
const GAP: f32 = 4.0;
/// Physical thumbnail size requested for the strip.
pub const STRIP_THUMB_PX: u32 = 160;

pub struct Filmstrip {
    /// Scroll so the current item is centered on the next frame.
    pub scroll_to_current: bool,
    /// Paths visible in the last frame (plus a margin); used to cancel stale thumbnail jobs.
    pub visible: Vec<PathBuf>,
}

impl Default for Filmstrip {
    fn default() -> Self {
        Self {
            scroll_to_current: true,
            visible: Vec::new(),
        }
    }
}

impl Filmstrip {
    /// Draws the strip; returns the index that was clicked.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        files: &[FileEntry],
        current: usize,
        thumbs: &mut ThumbCache,
        loader: &Loader,
        thumb_px: u32,
    ) -> Option<usize> {
        let mut clicked = None;
        let n = files.len();
        let step = CELL + GAP;
        let content_w = n as f32 * step;
        let mut area = egui::ScrollArea::horizontal()
            .id_salt("filmstrip")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        if self.scroll_to_current {
            let avail = ui.available_width();
            let target = (current as f32 * step + CELL / 2.0 - avail / 2.0).clamp(0.0, (content_w - avail).max(0.0));
            area = area.horizontal_scroll_offset(target);
            self.scroll_to_current = false;
        }
        self.visible.clear();
        area.show_viewport(ui, |ui, viewport| {
            ui.set_min_size(vec2(content_w, STRIP_HEIGHT - 8.0));
            let origin = ui.min_rect().min;
            let first = ((viewport.min.x / step).floor().max(0.0)) as usize;
            let last = (((viewport.max.x / step).ceil()) as usize).min(n);
            // Prefetch a screen's worth on each side at lower priority.
            let margin = last.saturating_sub(first).max(4);
            let lo = first.saturating_sub(margin);
            for (i, file) in files.iter().enumerate().take((last + margin).min(n)).skip(lo) {
                let path = &file.path;
                self.visible.push(path.clone());
                if thumbs.peek(path).is_none() && thumbs.failure(path).is_none() {
                    let p = if (first..last).contains(&i) {
                        prio::THUMB_VISIBLE
                    } else {
                        prio::THUMB_PREFETCH
                    };
                    loader.request(
                        JobKey {
                            path: path.clone(),
                            kind: JobKind::Thumb { size: thumb_px },
                        },
                        p,
                    );
                }
            }
            for (i, file) in files.iter().enumerate().take(last).skip(first) {
                let x = origin.x + i as f32 * step;
                let cell = Rect::from_min_size(pos2(x, origin.y + 2.0), vec2(CELL, CELL));
                let resp = ui.interact(cell, ui.id().with(("strip", i)), Sense::click());
                let painter = ui.painter();
                painter.rect_filled(cell, CornerRadius::same(3), Color32::from_gray(30));
                if let Some(t) = thumbs.get(&file.path) {
                    let size = t.tex.size_vec2();
                    let scale = (CELL - 6.0) / size.x.max(size.y);
                    let r = Rect::from_center_size(cell.center(), size * scale);
                    let fade = t.fade();
                    if fade < 1.0 {
                        ui.ctx().request_repaint();
                    }
                    painter.image(
                        t.tex.id(),
                        r,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::from_white_alpha((fade * 255.0) as u8),
                    );
                } else if thumbs.failure(&file.path).is_some() {
                    painter.text(
                        cell.center(),
                        egui::Align2::CENTER_CENTER,
                        crate::icons::WARNING,
                        egui::FontId::proportional(18.0),
                        Color32::from_rgb(200, 120, 60),
                    );
                }
                if i == current {
                    painter.rect_stroke(
                        cell,
                        CornerRadius::same(3),
                        Stroke::new(2.0, crate::style::accent().lerp_to_gamma(Color32::WHITE, 0.2)),
                        StrokeKind::Inside,
                    );
                } else if resp.hovered() {
                    painter.rect_stroke(
                        cell,
                        CornerRadius::same(3),
                        Stroke::new(1.0, Color32::from_gray(140)),
                        StrokeKind::Inside,
                    );
                }
                if resp.clicked() {
                    clicked = Some(i);
                }
                resp.on_hover_text(file.name_lossy());
            }
        });
        clicked
    }
}
