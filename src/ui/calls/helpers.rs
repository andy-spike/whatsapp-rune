use super::*;

pub(super) fn relative_time(ts: i64, now: i64) -> String {
    let diff = now.saturating_sub(ts).max(0);
    if diff < 60 {
        "just now".to_owned()
    } else if diff < 3_600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{}h ago", diff / 3_600)
    } else if diff < 7 * 86_400 {
        format!("{}d ago", diff / 86_400)
    } else {
        format_date_divider(ts, now)
    }
}

pub(super) fn display_user(s: &AppUiState, user: &UserId) -> String {
    if s.session.own_user_id.as_ref() == Some(user) {
        return "You".to_owned();
    }
    if let Some(contact) = s.contacts.items.get(user) {
        let name = contact.display_name();
        if !name.trim().is_empty() {
            return name;
        }
    }
    let chat_id = ChatId::new(user.as_str());
    if let Some(summary) = s.chat_list.chats.iter().find(|chat| chat.id == chat_id)
        && !summary.title.trim().is_empty()
    {
        return summary.title.clone();
    }
    let raw = user.as_str();
    let local = raw.split('@').next().unwrap_or(raw);
    if raw.ends_with("@s.whatsapp.net")
        && !local.is_empty()
        && local.bytes().all(|byte| byte.is_ascii_digit())
    {
        format!("+{local}")
    } else if local.is_empty() {
        "Unknown".to_owned()
    } else {
        local.to_owned()
    }
}

pub(super) fn call_name(record: &CallRecord) -> String {
    let trimmed = record.peer_name.trim();
    if trimmed.is_empty() {
        "Unknown call".to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub(super) fn call_avatar_path(s: &AppUiState, record: &CallRecord) -> Option<PathBuf> {
    let chat_id = record.chat_target();
    s.chat_list
        .chats
        .iter()
        .find(|chat| chat.id == chat_id)
        .and_then(|chat| chat.avatar_path.clone())
        .or_else(|| {
            s.contacts
                .items
                .get(&record.peer_id)
                .and_then(|contact| contact.avatar_path.clone())
        })
}

pub(super) fn call_status_label(record: &CallRecord) -> String {
    let direction = match record.direction {
        CallDirection::Incoming => "Incoming",
        CallDirection::Outgoing => "Outgoing",
    };
    format!("{direction} · {}", record.outcome.label())
}

pub(super) fn call_status_color(t: &WhatsAppTheme, record: &CallRecord) -> Color {
    if record.outcome == CallOutcome::Missed {
        t.danger
    } else if record.outcome == CallOutcome::Connected
        || record.direction == CallDirection::Outgoing
    {
        t.accent
    } else {
        t.text_secondary
    }
}

pub(super) fn call_type_label(record: &CallRecord) -> &'static str {
    match (record.is_group, record.is_video) {
        (true, true) => "Group video call",
        (true, false) => "Group voice call",
        (false, true) => "Video call",
        (false, false) => "Voice call",
    }
}
