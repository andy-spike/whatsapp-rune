use super::*;

pub fn location_card(msg: &MessageItem, _s: &AppUiState, t: &WhatsAppTheme, max_w: f32) -> El {
    let MessageKind::Location {
        latitude,
        longitude,
        name,
        address,
        live,
        live_ended,
        live_updated_at,
        live_expires_at,
    } = &msg.kind
    else {
        return el();
    };
    let now = now_ts();
    let expired = *live && !*live_ended && live_expires_at.is_some_and(|at| at <= now);
    let ended = *live_ended || expired;
    let title = if *live {
        if ended {
            "Live location ended".to_owned()
        } else {
            "Live location".to_owned()
        }
    } else {
        name.clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "Location".to_owned())
    };
    let status = if *live {
        if *live_ended {
            Some("Sharing ended · last known position".to_owned())
        } else if expired {
            Some("Sharing expired · last known position".to_owned())
        } else if let Some(updated) = live_updated_at {
            Some(format!("Updated at {}", format_time(*updated)))
        } else {
            Some("Live".to_owned())
        }
    } else {
        address.clone().filter(|address| !address.trim().is_empty())
    };
    let coords = Coordinates {
        latitude: *latitude,
        longitude: *longitude,
    };
    let coordinates = coords.formatted();
    let url = coords.maps_url();
    let ink = if *live && ended {
        t.text_secondary
    } else {
        t.accent_ink
    };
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
                        .child(icon(&LOCATION_ICON, 20.0).color(ink)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(2.0)
                        .child(text(title).font(typo::UI_STRONG).color(t.text).wrap())
                        .child(text(coordinates.clone()).font(typo::META).color(t.text_secondary)),
                ),
        );
    if let Some(status) = status {
        card = card.child(
            text(status)
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap(),
        );
    }
    let copy_text = coordinates.clone();
    card.child(
        row()
            .w_full()
            .gap(8.0)
            .flex_wrap()
            .child(
                Button::new("Open in maps")
                    .variant(ButtonVariant::Outline)
                    .on_press(move |_s: &mut AppUiState| open_link(&url))
                    .build(&t.kit)
                    .key(format!("location-open/{}", msg.id)),
            )
            .child(
                Button::new("Copy coordinates")
                    .variant(ButtonVariant::Ghost)
                    .icon(&glyphs::COPY)
                    .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
                        tx.copy(copy_text.clone());
                        s.push_toast("Copied coordinates", false);
                    })
                    .build(&t.kit)
                    .key(format!("location-copy/{}", msg.id)),
            ),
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
        card = card.child(contact_row(msg, contact, index, s, t));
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
        .child(text(title).font(typo::UI_STRONG).color(t.text).truncate());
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
            details = details.child(text(shown).font(typo::CAPTION).color(t.text_secondary));
        }
    }
    let mut row_el = row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(avatar)
        .child(details);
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

pub fn group_invite_card(msg: &MessageItem, _s: &AppUiState, t: &WhatsAppTheme, max_w: f32) -> El {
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
                        .child(text(title).font(typo::UI_STRONG).color(t.text).wrap())
                        .child(
                            text(if expired {
                                "Invite expired".to_owned()
                            } else {
                                "Group invite".to_owned()
                            })
                            .font(typo::META)
                            .color(if expired {
                                t.danger
                            } else {
                                t.text_secondary
                            }),
                        ),
                ),
        );
    if let Some(caption) = caption
        .as_deref()
        .filter(|caption| !caption.trim().is_empty())
    {
        card = card.child(
            text(caption.to_owned())
                .font(typo::BODY)
                .color(t.text)
                .wrap(),
        );
    }
    card.child(
        Button::new(if expired {
            "Invite expired"
        } else {
            "Join group"
        })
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
