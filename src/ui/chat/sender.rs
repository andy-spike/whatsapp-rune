use rune::{El, row, text};

use crate::domain::MessageItem;
use crate::theme::WhatsAppTheme;
use crate::ui::format::phone_display;
use crate::ui::state::AppUiState;
use crate::ui::widgets::identity_color;

use super::{META, SENDER};

pub(super) enum SenderLabel {
    Saved(String),
    Unsaved {
        push_name: String,
        phone: Option<String>,
    },
    Phone(String),
}

fn phone_of(msg: &MessageItem) -> Option<String> {
    let (user, server) = msg.sender_id.as_str().split_once('@')?;
    let digits = user.split(':').next().unwrap_or(user);
    (server == "s.whatsapp.net" && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| phone_display(&format!("+{digits}")))
}

fn looks_like_id(name: &str) -> bool {
    let bare = name.strip_prefix('+').unwrap_or(name);
    bare.is_empty()
        || bare
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b' ' || b == b'-')
}

pub(super) fn sender_label(s: &AppUiState, msg: &MessageItem) -> SenderLabel {
    let contact = s.contacts.items.get(&msg.sender_id);
    if let Some(name) = contact
        .and_then(|c| c.name.as_deref())
        .filter(|n| !n.trim().is_empty())
    {
        return SenderLabel::Saved(phone_display(name));
    }
    let phone = phone_of(msg);
    let push_name = contact
        .and_then(|c| c.push_name.as_deref())
        .filter(|n| !n.trim().is_empty())
        .or_else(|| Some(msg.sender_name.as_str()).filter(|n| !looks_like_id(n)))
        .map(|n| phone_display(n.trim()));
    match (push_name, phone) {
        (Some(push_name), Some(phone)) => SenderLabel::Unsaved {
            push_name,
            phone: Some(phone),
        },
        (Some(push_name), None) if contact.is_some() => SenderLabel::Unsaved {
            push_name,
            phone: None,
        },
        (Some(name), None) => SenderLabel::Saved(name),
        (None, Some(phone)) => SenderLabel::Phone(phone),
        (None, None) => SenderLabel::Phone(phone_display(&msg.sender_name)),
    }
}

pub(super) fn sender_display_name(s: &AppUiState, msg: &MessageItem) -> String {
    match sender_label(s, msg) {
        SenderLabel::Saved(name) | SenderLabel::Phone(name) => name,
        SenderLabel::Unsaved { push_name, .. } => push_name,
    }
}

pub(super) fn sender_header(s: &AppUiState, t: &WhatsAppTheme, msg: &MessageItem) -> El {
    let color = identity_color(t, msg.sender_id.as_str());
    let key = format!("sender/{}", msg.id);
    match sender_label(s, msg) {
        SenderLabel::Saved(name) | SenderLabel::Phone(name) => {
            text(name).key(key).font(SENDER).color(color).truncate()
        }
        SenderLabel::Unsaved { push_name, phone } => {
            let mut header = row().key(key).w_full().gap(12.0).center_y().child(
                text(format!("~\u{a0}{push_name}"))
                    .font(SENDER)
                    .color(color)
                    .truncate()
                    .shrink()
                    .min_w(0.0),
            );
            if let Some(phone) = phone {
                header = header
                    .child(rune::el().grow(1.0))
                    .child(text(phone).font(META).color(t.text_secondary));
            }
            header
        }
    }
}
