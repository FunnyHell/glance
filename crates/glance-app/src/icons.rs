//! Icon glyphs. Every glyph here is checked by a test to exist in the bundled fonts.

pub const BACK: &str = "⏴";
pub const FULLSCREEN: &str = "⛶";
pub const INFO: &str = "ℹ";
pub const TRASH: &str = "🗑";
pub const ROTATE_CW: &str = "⟳";
pub const ROTATE_CCW: &str = "⟲";
pub const FIT: &str = "🗖";
pub const PLAY: &str = "▶";
pub const PAUSE: &str = "⏸";
pub const WARNING: &str = "⚠";
pub const FOLDER: &str = "🗀";
pub const STAR: &str = "★";
pub const HEART: &str = "♥";
pub const SEARCH: &str = "🔍";
pub const REFRESH: &str = "🔄";
pub const PLUS: &str = "➕";
pub const CLOSE: &str = "✖";
pub const UP: &str = "⏶";
pub const DOWN: &str = "⏷";
pub const COMPARE: &str = "◑";
pub const SWAP: &str = "↔";
pub const LEFT: &str = "◀";
pub const DOT: &str = "⏺";
pub const KEYBOARD: &str = "⌨";
pub const TAG: &str = "🏷";
pub const SETTINGS: &str = "⚙";
pub const UNDO: &str = "⟲";
pub const REDO: &str = "⟳";
pub const SAVE: &str = "💾";
pub const COPY: &str = "📋";
pub const EDIT: &str = "✏";
pub const FLIP_H: &str = "↔";
pub const FLIP_V: &str = "↕";

#[cfg(test)]
pub const ALL: &[&str] = &[
    SETTINGS, UNDO, REDO, SAVE, COPY, EDIT, FLIP_H, FLIP_V, DOT, KEYBOARD, TAG, COMPARE, SWAP, LEFT, FOLDER, STAR,
    HEART, SEARCH, REFRESH, PLUS, CLOSE, UP, DOWN, BACK, FULLSCREEN, INFO, TRASH, ROTATE_CW, ROTATE_CCW, FIT, PLAY,
    PAUSE, WARNING,
];

#[cfg(test)]
mod tests {
    use eframe::egui::{self, FontId};

    #[test]
    fn all_icons_and_cyrillic_have_glyphs() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        // Replacement glyph: what a missing character is drawn with.
        let replacement = ctx.fonts_mut(|f| f.glyph_width(&FontId::proportional(14.0), '\u{E0FF}'));
        let missing: Vec<&str> = ctx.fonts_mut(|f| {
            super::ALL
                .iter()
                .copied()
                .filter(|s| {
                    s.chars().any(|c| {
                        let w = f.glyph_width(&FontId::proportional(14.0), c);
                        w <= 0.0 || (w == replacement && !f.has_glyph(&FontId::proportional(14.0), c))
                    })
                })
                .collect()
        });
        assert!(missing.is_empty(), "missing glyphs: {missing:?}");
        let cyr = ctx.fonts_mut(|f| {
            f.has_glyphs(
                &FontId::proportional(14.0),
                "Съешь же ещё этих мягких французских булок ЁЁ",
            )
        });
        assert!(cyr);
    }
}
