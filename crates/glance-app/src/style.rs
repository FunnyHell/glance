//! Visual style.

use eframe::egui::{self, Color32, Visuals};
use glance_core::settings::Settings;

pub fn apply(ctx: &egui::Context, settings: &Settings) {
    let mut visuals = if settings.general.dark_theme {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    if settings.general.dark_theme {
        visuals.panel_fill = Color32::from_rgb(28, 28, 31);
        visuals.window_fill = Color32::from_rgb(34, 34, 38);
        visuals.extreme_bg_color = Color32::from_rgb(18, 18, 20);
    }
    visuals.selection.bg_fill = Color32::from_rgb(52, 110, 200);
    ctx.set_visuals(visuals);
    ctx.options_mut(|o| {
        // Ctrl +/- belongs to our bindings, not to UI scaling.
        o.zoom_with_keyboard = false;
        // One wheel notch moves most of a thumbnail row.
        o.input_options.line_scroll_speed = 120.0;
    });
    ctx.global_style_mut(|s| {
        s.spacing.button_padding = egui::vec2(8.0, 4.0);
        s.interaction.tooltip_delay = 0.4;
        // A solid, easy to grab scroll bar.
        let mut scroll = egui::style::ScrollStyle::solid();
        scroll.bar_width = 12.0;
        scroll.handle_min_length = 32.0;
        s.spacing.scroll = scroll;
    });
}
