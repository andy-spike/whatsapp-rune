use super::*;

pub(super) fn profile(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    is_group: bool,
    group: Option<&GroupInfo>,
    contact: Option<&ContactInfo>,
) -> El {
    let summary = s.active_chat_summary();
    let title = summary
        .map(|c| c.title.clone())
        .filter(|t| !t.is_empty())
        .or_else(|| group.map(|g| g.subject.clone()))
        .or_else(|| contact.map(ContactInfo::display_name))
        .map_or_else(|| chat_id.to_string(), |title| phone_display(&title));
    let initials = summary
        .map(|c| c.initials.clone())
        .filter(|i| !i.is_empty())
        .unwrap_or_else(|| initials_of(&title));

    let avatar_path = summary
        .and_then(|c| c.avatar_path.as_deref())
        .or_else(|| contact.and_then(|c| c.avatar_path.as_deref()));
    let avatar = previewable_avatar(
        photo_avatar(s, t, chat_id.as_str(), &initials, avatar_path, 96.0, 2.0).key("info-avatar"),
        chat_id,
        avatar_path,
        &title,
    );
    let card = section(t, "info-profile")
        .items_center()
        .py(24.0)
        .child(avatar)
        .child(el().h(4.0))
        .child(
            text(title)
                .key("info-title")
                .font(TITLE)
                .color(t.text)
                .wrap_anywhere()
                .w_full()
                .align(rune::Align::Center),
        );
    if is_group {
        append_group_meta(card, t, group)
    } else {
        append_contact_meta(card, t, chat_id, contact)
    }
}

pub(super) fn append_group_meta(mut card: El, t: &WhatsAppTheme, group: Option<&GroupInfo>) -> El {
    let subtitle = match group {
        Some(g) => format!(
            "Group · {} participant{}",
            g.participants.len(),
            if g.participants.len() == 1 { "" } else { "s" }
        ),
        None => "Group".into(),
    };
    card = card.child(
        text(subtitle)
            .key("info-subtitle")
            .font(BODY)
            .color(t.text_secondary),
    );
    if let Some(created) = group.and_then(|g| g.created_at) {
        card = card.child(
            text(format!(
                "Created {}",
                format_date_divider(created, now_ts())
            ))
            .key("info-created")
            .font(META)
            .color(t.text_secondary),
        );
    }
    card
}

pub(super) fn append_contact_meta(
    mut card: El,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    contact: Option<&ContactInfo>,
) -> El {
    if let Some(phone) = phone_label(chat_id, contact) {
        card = card.child(
            text(phone)
                .key("info-phone")
                .font(BODY)
                .color(t.text_secondary)
                .selectable(true)
                .selection_color(t.selection),
        );
    }
    if let Some(push) = contact.and_then(|c| c.push_name.clone())
        && contact
            .and_then(|c| c.name.as_ref())
            .is_some_and(|n| n != &push)
    {
        card = card.child(
            text(format!("~{push}"))
                .key("info-push-name")
                .font(META)
                .color(t.text_secondary)
                .max_w(280.0)
                .truncate(),
        );
    }
    card
}
