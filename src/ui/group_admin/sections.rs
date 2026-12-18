use super::*;

pub fn invite_section(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat: &ChatId,
    group: &GroupInfo,
) -> Option<El> {
    let admin = is_group_admin(s, group);
    let link = s.groups.group_invite_links
        .get(chat)
        .cloned()
        .or_else(|| group.invite_link.clone());
    if !admin && link.is_none() {
        return None;
    }
    let k = &t.kit;
    let mut card = panel(t, "group-invite").child(
        text("Invite via link")
            .key("group-invite-label")
            .font(typo::SECTION)
            .color(t.text_secondary),
    );
    match link {
        Some(link) => {
            let copy_link = link.clone();
            let reset_chat = chat.clone();
            card = card
                .child(
                    text(link)
                        .key("group-invite-link")
                        .font(typo::BODY)
                        .color(t.link)
                        .wrap_anywhere()
                        .selectable(true)
                        .selection_color(t.selection)
                        .w_full(),
                )
                .child(
                    row()
                        .key("group-invite-buttons")
                        .w_full()
                        .gap(8.0)
                        .child(
                            Button::new("Copy link")
                                .variant(ButtonVariant::Outline)
                                .on_press(move |_s: &mut AppUiState, tx: &mut Tx| {
                                    tx.copy(copy_link.clone());
                                })
                                .build(k)
                                .key("group-invite-copy"),
                        )
                        .child(
                            Button::new("Reset link")
                                .variant(ButtonVariant::Ghost)
                                .on_press(move |s: &mut AppUiState| {
                                    s.dispatch(UiCommand::FetchGroupInviteLink {
                                        chat: reset_chat.clone(),
                                        reset: true,
                                    });
                                })
                                .build(k)
                                .key("group-invite-reset"),
                        ),
                );
        }
        None => {
            let fetch_chat = chat.clone();
            card = card.child(
                Button::new("Get invite link")
                    .variant(ButtonVariant::Outline)
                    .on_press(move |s: &mut AppUiState| {
                        s.dispatch(UiCommand::FetchGroupInviteLink {
                            chat: fetch_chat.clone(),
                            reset: false,
                        });
                    })
                    .build(k)
                    .key("group-invite-fetch"),
            );
        }
    }
    Some(card)
}

pub(super) fn request_row(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat: &ChatId,
    request: &GroupJoinRequest,
) -> El {
    let k = &t.kit;
    let name = user_display_name(s, &request.user_id, request.name.as_deref());
    let initials = initials_of(&name);
    let avatar_path = s.contacts.items
        .get(&request.user_id)
        .and_then(|contact| contact.avatar_path.as_deref());
    let approve_chat = chat.clone();
    let approve_user = request.user_id.clone();
    let reject_chat = chat.clone();
    let reject_user = request.user_id.clone();
    let requested = if request.requested_at > 0 {
        Some(format_date_divider(request.requested_at, now_ts()))
    } else {
        None
    };
    let mut copy = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(1.0)
        .child(
            text(name)
                .font(typo::BODY)
                .color(t.text)
                .truncate(),
        );
    if let Some(requested) = requested {
        copy = copy.child(
            text(requested)
                .font(typo::CAPTION)
                .color(t.text_secondary),
        );
    }
    row()
        .key(format!("group-join-request-{}", request.user_id))
        .w_full()
        .gap(8.0)
        .center_y()
        .child(photo_avatar(
            s,
            t,
            request.user_id.as_str(),
            &initials,
            avatar_path,
            32.0,
            2.0,
        ))
        .child(copy)
        .child(
            Button::new("Approve")
                .variant(ButtonVariant::Submit)
                .on_press(move |s: &mut AppUiState| {
                    if let Some(list) = s.groups.group_join_requests.get_mut(&approve_chat) {
                        list.retain(|request| request.user_id != approve_user);
                    }
                    apply_participant_action(
                        s,
                        &approve_chat,
                        GroupParticipantAction::Add,
                        std::slice::from_ref(&approve_user),
                    );
                    s.dispatch(UiCommand::HandleGroupJoinRequest {
                        chat: approve_chat.clone(),
                        user: approve_user.clone(),
                        approve: true,
                    });
                })
                .build(k)
                .key(format!("group-join-approve-{}", request.user_id)),
        )
        .child(
            Button::new("Reject")
                .variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut AppUiState| {
                    if let Some(list) = s.groups.group_join_requests.get_mut(&reject_chat) {
                        list.retain(|request| request.user_id != reject_user);
                    }
                    s.dispatch(UiCommand::HandleGroupJoinRequest {
                        chat: reject_chat.clone(),
                        user: reject_user.clone(),
                        approve: false,
                    });
                })
                .build(k)
                .key(format!("group-join-reject-{}", request.user_id)),
        )
}

pub fn join_requests_section(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat: &ChatId,
    group: &GroupInfo,
) -> Option<El> {
    if !is_group_admin(s, group) {
        return None;
    }
    let k = &t.kit;
    let refresh_chat = chat.clone();
    let mut card = panel(t, "group-join-requests").child(
        row()
            .key("group-join-header")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                text("Pending join requests")
                    .font(typo::SECTION)
                    .color(t.text_secondary)
                    .grow(1.0),
            )
            .child(
                Button::new("Refresh")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppUiState| {
                        s.dispatch(UiCommand::FetchGroupJoinRequests {
                            chat: refresh_chat.clone(),
                        });
                    })
                    .build(k)
                    .key("group-join-refresh"),
            ),
    );
    if let Some(list) = s.groups.group_join_requests.get(chat) {
        if list.is_empty() {
            card = card.child(
                text("No pending requests")
                    .key("group-join-empty")
                    .font(typo::CAPTION)
                    .color(t.text_secondary),
            );
        } else {
            for request in list {
                card = card.child(request_row(s, t, chat, request));
            }
        }
    }
    Some(card)
}

pub fn leave_group_section(t: &WhatsAppTheme, chat: &ChatId) -> El {
    let chat_id = chat.clone();
    panel(t, "group-danger")
        .gap(2.0)
        .child(
            row()
                .key("group-leave")
                .role("button")
                .label("Leave group")
                .focusable(true)
                .press_on_return()
                .press_on_down()
                .cursor(Cursor::Pointer)
                .w_full()
                .py(8.0)
                .px(6.0)
                .gap(12.0)
                .center_y()
                .radius(8.0)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    s.groups.participant_menu.close();
                    s.groups.confirm_leave_group.open(chat_id.clone());
                })
                .child(icon(&glyphs::CIRCLE_X, 18.0).color(t.danger))
                .child(
                    text("Leave group")
                        .font(typo::BODY)
                        .color(t.danger)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                ),
        )
}
