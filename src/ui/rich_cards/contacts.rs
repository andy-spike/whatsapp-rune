use super::*;

pub fn location_card(msg: &MessageItem, _s: &AppUiState, t: &WhatsAppTheme, max_w: f32) -> El {
    let MessageKind::Location {
        latitude,
        longitude,
        name,
        address,
        live,
    } = &msg.kind
    else {
        return el();
    };
    let title = if *live {
        "Live location".to_owned()
    } else {
        name.clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "Location".to_owned())
    };
    let subtitle = address
        .clone()
        .filter(|address| !address.trim().is_empty());
    let (lat, lng) = (*latitude, *longitude);
    let coordinates = format!("{lat:.5}, {lng:.5}");
    let url = format!(
        "https://www.openstreetmap.org/?mlat={lat:.6}&mlon={lng:.6}#map=16/{lat:.6}/{lng:.6}"
    );
    let mut card = col()
        .key(format!("location/{}", msg.id))
        .w(max_w)
        .gap(8.0)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(
                    el().size(38.0, 38.0)
                        .radius(19.0)
                        .center()
                        .fill(t.accent.alpha(if t.dark { 0.18 } else { 0.12 }))
                        .child(icon(&LOCATION_ICON, 20.0).color(t.accent_ink)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(title)
                                .font(typo::UI_STRONG)
                                .color(t.text)
                                .wrap(),
                        )
                        .child(
                            text(coordinates)
                                .font(typo::META)
                                .color(t.text_secondary),
                        ),
                ),
        );
    if let Some(subtitle) = subtitle {
        card = card.child(
            text(subtitle)
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap(),
        );
    }
    card.child(
        Button::new("Open in Maps")
            .variant(ButtonVariant::Outline)
            .on_press(move |_s: &mut AppUiState| open_link(&url))
            .build(&t.kit)
            .key(format!("location-open/{}", msg.id)),
    )
}

pub fn contact_card(msg: &MessageItem, s: &AppUiState, t: &WhatsAppTheme, max_w: f32) -> El {
    let MessageKind::ContactCard { contacts } = &msg.kind else {
        return el();
    };
    let mut card = col()
        .key(format!("contact-card/{}", msg.id))
        .w(max_w)
        .gap(8.0);
    if contacts.is_empty() {
        return card.child(
            text("Contact card")
                .font(typo::BODY)
                .color(t.text_secondary),
        );
    }
    for (index, contact) in contacts.iter().enumerate() {
        if index > 0 {
            card = card.child(rune::rule(1.0, t.separator));
        }
        card = card.child(contact_row(
            msg,
            contact,
            index,
            s,
            t,
        ));
    }
    card
}

fn contact_row(
    msg: &MessageItem,
    contact: &SharedContact,
    index: usize,
    s: &AppUiState,
    t: &WhatsAppTheme,
) -> El {
    let display = contact.display_name.trim();
    let title = if display.is_empty() {
        contact
            .phones
            .first()
            .map(|phone| phone_display(&format!("+{phone}")))
            .unwrap_or_else(|| "Contact".to_owned())
    } else {
        display.to_owned()
    };
    let initials = initials_of(&title);
    let avatar = photo_avatar(
        s,
        t,
        &format!("{}/{index}", msg.id),
        &initials,
        None,
        38.0,
        2.0,
    );
    let mut details = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(title)
                .font(typo::UI_STRONG)
                .color(t.text)
                .truncate(),
        );
    if contact.phones.is_empty() {
        details = details.child(
            text("No phone number")
                .font(typo::META)
                .color(t.text_secondary),
        );
    } else {
        for phone in &contact.phones {
            let shown = if phone.starts_with('+') {
                phone_display(phone)
            } else {
                phone_display(&format!("+{phone}"))
            };
            details = details.child(
                text(shown)
                    .font(typo::CAPTION)
                    .color(t.text_secondary),
            );
        }
    }
    let mut row_el = row().w_full().gap(10.0).center_y().child(avatar).child(details);
    if let Some(phone) = contact
        .phones
        .first()
        .filter(|phone| !phone.trim().is_empty())
        .cloned()
    {
        let button = Button::new("Message")
            .variant(ButtonVariant::Submit)
            .on_press(move |s: &mut AppUiState| {
                s.dispatch(UiCommand::StartChatByPhone {
                    phone: phone.clone(),
                });
            })
            .build(&t.kit)
            .key(format!("contact-message/{}/{index}", msg.id));
        row_el = row_el.child(button);
    } else {
        row_el = row_el.child(icon(&PERSON_ICON, 16.0).color(t.text_secondary));
    }
    row_el
}

pub fn group_invite_card(
    msg: &MessageItem,
    _s: &AppUiState,
    t: &WhatsAppTheme,
    max_w: f32,
) -> El {
    let MessageKind::GroupInvite {
        group_jid,
        group_name,
        invite_code,
        expiration,
        caption,
    } = &msg.kind
    else {
        return el();
    };
    let title = if group_name.trim().is_empty() {
        "Group invite".to_owned()
    } else {
        group_name.clone()
    };
    let expired = expiration.is_some_and(|ts| ts > 0 && ts < now_ts());
    let can_join = !expired && !invite_code.trim().is_empty();
    let chat = msg.chat_id.clone();
    let message_id = msg.id.clone();
    let group = group_jid.clone();
    let code = invite_code.clone();
    let expiration = *expiration;
    let mut card = col()
        .key(format!("group-invite/{}", msg.id))
        .w(max_w)
        .gap(8.0)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(
                    el().size(40.0, 40.0)
                        .radius(20.0)
                        .center()
                        .fill(t.accent.alpha(if t.dark { 0.18 } else { 0.12 }))
                        .child(icon(&GROUP_ICON, 21.0).color(t.accent_ink)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(title)
                                .font(typo::UI_STRONG)
                                .color(t.text)
                                .wrap(),
                        )
                        .child(
                            text(if expired {
                                "Invite expired".to_owned()
                            } else {
                                "Group invite".to_owned()
                            })
                            .font(typo::META)
                            .color(if expired { t.danger } else { t.text_secondary }),
                        ),
                ),
        );
    if let Some(caption) = caption.as_deref().filter(|caption| !caption.trim().is_empty()) {
        card = card.child(
            text(caption.to_owned())
                .font(typo::BODY)
                .color(t.text)
                .wrap(),
        );
    }
    card.child(
        Button::new(if expired { "Invite expired" } else { "Join group" })
            .variant(ButtonVariant::Submit)
            .disabled(!can_join)
            .on_press(move |s: &mut AppUiState| {
                s.dispatch(UiCommand::JoinGroupInvite {
                    chat: chat.clone(),
                    message_id: message_id.clone(),
                    group_jid: group.clone(),
                    invite_code: code.clone(),
                    expiration,
                });
            })
            .build(&t.kit)
            .key(format!("group-invite-join/{}", msg.id)),
    )
}
