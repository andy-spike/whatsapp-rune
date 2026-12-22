use rune::{El, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, TextInput, glyphs};

use crate::theme::WhatsAppTheme;
use crate::ui::contacts::{entry_row, looks_like_phone};
use crate::ui::state::{AppUiState, UsernameLookupPhase};
use crate::ui::typo;

pub(super) fn username_query_candidate(query: &str) -> Option<String> {
    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.contains(char::is_whitespace) || looks_like_phone(trimmed).is_some() {
        return None;
    }
    let bare = trimmed.trim_start_matches('@');
    let length = bare.chars().count();
    if trimmed.starts_with('@') || (3..=35).contains(&length) {
        (!bare.is_empty()).then(|| bare.to_owned())
    } else {
        None
    }
}

pub(super) fn username_lookup_rows(s: &AppUiState, t: &WhatsAppTheme, query: &str) -> Option<El> {
    match &s.contacts.username_lookup {
        UsernameLookupPhase::Idle => {
            let candidate = username_query_candidate(query)?;
            let icon_el = el()
                .size(38.0, 38.0)
                .radius(19.0)
                .center()
                .fill(t.accent.alpha(if t.dark { 0.18 } else { 0.12 }))
                .child(icon(&glyphs::SEARCH, 18.0).color(t.accent_ink));
            Some(entry_row(
                "new-chat-username-row".to_owned(),
                format!("Find @{candidate}"),
                Some("Look up a WhatsApp username".to_owned()),
                icon_el,
                true,
                t,
                move |s| s.lookup_username(candidate.clone(), None),
            ))
        }
        UsernameLookupPhase::LookingUp { username } => Some(
            row()
                .key("new-chat-username-loading")
                .w_full()
                .gap(10.0)
                .px(10.0)
                .py(10.0)
                .center_y()
                .child(text(format!("Looking up @{username}…"))
                    .font(typo::UI)
                    .color(t.text_secondary)),
        ),
        UsernameLookupPhase::KeyRequired { username, .. } => {
            let k = &t.kit;
            let key_input = TextInput::new(&s.contacts.username_key_input)
                .placeholder("4-digit username key")
                .label("Username key")
                .width(None)
                .on_edit(|s: &mut AppUiState| &mut s.contacts.username_key_input)
                .on_submit(|s: &mut AppUiState, _tx| s.submit_username_key())
                .build(k)
                .key("new-chat-username-key-input");
            Some(
                col()
                    .key("new-chat-username-key")
                    .w_full()
                    .gap(8.0)
                    .px(10.0)
                    .py(10.0)
                    .child(
                        text(format!(
                            "@{username} is protected. Enter its username key to find the account."
                        ))
                        .font(typo::UI)
                        .color(t.text_secondary)
                        .wrap()
                        .w_full(),
                    )
                    .child(
                        row()
                            .w_full()
                            .gap(8.0)
                            .center_y()
                            .child(el().grow(1.0).shrink().min_w(0.0).child(key_input))
                            .child(
                                Button::new("Look up")
                                    .variant(ButtonVariant::Submit)
                                    .on_press(|s: &mut AppUiState| s.submit_username_key())
                                    .build(k)
                                    .key("new-chat-username-key-submit"),
                            ),
                    ),
            )
        }
        UsernameLookupPhase::NotFound { username } => Some(
            text(format!("No account found for @{username}"))
                .key("new-chat-username-not-found")
                .font(typo::UI)
                .color(t.text_secondary)
                .w_full()
                .px(10.0)
                .py(10.0),
        ),
        UsernameLookupPhase::Failed { message, .. } => Some(
            text(message.clone())
                .key("new-chat-username-failed")
                .font(typo::UI)
                .color(t.danger)
                .w_full()
                .px(10.0)
                .py(10.0)
                .wrap(),
        ),
    }
}

