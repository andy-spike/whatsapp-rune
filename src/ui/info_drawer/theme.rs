use super::*;
use crate::domain::{CHAT_THEME_PRESETS, ChatTheme};

pub(super) fn chat_theme(s: &AppUiState, t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    let current = s.chat_themes.get(chat_id).cloned();
    let version = version_of(|h| {
        hash_theme(t, h);
        chat_id.hash(h);
        if let Some(theme) = &current {
            true.hash(h);
            theme.color_scheme_id.hash(h);
            theme.background_light_argb.hash(h);
            theme.background_dark_argb.hash(h);
            theme.doodle_enabled.hash(h);
            theme.stock_image_id.hash(h);
        } else {
            false.hash(h);
        }
    });
    rune::memo("info-theme", version, || {
        chat_theme_body(s, t, chat_id, current.as_ref())
    })
}

fn chat_theme_body(
    _s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    current: Option<&ChatTheme>,
) -> El {
    let mut presets = row().w_full().gap(6.0).flex_wrap();
    for (name, scheme, light, dark) in CHAT_THEME_PRESETS {
        let chat = chat_id.clone();
        let selected = current.is_some_and(|theme| {
            theme.color_scheme_id.as_deref() == Some(scheme)
                && theme.background_light_argb == Some(light)
                && theme.background_dark_argb == Some(dark)
        });
        let ink = if selected { t.accent } else { t.text_secondary };
        presets = presets.child(
            el().key(format!("info-theme-{scheme}"))
                .h(28.0)
                .px(10.0)
                .center_y()
                .radius(14.0)
                .fill(if selected {
                    t.accent.alpha(0.14)
                } else {
                    t.text.alpha(0.05)
                })
                .role("radio")
                .label(name)
                .a11y_selected(selected)
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    s.dispatch(UiCommand::SetChatTheme {
                        chat: chat.clone(),
                        theme: Some(ChatTheme {
                            color_scheme_id: Some(scheme.to_owned()),
                            background_light_argb: Some(light),
                            background_dark_argb: Some(dark),
                            doodle_enabled: false,
                            stock_image_id: None,
                            timestamp_ms: now_ts().saturating_mul(1000),
                        }),
                    });
                })
                .child(
                    text(name)
                        .font(LABEL)
                        .color(ink),
                ),
        );
    }
    let mut body = section(t, "info-theme")
        .gap(10.0)
        .child(text("Chat theme").font(BODY).color(t.text))
        .child(
            text(match current {
                Some(theme) => format!("Shared theme: {}", theme.display_name()),
                None => "Default colours".to_owned(),
            })
            .font(META)
            .color(t.text_secondary)
            .wrap()
            .w_full(),
        )
        .child(presets);
    if current.is_some() {
        let chat = chat_id.clone();
        body = body.child(
            el().key("info-theme-clear").child(
                Button::new("Clear theme")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppUiState| {
                        s.dispatch(UiCommand::SetChatTheme {
                            chat: chat.clone(),
                            theme: None,
                        });
                    })
                    .build(&t.kit),
            ),
        );
    }
    body
}
