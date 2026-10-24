//! Short notifications at the bottom of the window.

use eframe::egui::{self, Align2, Color32, FontId};
use std::time::{Duration, Instant};

const LIFETIME: Duration = Duration::from_millis(2600);

#[derive(Default)]
pub struct Toasts {
    items: Vec<(String, Instant)>,
}

impl Toasts {
    pub fn push(&mut self, text: impl Into<String>) {
        self.items.push((text.into(), Instant::now() + LIFETIME));
        if self.items.len() > 4 {
            self.items.remove(0);
        }
    }

    pub fn ui(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.items.retain(|(_, until)| *until > now);
        if self.items.is_empty() {
            return;
        }
        let screen = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("toasts")));
        let mut y = screen.bottom() - 110.0;
        for (text, until) in self.items.iter().rev() {
            // Fade in over the first 150 ms, out over the last 300 ms.
            let left = until.saturating_duration_since(now).as_secs_f32();
            let age = LIFETIME.as_secs_f32() - left;
            let a = if crate::style::effects() {
                (age / 0.15).min(left / 0.3).clamp(0.0, 1.0)
            } else {
                1.0
            };
            if a < 1.0 {
                ctx.request_repaint();
            }
            let galley = painter.layout_no_wrap(
                text.clone(),
                FontId::proportional(15.0),
                Color32::from_white_alpha((a * 255.0) as u8),
            );
            let rect = Align2::CENTER_CENTER
                .anchor_size(egui::pos2(screen.center().x, y), galley.size() + egui::vec2(28.0, 14.0));
            painter.rect_filled(
                rect,
                6.0,
                Color32::from_rgba_unmultiplied(30, 30, 34, (235.0 * a) as u8),
            );
            painter.galley(
                rect.min + egui::vec2(14.0, 7.0),
                galley,
                Color32::from_white_alpha((a * 255.0) as u8),
            );
            y -= rect.height() + 6.0;
        }
        if let Some(next) = self.items.iter().map(|(_, t)| *t).min() {
            ctx.request_repaint_after(next.saturating_duration_since(now));
        }
    }
}
