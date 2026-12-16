use std::path::Path;

use rune::tok::TextStyle;
use rune::{Color, Cursor, El, Icon, SurfaceFit, col, el, icon, oklch, row, text};
use rune_kit::Switch;

use crate::bridge::UiCommand;
use crate::domain::{ChatId, ChatKind, ChatSummary, full_avatar_path};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{PERSON_ICON, render_formatted_text};
use crate::ui::state::{AppUiState, LightboxState};
use crate::ui::typo;

const ROW_BODY: TextStyle = typo::UI;
const ROW_NOTE: TextStyle = typo::CAPTION;

pub(crate) fn fnv1a(seed: &str) -> u64 {
    seed.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0193)
    })
}

pub(crate) fn initials_of(title: &str) -> String {
    title
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

pub fn identity_color(t: &WhatsAppTheme, id: &str) -> Color {
    const HUES: [f32; 10] = [
        20.0, 48.0, 85.0, 140.0, 175.0, 205.0, 240.0, 275.0, 310.0, 340.0,
    ];
    let hue = HUES[(fnv1a(id) % HUES.len() as u64) as usize];
    if t.dark {
        oklch(0.78, 0.12, hue)
    } else {
        oklch(0.50, 0.15, hue)
    }
}

pub(crate) fn photo_avatar(
    s: &AppUiState,
    t: &WhatsAppTheme,
    id: &str,
    initials: &str,
    avatar_path: Option<&Path>,
    size: f32,
    scale: f32,
) -> El {
    let hue = (fnv1a(id) % 360) as f32;
    let (fill, ink) = if t.dark {
        (oklch(0.40, 0.08, hue), oklch(0.93, 0.03, hue))
    } else {
        (oklch(0.88, 0.06, hue), oklch(0.36, 0.09, hue))
    };
    let face = if initials.chars().any(char::is_alphabetic) {
        text(initials.chars().take(2).collect::<String>().to_uppercase())
            .font(TextStyle::new((size * 0.36).round(), 600.0))
            .color(ink)
    } else {
        icon(&PERSON_ICON, (size * 0.56).round()).color(ink)
    };
    let mut avatar = el()
        .size(size, size)
        .radius(size / 2.0)
        .clip_rounded(size / 2.0)
        .center()
        .fill(fill)
        .a11y_hidden()
        .child(face);
    if let (Some(cache), Some(path)) = (s.image_cache.as_ref(), avatar_path) {
        let image = cache.file_scaled(path, size, scale);
        s.pin_image(&image);
        if image.error().is_none() {
            avatar = avatar.child(
                el().absolute(0.0, 0.0)
                    .size(size, size)
                    .pixels_fit(image.pixels(), SurfaceFit::Fill),
            );
        }
    }
    avatar
}

pub(crate) fn previewable_avatar(
    avatar: El,
    chat: &ChatId,
    avatar_path: Option<&Path>,
    title: &str,
) -> El {
    let Some(preview) = avatar_path.filter(|p| p.is_file()) else {
        return avatar;
    };
    let (chat, preview, name) = (chat.clone(), preview.to_path_buf(), title.to_owned());
    avatar
        .role("button")
        .label("View profile photo")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut AppUiState| {
            let full = full_avatar_path(&preview);
            if !full.is_file() {
                s.dispatch(UiCommand::FetchFullAvatar { chat: chat.clone() });
            }
            s.open_lightbox(LightboxState {
                chat_id: chat.clone(),
                path: full,
                fallback: Some(preview.clone()),
                title: Some(name.clone()),
                subtitle: None,
                caption: None,
                natural: Some([640, 640]),
                preview: None,
            });
        })
}

pub(crate) fn chat_avatar(
    s: &AppUiState,
    chat: &ChatSummary,
    t: &WhatsAppTheme,
    size: f32,
    scale: f32,
) -> El {
    let fallback = if chat.initials.trim().is_empty() {
        match chat.kind {
            ChatKind::Group => "#",
            ChatKind::Direct => "?",
        }
    } else {
        chat.initials.as_str()
    };
    photo_avatar(
        s,
        t,
        chat.id.as_str(),
        fallback,
        chat.avatar_path.as_deref(),
        size,
        scale,
    )
}

pub(crate) fn icon_disc(
    key: impl Into<String>,
    size: f32,
    label: impl Into<String>,
    glyph: &'static Icon,
    icon_size: f32,
    ink: Color,
) -> El {
    el().key(key.into())
        .size(size, size)
        .radius(size / 2.0)
        .center()
        .role("button")
        .label(label.into())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .child(icon(glyph, icon_size).color(ink))
}

pub(crate) fn formatted_body(t: &WhatsAppTheme, body: &str) -> El {
    render_formatted_text(body, t.text, t.link, t.text.alpha(0.09))
}

pub(crate) fn row_surface(t: &WhatsAppTheme, selected: bool) -> (Color, Color) {
    if selected {
        (t.row_selected, t.row_selected)
    } else {
        (Color::default(), t.tok.hover)
    }
}

pub(crate) fn setting_row(
    t: &WhatsAppTheme,
    key: &str,
    label: &str,
    description: Option<&str>,
    switch: Switch,
) -> El {
    let mut copy = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .a11y_hidden()
        .child(
            text(label.to_owned())
                .font(ROW_BODY)
                .color(t.text)
                .wrap()
                .w_full(),
        );
    if let Some(d) = description {
        copy = copy.child(
            text(d.to_owned())
                .font(ROW_NOTE)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        );
    }
    row()
        .key(key)
        .w_full()
        .gap(16.0)
        .center_y()
        .child(copy)
        .child(switch.label(label).hide_label().build(&t.kit))
}

pub(crate) fn open_external(s: &mut AppUiState, path: &Path) {
    #[cfg(not(test))]
    if let Err(error) = crate::media::open_externally(path) {
        s.push_toast(format!("Couldn't open the file: {error}"), true);
    }
    #[cfg(test)]
    let _ = (s, path);
}
