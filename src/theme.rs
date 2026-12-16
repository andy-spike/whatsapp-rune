use std::sync::OnceLock;

use rune::{Anim, Color, Spring, oklch, oklcha, tok};
use rune_kit::{Kit, PaletteFocus, PaletteSeed};

use crate::domain::ThemePreference;

#[derive(Clone)]
pub struct WhatsAppTheme {
    pub dark: bool,
    pub tok: tok::Theme,
    pub kit: Kit,

    pub accent: Color,
    pub on_accent: Color,
    pub sidebar: Color,
    pub header: Color,
    pub chat_bg: Color,
    pub row_selected: Color,
    pub bubble_incoming: Color,
    pub bubble_outgoing: Color,
    pub bubble_border: Color,
    pub bubble_meta: Color,
    pub read_tick: Color,
    pub link: Color,
    pub selection: Color,
    pub toggle_off: Color,
    pub toggle_knob: Color,
    pub separator: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub warning: Color,
    pub danger: Color,
}

impl WhatsAppTheme {
    pub fn new(dark: bool) -> Self {
        let pick = |d: Color, l: Color| if dark { d } else { l };

        let bg = pick(oklch(0.185, 0.012, 235.0), oklch(0.975, 0.004, 100.0));
        let fg = pick(oklch(0.945, 0.006, 220.0), oklch(0.235, 0.015, 235.0));
        let accent = pick(oklch(0.74, 0.16, 154.0), oklch(0.55, 0.14, 156.0));
        let on_accent = pick(oklch(0.19, 0.03, 160.0), oklch(0.99, 0.0, 0.0));
        let panel = pick(oklch(0.225, 0.014, 235.0), oklch(0.995, 0.001, 100.0));
        let separator = pick(oklcha(1.0, 0.0, 0.0, 0.07), oklcha(0.2, 0.02, 235.0, 0.10));
        let text_secondary = pick(oklch(0.72, 0.016, 225.0), oklch(0.50, 0.016, 230.0));

        let kit_fg = pick(fg, oklch(0.235, 0.003, 235.0));
        let seed = PaletteSeed { bg, fg: kit_fg, accent };
        let mut kit = Kit::from_palette_focus(seed, PaletteFocus::Accent);
        kit.c.submit_fg = on_accent;
        kit.c.submit_icon = on_accent;
        kit.c.knob_on = pick(kit.c.knob_on, on_accent);
        kit.c.scrim = pick(oklcha(0.08, 0.01, 235.0, 0.55), oklcha(0.2, 0.01, 235.0, 0.28));
        kit.motion.control = Spring::NONE;
        kit.motion.overlay = Spring::NONE;
        kit.motion.disclosure = Spring::NONE;
        kit.motion.hover = Some((Anim::INSTANT, Anim::INSTANT));
        kit.motion.press = Some((Anim::INSTANT, Anim::INSTANT));

        let mut tok = tok::theme(dark);
        tok.bg = bg;
        tok.card = panel;
        tok.card_border = separator;
        tok.text = fg;
        tok.text_secondary = text_secondary;
        tok.separator = separator;

        Self {
            dark,
            tok,
            accent,
            on_accent,
            sidebar: panel,
            header: panel,
            chat_bg: bg,
            row_selected: pick(oklch(0.285, 0.018, 232.0), oklch(0.935, 0.008, 160.0)),
            bubble_incoming: pick(oklch(0.265, 0.014, 235.0), oklch(0.997, 0.0, 0.0)),
            bubble_outgoing: pick(oklch(0.34, 0.060, 163.0), oklch(0.925, 0.055, 148.0)),
            bubble_border: pick(oklcha(1.0, 0.0, 0.0, 0.05), oklcha(0.2, 0.02, 235.0, 0.08)),
            bubble_meta: pick(oklch(0.76, 0.020, 200.0), oklch(0.48, 0.025, 190.0)),
            read_tick: pick(oklch(0.76, 0.13, 232.0), oklch(0.60, 0.14, 238.0)),
            link: pick(oklch(0.78, 0.11, 235.0), oklch(0.50, 0.14, 245.0)),
            selection: pick(oklcha(0.62, 0.13, 240.0, 0.50), oklcha(0.72, 0.12, 240.0, 0.38)),
            toggle_off: pick(oklch(0.40, 0.012, 235.0), oklch(0.80, 0.008, 235.0)),
            toggle_knob: pick(oklch(0.93, 0.004, 235.0), oklch(1.0, 0.0, 0.0)),
            separator,
            text: fg,
            text_secondary,
            warning: pick(oklch(0.80, 0.14, 82.0), oklch(0.62, 0.13, 70.0)),
            danger: pick(oklch(0.70, 0.17, 25.0), oklch(0.55, 0.20, 27.0)),
            kit,
        }
    }

    pub fn cached(dark: bool) -> &'static Self {
        static DARK: OnceLock<WhatsAppTheme> = OnceLock::new();
        static LIGHT: OnceLock<WhatsAppTheme> = OnceLock::new();
        if dark {
            DARK.get_or_init(|| Self::new(true))
        } else {
            LIGHT.get_or_init(|| Self::new(false))
        }
    }

    pub fn resolve(preference: ThemePreference, system_dark: bool) -> &'static Self {
        Self::cached(match preference {
            ThemePreference::System => system_dark,
            ThemePreference::Light => false,
            ThemePreference::Dark => true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Color, b: Color) -> f32 {
        let (a, b) = (a.luminance(), b.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn text_is_legible_in_both_appearances() {
        for dark in [true, false] {
            let t = WhatsAppTheme::new(dark);
            assert_eq!(t.kit.dark, dark);
            for surface in [
                t.chat_bg,
                t.sidebar,
                t.row_selected,
                t.bubble_incoming,
                t.bubble_outgoing,
            ] {
                assert!(contrast(t.text, surface) >= 7.0, "text, dark={dark}");
                assert!(
                    contrast(t.text_secondary, surface) >= 4.0,
                    "secondary, dark={dark}"
                );
            }
            for bubble in [t.bubble_incoming, t.bubble_outgoing] {
                assert!(contrast(t.bubble_meta, bubble) >= 4.5, "meta, dark={dark}");
                assert!(contrast(t.link, bubble) >= 4.5, "link, dark={dark}");
            }
            assert!(
                contrast(t.on_accent, t.accent) >= 4.0,
                "on accent, dark={dark}"
            );
        }
    }
}
