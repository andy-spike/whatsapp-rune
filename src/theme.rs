use std::sync::OnceLock;

use rune::{Anim, Color, Spring, TextStyle, oklch, oklcha, tok};
use rune_kit::{ControlSize, DialogMetrics, FocusRingMetrics, Kit, PaletteFocus, PaletteSeed};

use crate::domain::ThemePreference;

#[derive(Clone)]
pub struct WhatsAppTheme {
    pub dark: bool,
    pub increase_contrast: bool,
    pub tok: tok::Theme,
    pub kit: Kit,

    pub accent: Color,
    pub accent_ink: Color,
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
        Self::new_with_prefs(dark, false)
    }

    pub fn new_with_prefs(dark: bool, increase_contrast: bool) -> Self {
        let pick = |d: Color, l: Color| if dark { d } else { l };
        let hi = increase_contrast;

        let bg = pick(oklch(0.185, 0.012, 235.0), oklch(0.975, 0.004, 100.0));
        let fg = if hi {
            pick(oklch(0.985, 0.004, 220.0), oklch(0.16, 0.012, 235.0))
        } else {
            pick(oklch(0.945, 0.006, 220.0), oklch(0.235, 0.015, 235.0))
        };
        let accent = if hi {
            pick(oklch(0.86, 0.15, 154.0), oklch(0.38, 0.14, 156.0))
        } else {
            pick(oklch(0.74, 0.16, 154.0), oklch(0.47, 0.14, 156.0))
        };
        let accent_ink = if hi {
            accent
        } else {
            pick(accent, oklch(0.41, 0.13, 156.0))
        };
        let on_accent = if hi {
            pick(oklch(0.15, 0.03, 160.0), oklch(0.99, 0.0, 0.0))
        } else {
            pick(oklch(0.19, 0.03, 160.0), oklch(0.99, 0.0, 0.0))
        };
        let panel = pick(oklch(0.225, 0.014, 235.0), oklch(0.995, 0.001, 100.0));
        let separator = if hi {
            pick(oklcha(1.0, 0.0, 0.0, 0.24), oklcha(0.1, 0.02, 235.0, 0.26))
        } else {
            pick(oklcha(1.0, 0.0, 0.0, 0.07), oklcha(0.2, 0.02, 235.0, 0.10))
        };
        let text_secondary = if hi {
            pick(oklch(0.91, 0.010, 225.0), oklch(0.28, 0.014, 230.0))
        } else {
            pick(oklch(0.84, 0.012, 225.0), oklch(0.43, 0.016, 230.0))
        };
        let bubble_meta = if hi {
            pick(oklch(0.90, 0.010, 200.0), oklch(0.28, 0.016, 190.0))
        } else {
            pick(oklch(0.84, 0.014, 200.0), oklch(0.43, 0.022, 190.0))
        };
        let link = if hi {
            pick(oklch(0.88, 0.08, 235.0), oklch(0.36, 0.14, 245.0))
        } else {
            pick(oklch(0.84, 0.10, 235.0), oklch(0.47, 0.14, 245.0))
        };
        let warning = if hi {
            pick(oklch(0.84, 0.14, 82.0), oklch(0.40, 0.13, 70.0))
        } else {
            pick(oklch(0.76, 0.14, 82.0), oklch(0.49, 0.13, 70.0))
        };
        let danger = if hi {
            pick(oklch(0.90, 0.09, 25.0), oklch(0.40, 0.19, 27.0))
        } else {
            pick(oklch(0.84, 0.11, 25.0), oklch(0.49, 0.19, 27.0))
        };
        let read_tick = if hi {
            pick(oklch(0.86, 0.12, 232.0), oklch(0.45, 0.15, 238.0))
        } else {
            pick(oklch(0.76, 0.13, 232.0), oklch(0.60, 0.14, 238.0))
        };
        let selection = if hi {
            pick(
                oklcha(0.62, 0.13, 240.0, 0.65),
                oklcha(0.55, 0.14, 240.0, 0.45),
            )
        } else {
            pick(
                oklcha(0.62, 0.13, 240.0, 0.50),
                oklcha(0.72, 0.12, 240.0, 0.38),
            )
        };
        let toggle_off = if hi {
            pick(oklch(0.52, 0.012, 235.0), oklch(0.60, 0.012, 235.0))
        } else {
            pick(oklch(0.40, 0.012, 235.0), oklch(0.80, 0.008, 235.0))
        };
        let toggle_knob = if hi {
            pick(oklch(0.985, 0.004, 235.0), oklch(1.0, 0.0, 0.0))
        } else {
            pick(oklch(0.93, 0.004, 235.0), oklch(1.0, 0.0, 0.0))
        };
        let bubble_border = if hi {
            pick(oklcha(1.0, 0.0, 0.0, 0.18), oklcha(0.1, 0.02, 235.0, 0.20))
        } else {
            pick(oklcha(1.0, 0.0, 0.0, 0.05), oklcha(0.2, 0.02, 235.0, 0.08))
        };
        let row_selected = if hi {
            pick(oklch(0.32, 0.020, 232.0), oklch(0.90, 0.012, 160.0))
        } else {
            pick(oklch(0.285, 0.018, 232.0), oklch(0.935, 0.008, 160.0))
        };

        let kit_fg = if hi {
            fg
        } else {
            pick(fg, oklch(0.235, 0.003, 235.0))
        };
        let seed = PaletteSeed {
            bg,
            fg: kit_fg,
            accent,
        };
        let mut kit = Kit::from_palette_focus(seed, PaletteFocus::Accent);
        kit.c.bg_icon_button_contrast = accent;
        kit.c.submit_fg = on_accent;
        kit.c.submit_icon = on_accent;
        kit.c.knob_on = pick(kit.c.knob_on, on_accent);
        kit.c.scrim = if hi {
            pick(
                oklcha(0.08, 0.01, 235.0, 0.72),
                oklcha(0.2, 0.01, 235.0, 0.40),
            )
        } else {
            pick(
                oklcha(0.08, 0.01, 235.0, 0.55),
                oklcha(0.2, 0.01, 235.0, 0.28),
            )
        };
        let mut dialog = DialogMetrics::kit(&kit);
        dialog.close_button_size = Some(ControlSize::Regular);
        dialog.radius = 12.0;
        dialog.padding = 18.0;
        dialog.title = Some(TextStyle::new(16.0, 600.0).tracking(-0.15).lh(22.0));
        dialog.border_width = 1.0;
        dialog.border_color = Some(if hi {
            separator
        } else {
            pick(oklcha(1.0, 0.0, 0.0, 0.08), oklcha(0.2, 0.02, 235.0, 0.10))
        });
        kit.metrics.dialog = Some(dialog);
        kit.motion.control = Spring::NONE;
        kit.motion.overlay = Spring::NONE;
        kit.motion.disclosure = Spring::NONE;
        kit.motion.hover = Some((Anim::INSTANT, Anim::INSTANT));
        kit.motion.press = Some((Anim::INSTANT, Anim::INSTANT));
        if hi {
            kit.c.border_focus = accent;
            kit.metrics.focus_ring = Some(FocusRingMetrics {
                width: 3.0,
                offset: 2.0,
            });
            kit = kit.increased_contrast().legible_text();
        }

        let mut tok = tok::theme(dark);
        tok.bg = bg;
        tok.card = panel;
        tok.card_border = separator;
        tok.text = fg;
        tok.text_secondary = text_secondary;
        tok.separator = separator;

        Self {
            dark,
            increase_contrast,
            tok,
            accent,
            accent_ink,
            on_accent,
            sidebar: panel,
            header: panel,
            chat_bg: bg,
            row_selected,
            bubble_incoming: pick(oklch(0.265, 0.014, 235.0), oklch(0.997, 0.0, 0.0)),
            bubble_outgoing: pick(oklch(0.30, 0.060, 163.0), oklch(0.925, 0.055, 148.0)),
            bubble_border,
            bubble_meta,
            read_tick,
            link,
            selection,
            toggle_off,
            toggle_knob,
            separator,
            text: fg,
            text_secondary,
            warning,
            danger,
            kit,
        }
    }

    pub fn cached(dark: bool) -> &'static Self {
        Self::cached_with_prefs(dark, false)
    }

    pub fn cached_with_prefs(dark: bool, increase_contrast: bool) -> &'static Self {
        static DARK: OnceLock<WhatsAppTheme> = OnceLock::new();
        static LIGHT: OnceLock<WhatsAppTheme> = OnceLock::new();
        static DARK_HIGH: OnceLock<WhatsAppTheme> = OnceLock::new();
        static LIGHT_HIGH: OnceLock<WhatsAppTheme> = OnceLock::new();
        match (dark, increase_contrast) {
            (true, true) => DARK_HIGH.get_or_init(|| Self::new_with_prefs(true, true)),
            (false, true) => LIGHT_HIGH.get_or_init(|| Self::new_with_prefs(false, true)),
            (true, false) => DARK.get_or_init(|| Self::new_with_prefs(true, false)),
            (false, false) => LIGHT.get_or_init(|| Self::new_with_prefs(false, false)),
        }
    }

    pub fn resolve(preference: ThemePreference, system_dark: bool) -> &'static Self {
        Self::resolve_env(preference, system_dark, false)
    }

    pub fn resolve_env(
        preference: ThemePreference,
        system_dark: bool,
        increase_contrast: bool,
    ) -> &'static Self {
        Self::cached_with_prefs(
            match preference {
                ThemePreference::System => system_dark,
                ThemePreference::Light => false,
                ThemePreference::Dark => true,
            },
            increase_contrast,
        )
    }
}
