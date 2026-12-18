use super::*;

use crate::domain::NotificationPayload;

pub(super) struct CallerIdentity {
    pub primary: String,
    pub secondary: Option<String>,
    pub is_saved: bool,
}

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

pub(super) fn is_raw_lid_label(jid: &str, label: &str) -> bool {
    if !jid.ends_with("@lid") {
        return false;
    }
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return true;
    }
    let local = jid.split('@').next().unwrap_or(jid);
    if trimmed == local {
        return true;
    }
    trimmed.len() >= 10 && trimmed.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_unknown_label(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("unknown")
        || trimmed.eq_ignore_ascii_case("unknown caller")
}

fn is_raw_phone_label(label: &str, phone: Option<&str>) -> bool {
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return false;
    }
    let digits: String = trimmed.chars().filter(char::is_ascii_digit).collect();
    let phone_chars = trimmed
        .chars()
        .all(|ch| ch.is_ascii_digit() || matches!(ch, '+' | ' ' | '-' | '(' | ')' | '.'));
    if !phone_chars || digits.len() < 7 {
        return false;
    }
    if let Some(phone) = phone {
        let phone_digits: String = phone.chars().filter(char::is_ascii_digit).collect();
        if !phone_digits.is_empty()
            && (phone_digits == digits
                || phone_digits.ends_with(&digits)
                || digits.ends_with(&phone_digits))
        {
            return true;
        }
    }
    trimmed.starts_with('+') || digits.len() >= 10
}

fn prefixed_push_name(name: &str) -> Option<String> {
    let trimmed = name.trim().trim_start_matches('~').trim();
    (!trimmed.is_empty()).then(|| format!("~ {trimmed}"))
}

fn phone_from_label(label: &str) -> Option<String> {
    let trimmed = label.trim();
    if !trimmed.starts_with('+') {
        return None;
    }
    let digits: String = trimmed.chars().filter(char::is_ascii_digit).collect();
    let phone_chars = trimmed
        .chars()
        .all(|ch| ch.is_ascii_digit() || matches!(ch, '+' | ' ' | '-' | '(' | ')' | '.'));
    (phone_chars && (7..=15).contains(&digits.len())).then(|| phone_display(&format!("+{digits}")))
}

pub(super) fn formatted_phone_of(s: &AppUiState, user: &UserId) -> Option<String> {
    if let Some(local) = user.as_str().strip_suffix("@s.whatsapp.net")
        && !local.is_empty()
        && local.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Some(phone_display(&format!("+{local}")));
    }
    s.contacts
        .items
        .get(user)
        .and_then(|contact| contact.phone.as_deref())
        .map(str::trim)
        .filter(|phone| !phone.is_empty())
        .map(|phone| phone_display(&format!("+{}", phone.trim_start_matches('+'))))
}

pub(super) fn resolve_caller_identity(
    s: &AppUiState,
    user: &UserId,
    fallback_name: &str,
    unknown_label: &str,
) -> CallerIdentity {
    if s.session.own_user_id.as_ref() == Some(user) {
        return CallerIdentity {
            primary: "You".to_owned(),
            secondary: None,
            is_saved: true,
        };
    }
    let jid = user.as_str();
    let contact = s.contacts.items.get(user);
    let phone = formatted_phone_of(s, user).or_else(|| phone_from_label(fallback_name));
    if let Some(saved_name) = contact
        .and_then(|contact| contact.name.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        return CallerIdentity {
            primary: phone_display(saved_name),
            secondary: None,
            is_saved: true,
        };
    }
    let push_name = contact
        .and_then(|contact| contact.push_name.as_deref())
        .map(str::trim)
        .filter(|name| {
            !is_unknown_label(name)
                && !is_raw_lid_label(jid, name)
                && !is_raw_phone_label(name, phone.as_deref())
        })
        .and_then(prefixed_push_name);
    if let Some(primary) = push_name {
        return CallerIdentity {
            primary,
            secondary: phone,
            is_saved: false,
        };
    }
    let chat_title = s
        .chat_by_str(jid)
        .map(|chat| chat.title.trim())
        .filter(|title| {
            !is_unknown_label(title)
                && !is_raw_lid_label(jid, title)
                && !is_raw_phone_label(title, phone.as_deref())
        });
    if let Some(title) = chat_title {
        return CallerIdentity {
            primary: phone_display(title),
            secondary: None,
            is_saved: false,
        };
    }
    let fallback = fallback_name.trim();
    if !is_unknown_label(fallback)
        && !is_raw_lid_label(jid, fallback)
        && !is_raw_phone_label(fallback, phone.as_deref())
        && let Some(primary) = prefixed_push_name(fallback)
    {
        return CallerIdentity {
            primary,
            secondary: phone,
            is_saved: false,
        };
    }
    if let Some(phone) = phone {
        return CallerIdentity {
            primary: phone,
            secondary: None,
            is_saved: false,
        };
    }
    CallerIdentity {
        primary: unknown_label.to_owned(),
        secondary: None,
        is_saved: false,
    }
}

pub(super) fn display_user(s: &AppUiState, user: &UserId) -> String {
    resolve_caller_identity(s, user, "", "Unknown").primary
}

pub(super) fn call_name(s: &AppUiState, record: &CallRecord) -> String {
    if record.is_group {
        let chat_id = record.chat_target();
        if let Some(subject) = s
            .groups
            .group_info
            .get(&chat_id)
            .map(|info| info.subject.trim())
            .filter(|subject| !subject.is_empty() && !is_raw_lid_label(chat_id.as_str(), subject))
        {
            return phone_display(subject);
        }
        if let Some(title) = s
            .chat_by_id(&chat_id)
            .map(|chat| chat.title.trim())
            .filter(|title| {
                !title.is_empty()
                    && !is_unknown_label(title)
                    && !is_raw_lid_label(chat_id.as_str(), title)
            })
        {
            return phone_display(title);
        }
        let fallback = record.peer_name.trim();
        if !is_unknown_label(fallback)
            && !is_raw_lid_label(record.peer_id.as_str(), fallback)
            && !is_raw_lid_label(chat_id.as_str(), fallback)
        {
            return phone_display(fallback);
        }
        return "Group call".to_owned();
    }
    resolve_caller_identity(s, &record.peer_id, &record.peer_name, "Unknown caller").primary
}

pub(super) fn call_secondary_phone(s: &AppUiState, record: &CallRecord) -> Option<String> {
    if record.is_group {
        return None;
    }
    let identity = resolve_caller_identity(s, &record.peer_id, &record.peer_name, "Unknown caller");
    if identity.is_saved {
        None
    } else {
        identity.secondary
    }
}

pub(super) fn call_avatar_path(s: &AppUiState, record: &CallRecord) -> Option<PathBuf> {
    let chat_id = record.chat_target();
    s.chat_by_id(&chat_id)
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
    } else if matches!(
        record.outcome,
        CallOutcome::Connected | CallOutcome::AcceptedElsewhere
    ) || record.direction == CallDirection::Outgoing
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

pub(crate) fn format_call_notification(
    s: &AppUiState,
    payload: &NotificationPayload,
) -> NotificationPayload {
    let mut out = payload.clone();
    if payload.chat_id.as_str().ends_with("@g.us") {
        let chat_id = &payload.chat_id;
        let resolved = s
            .groups
            .group_info
            .get(chat_id)
            .map(|info| info.subject.trim())
            .filter(|subject| {
                !subject.is_empty() && !is_raw_lid_label(chat_id.as_str(), subject)
            })
            .map(phone_display)
            .or_else(|| {
                s.chat_by_id(chat_id)
                    .map(|chat| chat.title.trim())
                    .filter(|title| {
                        !is_unknown_label(title)
                            && !is_raw_lid_label(chat_id.as_str(), title)
                    })
                    .map(phone_display)
            })
            .or_else(|| {
                let title = payload.title.trim();
                (!is_unknown_label(title) && !is_raw_lid_label(chat_id.as_str(), title))
                    .then(|| phone_display(title))
            })
            .unwrap_or_else(|| "Group call".to_owned());
        out.title = resolved;
    } else {
        let user = UserId::new(payload.chat_id.as_str());
        let identity = resolve_caller_identity(s, &user, &payload.title, "Unknown caller");
        out.title = match (identity.is_saved, identity.secondary) {
            (false, Some(phone)) => format!("{} ({phone})", identity.primary),
            _ => identity.primary,
        };
    }
    out
}
