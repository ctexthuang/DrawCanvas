//! DrawCanvas palette mapped onto Ely's theme tokens.
//!
//! The React UI's `styles.css` colours are applied through `Theme::set_palette`
//! instead of editing Ely's own colours. Ely tokens that DrawCanvas does not
//! define (overlay, success, danger, charts, ...) stay as Ely ships them; a
//! complete visual match is a later design decision.

use ely_core::theme::{Mode, Palette};
use gpui::rgb;

/// Builds a palette whose key tokens match `src/renderer/styles.css`.
pub fn drawcanvas_palette(mode: Mode) -> Palette {
    let mut palette = match mode {
        Mode::Light => Palette::light(false),
        Mode::Dark => Palette::dark(false),
    };
    match mode {
        Mode::Light => {
            palette.bg = rgb(0xf4f5f6).into();
            palette.surface = rgb(0xffffff).into();
            palette.sunken = rgb(0xf7f8f8).into();
            palette.fg = rgb(0x17181b).into();
            palette.fg_muted = rgb(0x747981).into();
            palette.border = rgb(0xe4e6e8).into();
            palette.border_strong = rgb(0xd1d4d8).into();
            palette.accent = rgb(0xff5f77).into();
            palette.accent_hover = rgb(0xf24d66).into();
            palette.on_accent = rgb(0x121413).into();
            palette.focus = rgb(0xff5f77).into();
        }
        Mode::Dark => {
            palette.bg = rgb(0x1c1e21).into();
            palette.surface = rgb(0x26292d).into();
            palette.sunken = rgb(0x222529).into();
            palette.fg = rgb(0xeceeef).into();
            palette.fg_muted = rgb(0x979ca3).into();
            palette.border = rgb(0x383c41).into();
            palette.border_strong = rgb(0x45494f).into();
            palette.accent = rgb(0xff5f77).into();
            palette.accent_hover = rgb(0xff7a8e).into();
            palette.on_accent = rgb(0x121413).into();
            palette.focus = rgb(0xff5f77).into();
        }
    }
    palette
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_palette_uses_drawcanvas_tokens() {
        use gpui::Hsla;
        let palette = drawcanvas_palette(Mode::Dark);
        assert_eq!(palette.bg, Hsla::from(rgb(0x1c1e21)));
        assert_eq!(palette.surface, Hsla::from(rgb(0x26292d)));
        assert_eq!(palette.accent, Hsla::from(rgb(0xff5f77)));
    }
}

/// Fixed dark tokens for the infinite canvas stage.
///
/// The React canvas is always dark even when the rest of the app is light, so
/// these values are deliberately independent from `Theme::mode`. Only the
/// canvas/topbar/sidebar use them; app pages keep the Ely light palette.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasTokens {
    pub workspace: gpui::Hsla,
    pub topbar: gpui::Hsla,
    pub stage: gpui::Hsla,
    pub border: gpui::Hsla,
    pub fg: gpui::Hsla,
    pub fg_muted: gpui::Hsla,
    pub node_bg: gpui::Hsla,
    pub node_border: gpui::Hsla,
    pub connection: gpui::Hsla,
    pub grid_dot: gpui::Hsla,
    pub accent: gpui::Hsla,
}

pub fn canvas_tokens() -> CanvasTokens {
    CanvasTokens {
        workspace: rgb(0x15171a).into(),
        topbar: rgb(0x1d1f22).into(),
        stage: rgb(0x181a1d).into(),
        border: rgb(0x303338).into(),
        fg: rgb(0xdedfe2).into(),
        fg_muted: rgb(0x6f747b).into(),
        node_bg: rgb(0x24272b).into(),
        node_border: rgb(0x42464c).into(),
        connection: rgb(0x858c95).into(),
        grid_dot: rgb(0x3b3e43).into(),
        accent: rgb(0xff5f77).into(),
    }
}
