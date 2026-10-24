//! Visual style: themes, accent colour, interface scale and the "effects" switch.

use eframe::egui::{self, Color32, ThemePreference, Visuals};
use glance_core::settings::{Settings, Theme};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static EFFECTS: AtomicBool = AtomicBool::new(true);
static ACCENT: AtomicU32 = AtomicU32::new(0x0034_6EC8);

/// Fades, hover animations and similar eye candy are on (off in performance mode).
pub fn effects() -> bool {
    EFFECTS.load(Ordering::Relaxed)
}

/// The accent colour (selection, highlights).
pub fn accent() -> Color32 {
    let v = ACCENT.load(Ordering::Relaxed);
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// Panel, window and deepest background colours of a dark theme.
fn dark_palette(theme: Theme) -> (Color32, Color32, Color32) {
    match theme {
        Theme::Black => (
            Color32::from_rgb(8, 8, 8),
            Color32::from_rgb(18, 18, 18),
            Color32::BLACK,
        ),
        Theme::Graphite => (
            Color32::from_rgb(32, 36, 42),
            Color32::from_rgb(40, 45, 52),
            Color32::from_rgb(22, 25, 30),
        ),
        _ => (
            Color32::from_rgb(28, 28, 31),
            Color32::from_rgb(34, 34, 38),
            Color32::from_rgb(18, 18, 20),
        ),
    }
}

fn visuals(theme: Theme, accent: Color32) -> Visuals {
    let mut v = if theme == Theme::Light {
        Visuals::light()
    } else {
        let mut v = Visuals::dark();
        let (panel, window, extreme) = dark_palette(theme);
        v.panel_fill = panel;
        v.window_fill = window;
        v.extreme_bg_color = extreme;
        v.faint_bg_color = panel.gamma_multiply(1.15);
        v
    };
    v.selection.bg_fill = accent;
    v.selection.stroke.color = Color32::WHITE;
    v.hyperlink_color = accent.lerp_to_gamma(Color32::WHITE, 0.35);
    v.widgets.active.bg_fill = accent;
    v.widgets.active.weak_bg_fill = accent;
    v.widgets.hovered.bg_stroke.color = accent.lerp_to_gamma(Color32::WHITE, 0.25);
    v.slider_trailing_fill = true;
    v
}

/// The theme actually shown (resolves "as in the system").
pub fn effective_theme(ctx: &egui::Context, settings: &Settings) -> Theme {
    match settings.general.theme {
        Theme::System => match ctx.theme() {
            egui::Theme::Light => Theme::Light,
            egui::Theme::Dark => Theme::Dark,
        },
        t => t,
    }
}

/// Bright enough for dark text on top.
pub fn is_light(c: Color32) -> bool {
    (c.r() as u32 * 3 + c.g() as u32 * 6 + c.b() as u32) / 10 > 140
}

/// Gallery background: the user's colour or the theme's.
pub fn gallery_bg(ctx: &egui::Context, settings: &Settings) -> Color32 {
    match settings.gallery.background {
        Some(c) => rgb(c),
        None => theme_gallery_bg(ctx, settings),
    }
}

/// The theme's own gallery background.
pub fn theme_gallery_bg(ctx: &egui::Context, settings: &Settings) -> Color32 {
    match effective_theme(ctx, settings) {
        Theme::Light => Color32::from_rgb(242, 242, 245),
        Theme::Black => Color32::BLACK,
        Theme::Graphite => Color32::from_rgb(27, 30, 35),
        _ => Color32::from_rgb(24, 24, 26),
    }
}

pub fn apply(ctx: &egui::Context, settings: &Settings) {
    let g = &settings.general;
    let accent = rgb(g.accent);
    EFFECTS.store(g.effects(), Ordering::Relaxed);
    ACCENT.store(
        u32::from_be_bytes([0, g.accent[0], g.accent[1], g.accent[2]]),
        Ordering::Relaxed,
    );
    match g.theme {
        Theme::System => {
            ctx.set_visuals_of(egui::Theme::Dark, visuals(Theme::Dark, accent));
            ctx.set_visuals_of(egui::Theme::Light, visuals(Theme::Light, accent));
            ctx.set_theme(ThemePreference::System);
        }
        Theme::Light => {
            ctx.set_visuals_of(egui::Theme::Light, visuals(Theme::Light, accent));
            ctx.set_theme(ThemePreference::Light);
        }
        t => {
            ctx.set_visuals_of(egui::Theme::Dark, visuals(t, accent));
            ctx.set_theme(ThemePreference::Dark);
        }
    }
    ctx.set_zoom_factor(g.ui_scale);
    ctx.options_mut(|o| {
        // Ctrl +/- belongs to our bindings, not to UI scaling.
        o.zoom_with_keyboard = false;
        // One wheel notch moves most of a thumbnail row.
        o.input_options.line_scroll_speed = 120.0;
    });
    let smooth = g.smooth_scroll && !g.performance_mode;
    let effects = g.effects();
    ctx.all_styles_mut(|s| {
        s.spacing.button_padding = egui::vec2(8.0, 4.0);
        s.interaction.tooltip_delay = 0.4;
        // A solid, easy to grab scroll bar.
        let mut scroll = egui::style::ScrollStyle::solid();
        scroll.bar_width = 12.0;
        scroll.handle_min_length = 32.0;
        s.spacing.scroll = scroll;
        s.scroll_animation = if smooth {
            egui::style::ScrollAnimation::default()
        } else {
            egui::style::ScrollAnimation::none()
        };
        s.animation_time = if effects { 1.0 / 12.0 } else { 0.0 };
        if !effects {
            s.visuals.window_shadow = egui::epaint::Shadow::NONE;
            s.visuals.popup_shadow = egui::epaint::Shadow::NONE;
        }
    });
}

/// "Theme colour" or a custom colour.
pub fn bg_picker(ui: &mut egui::Ui, value: &mut Option<[u8; 3]>, theme: Color32) {
    let mut custom = value.is_some();
    if ui.checkbox(&mut custom, "свой цвет").changed() {
        *value = custom.then(|| [theme.r(), theme.g(), theme.b()]);
    }
    if let Some(c) = value {
        ui.color_edit_button_srgb(c);
    }
}
