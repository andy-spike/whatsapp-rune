use crate::bridge::UiCommand;
use crate::domain::{ChatId, ChatNotify, MessageId, MessageItem, MessageKind};
use crate::ui::state::AppUiState;

pub(super) fn pin_message(s: &mut AppUiState, chat: &ChatId, id: &MessageId, duration_secs: u32) {
    s.pin_message(chat, id, duration_secs);
}

pub(super) fn unpin_message(s: &mut AppUiState, chat: &ChatId, id: &MessageId) {
    s.unpin_message(chat, id);
}

pub fn set_pinned(s: &mut AppUiState, chat: &ChatId, pinned: bool) {
    s.set_pinned(chat, pinned);
}

pub fn set_muted(s: &mut AppUiState, chat: &ChatId, until: Option<i64>) {
    s.set_muted(chat, until);
}

pub fn set_archived(s: &mut AppUiState, chat: &ChatId, archived: bool) {
    s.set_archived(chat, archived);
}

pub fn set_favorite(s: &mut AppUiState, chat: &ChatId, favorite: bool) {
    s.set_favorite(chat, favorite);
}

pub fn set_locked(s: &mut AppUiState, chat: &ChatId, locked: bool) {
    s.set_locked(chat, locked);
}

pub fn message_text(msg: &MessageItem) -> Option<String> {
    if msg.deleted || msg.view_once {
        return None;
    }
    match &msg.kind {
        MessageKind::Text(body) => Some(body.clone()),
        MessageKind::Image { caption, .. }
        | MessageKind::Video { caption, .. }
        | MessageKind::Document { caption, .. } => caption.clone(),
        MessageKind::Interactive { .. } | MessageKind::Product(_) | MessageKind::Order(_) => {
            msg.kind.copy_text()
        }
        _ => None,
    }
    .filter(|t| !t.is_empty())
}

pub fn set_chat_notify_for(s: &mut AppUiState, chat: &ChatId, notify_for: ChatNotify) {
    if let Some(summary) = s.chat_mut(chat) {
        summary.notify_for = notify_for;
    }
    s.dispatch(UiCommand::SetChatNotify {
        chat: chat.clone(),
        notify_for,
    });
}
