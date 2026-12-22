use super::*;
use crate::ui::widgets::A11yActions;

pub fn overlays(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    participant_menu_overlay(s, t, layer);
    create_group_overlay(s, t, layer);
    join_group_overlay(s, t, layer);
    add_participants_overlay(s, t, layer);
    confirm_leave_overlay(s, t, layer);
    confirm_remove_participant_overlay(s, t, layer);
    super::member_label::member_label_overlay(s, t, layer);
}

pub fn close_remove_participant(s: &mut AppUiState) {
    s.groups.confirm_remove_participant.close();
}

pub(super) fn create_group_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.groups.create_group_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let name_input = TextInput::new(&dialog.name)
        .placeholder("Group name")
        .label("Group name")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.groups
                .create_group_dialog
                .as_mut()
                .map(|dialog| &mut dialog.name)
        })
        .on_submit(|s: &mut AppUiState, _tx| submit_create_group(s))
        .build(k).with_a11y_actions()
        .key("create-group-name");
    let query_input = TextInput::new(&dialog.query)
        .placeholder("Search contacts")
        .label("Search contacts")
        .clear_button()
        .plain()
        .text_style(typo::BODY)
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.groups
                .create_group_dialog
                .as_mut()
                .map(|dialog| &mut dialog.query)
        })
        .on_action(|s: &mut AppUiState, _tx| {
            if let Some(dialog) = s.groups.create_group_dialog.as_mut() {
                let focused = dialog.query.focused;
                dialog.query = TextEdit::default();
                dialog.query.focused = focused;
            }
        })
        .build(k).with_a11y_actions()
        .key("create-group-search");
    let photo_label = dialog
        .avatar_path
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned());
    let photo_button_label = if photo_label.is_some() {
        "Change photo"
    } else {
        "Choose photo"
    };
    let mut photo_row = row().w_full().gap(8.0).center_y().child(
        Button::new(photo_button_label)
            .variant(ButtonVariant::Outline)
            .on_press(|_s: &mut AppUiState, tx: &mut Tx| open_create_avatar_picker(tx))
            .build(k).with_a11y_actions()
            .key("create-group-photo"),
    );
    if let Some(label) = photo_label {
        photo_row = photo_row
            .child(
                text(label)
                    .key("create-group-photo-label")
                    .font(typo::CAPTION)
                    .color(t.text_secondary)
                    .truncate()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0),
            )
            .child(
                Button::new("Remove")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppUiState| {
                        if let Some(dialog) = s.groups.create_group_dialog.as_mut() {
                            dialog.avatar_path = None;
                        }
                    })
                    .build(k).with_a11y_actions()
                    .key("create-group-photo-remove"),
            );
    }
    let contacts = selectable_contacts(
        &s.contacts.contact_directory,
        &dialog.query.text,
        None,
        s.session.own_user_id.as_ref(),
    );
    let list = checklist_list(
        s,
        t,
        contacts,
        &dialog.selected,
        "create-group-contact",
        SelectionTarget::CreateGroup,
    );
    let mut body = col()
        .w_full()
        .gap(12.0)
        .child(field(t, "Group name", name_input).key("create-group-name-field"))
        .child(photo_row.key("create-group-photo-row"));
    if let Some(chips) = selected_chips(
        s,
        t,
        &dialog.selected,
        "create-group",
        SelectionTarget::CreateGroup,
    ) {
        body = body.child(chips);
    }
    body = body.child(
        field(
            t,
            "Participants",
            col()
                .w_full()
                .gap(6.0)
                .child(query_input)
                .child(list.key("create-group-contact-list")),
        )
        .key("create-group-participants-field"),
    );
    let can_create = !dialog.name.text.trim().is_empty() && !dialog.selected.is_empty();
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_create_group)
                .build(k).with_a11y_actions()
                .key("create-group-cancel"),
        )
        .child(
            Button::new("Create group")
                .variant(ButtonVariant::Submit)
                .disabled(!can_create)
                .on_press(submit_create_group)
                .build(k).with_a11y_actions()
                .key("create-group-submit"),
        );
    Dialog::new("create-group", "New group")
        .open(true)
        .width(460.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(body)
        .footer(footer)
        .on_close(close_create_group)
        .build(k, layer);
}

pub(super) fn join_group_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.groups.join_group_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    match &dialog.phase {
        JoinGroupPhase::Input => {
            let input = TextInput::new(&dialog.input)
                .placeholder("https://chat.whatsapp.com/...")
                .label("Invite link or code")
                .clear_button()
                .width(None)
                .on_edit_opt(|s: &mut AppUiState| {
                    s.groups
                        .join_group_dialog
                        .as_mut()
                        .map(|dialog| &mut dialog.input)
                })
                .on_action(|s: &mut AppUiState, _tx| {
                    if let Some(dialog) = s.groups.join_group_dialog.as_mut() {
                        let focused = dialog.input.focused;
                        dialog.input = TextEdit::default();
                        dialog.input.focused = focused;
                    }
                })
                .on_submit(|s: &mut AppUiState, _tx| submit_join_group(s))
                .on_key(|s: &mut AppUiState, key, _tx| match key.key {
                    Key::Escape => {
                        close_join_group(s);
                        true
                    }
                    _ => false,
                })
                .build(k).with_a11y_actions()
                .key("join-group-input");
            let body = col()
                .w_full()
                .gap(10.0)
                .child(field(t, "Invite link or code", input).key("join-group-input-field"))
                .child(
                    text("Paste a WhatsApp group invite link or enter its invite code")
                        .key("join-group-hint")
                        .font(typo::CAPTION)
                        .color(t.text_secondary)
                        .wrap()
                        .w_full(),
                );
            let can_join = !dialog.input.text.trim().is_empty();
            let footer = row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_press(close_join_group)
                        .build(k).with_a11y_actions()
                        .key("join-group-cancel"),
                )
                .child(
                    Button::new("Continue")
                        .variant(ButtonVariant::Submit)
                        .disabled(!can_join)
                        .on_press(submit_join_group)
                        .build(k).with_a11y_actions()
                        .key("join-group-submit"),
                );
            Dialog::new("join-group", "Join group by link")
                .open(true)
                .width(440.0)
                .fit()
                .body_padded(true)
                .child(body)
                .footer(footer)
                .on_close(close_join_group)
                .build(k, layer);
        }
        JoinGroupPhase::Preview { preview } => {
            let mut body = col()
                .w_full()
                .gap(10.0)
                .child(
                    text(preview.subject.clone())
                        .key("join-group-preview-name")
                        .font(typo::HEADING)
                        .color(t.text)
                        .wrap()
                        .w_full(),
                )
                .child(
                    text(format!(
                        "{} participant{}",
                        preview.participant_count,
                        if preview.participant_count == 1 { "" } else { "s" }
                    ))
                    .key("join-group-preview-count")
                    .font(typo::UI)
                    .color(t.text_secondary),
                );
            if let Some(description) = preview
                .description
                .clone()
                .filter(|description| !description.trim().is_empty())
            {
                body = body.child(
                    text(description)
                        .key("join-group-preview-description")
                        .font(typo::BODY)
                        .color(t.text)
                        .wrap_anywhere()
                        .w_full(),
                );
            }
            if let Some(created) = preview.created_at {
                body = body.child(
                    text(format!(
                        "Created {}",
                        format_date_divider(created, now_ts())
                    ))
                    .key("join-group-preview-created")
                    .font(typo::CAPTION)
                    .color(t.text_secondary),
                );
            }
            let footer = row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(
                    Button::new("Back")
                        .variant(ButtonVariant::Ghost)
                        .on_press(back_to_join_input)
                        .build(k).with_a11y_actions()
                        .key("join-group-preview-back"),
                )
                .child(
                    Button::new("Join group")
                        .variant(ButtonVariant::Submit)
                        .on_press(follow_group_from_preview)
                        .build(k).with_a11y_actions()
                        .key("join-group-preview-join"),
                );
            Dialog::new("join-group-preview", "Group invite")
                .open(true)
                .width(440.0)
                .fit()
                .body_padded(true)
                .child(body)
                .footer(footer)
                .on_close(close_join_group)
                .build(k, layer);
        }
        JoinGroupPhase::Pending { name, .. } => {
            let body = col().w_full().gap(10.0).child(
                text(format!(
                    "Your request to join \"{name}\" was sent. A group admin needs to approve it."
                ))
                .key("join-group-pending-text")
                .font(typo::BODY)
                .color(t.text)
                .wrap()
                .w_full(),
            );
            let footer = row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(
                    Button::new("Close")
                        .variant(ButtonVariant::Ghost)
                        .on_press(close_join_group)
                        .build(k).with_a11y_actions()
                        .key("join-group-pending-close"),
                )
                .child(
                    Button::new("Cancel request")
                        .variant(ButtonVariant::Danger)
                        .on_press(cancel_pending_join_request)
                        .build(k).with_a11y_actions()
                        .key("join-group-pending-cancel"),
                );
            Dialog::new("join-group-pending", "Request sent")
                .open(true)
                .width(420.0)
                .fit()
                .body_padded(true)
                .child(body)
                .footer(footer)
                .on_close(close_join_group)
                .build(k, layer);
        }
    }
}

pub(super) fn add_participants_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.groups.add_participants_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let group = s.groups.group_info.get(&dialog.chat);
    let query_input = TextInput::new(&dialog.query)
        .placeholder("Search contacts")
        .label("Search contacts")
        .clear_button()
        .plain()
        .text_style(typo::BODY)
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.groups
                .add_participants_dialog
                .as_mut()
                .map(|dialog| &mut dialog.query)
        })
        .on_action(|s: &mut AppUiState, _tx| {
            if let Some(dialog) = s.groups.add_participants_dialog.as_mut() {
                let focused = dialog.query.focused;
                dialog.query = TextEdit::default();
                dialog.query.focused = focused;
            }
        })
        .build(k).with_a11y_actions()
        .key("add-participants-search");
    let contacts = selectable_contacts(
        &s.contacts.contact_directory,
        &dialog.query.text,
        group,
        s.session.own_user_id.as_ref(),
    );
    let list = checklist_list(
        s,
        t,
        contacts,
        &dialog.selected,
        "add-participants-contact",
        SelectionTarget::AddParticipants,
    );
    let mut body = col()
        .w_full()
        .gap(10.0)
        .child(field(t, "Search", query_input).key("add-participants-search-field"));
    if let Some(chips) = selected_chips(
        s,
        t,
        &dialog.selected,
        "add-participants",
        SelectionTarget::AddParticipants,
    ) {
        body = body.child(chips);
    }
    body = body.child(list.key("add-participants-contact-list"));
    if group.is_some_and(|group| group.has_group_history) {
        body = body.child(setting_row(
            t,
            "add-participants-history",
            "Share recent chat history",
            Some("Send recent messages to the people you add"),
            Toggle::new(dialog.share_history).on_toggle(|s: &mut AppUiState| {
                if let Some(dialog) = s.groups.add_participants_dialog.as_mut() {
                    dialog.share_history = !dialog.share_history;
                }
            }),
        ));
    }
    let can_add = !dialog.selected.is_empty();
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_add_participants)
                .build(k).with_a11y_actions()
                .key("add-participants-cancel"),
        )
        .child(
            Button::new("Add")
                .variant(ButtonVariant::Submit)
                .disabled(!can_add)
                .on_press(submit_add_participants)
                .build(k).with_a11y_actions()
                .key("add-participants-submit"),
        );
    Dialog::new("add-participants", "Add participants")
        .open(true)
        .width(440.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(body)
        .footer(footer)
        .on_close(close_add_participants)
        .build(k, layer);
}

pub(super) fn confirm_leave_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(chat) = s.groups.confirm_leave_group.as_ref() else {
        return;
    };
    let k = &t.kit;
    let name = s
        .groups
        .group_info
        .get(chat)
        .map(|group| group.subject.clone())
        .filter(|name| !name.trim().is_empty())
        .or_else(|| {
            s.chat_list
                .chats
                .iter()
                .find(|summary| &summary.id == chat)
                .map(|summary| summary.title.clone())
        })
        .unwrap_or_else(|| "this group".to_owned());
    let pending = s.is_destructive_pending(&crate::ui::state::DestructiveAction::LeaveGroup(
        chat.clone(),
    ));
    let body = col().w_full().gap(8.0).child(
        text(format!(
            "Leave \"{name}\"? You won't receive new messages from this group."
        ))
        .font(typo::BODY)
        .color(t.text)
        .wrap()
        .w_full(),
    );
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .disabled(pending)
                .on_press(close_leave_group)
                .build(k).with_a11y_actions()
                .key("leave-group-cancel"),
        )
        .child(
            Button::new(if pending { "Leaving…" } else { "Leave group" })
                .variant(ButtonVariant::Danger)
                .disabled(pending)
                .on_press(confirm_leave_group)
                .build(k).with_a11y_actions()
                .key("leave-group-confirm"),
        );
    Dialog::new("leave-group", "Leave group")
        .open(true)
        .width(400.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_leave_group)
        .build(k, layer);
}

pub(super) fn confirm_remove_participant_overlay(
    s: &AppUiState,
    t: &WhatsAppTheme,
    layer: &mut Vec<El>,
) {
    let Some((chat, user, name)) = s.groups.confirm_remove_participant.as_ref() else {
        return;
    };
    let k = &t.kit;
    let pending = s.is_destructive_pending(
        &crate::ui::state::DestructiveAction::RemoveGroupParticipant(chat.clone(), user.clone()),
    );
    let body = col().w_full().gap(8.0).child(
        text(format!("Remove {name} from this group?"))
            .font(typo::BODY)
            .color(t.text)
            .wrap()
            .w_full(),
    );
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .disabled(pending)
                .on_press(close_remove_participant)
                .build(k).with_a11y_actions()
                .key("remove-participant-cancel"),
        )
        .child(
            Button::new(if pending { "Removing…" } else { "Remove" })
                .variant(ButtonVariant::Danger)
                .disabled(pending)
                .on_press(confirm_remove_participant)
                .build(k).with_a11y_actions()
                .key("remove-participant-confirm"),
        );
    Dialog::new("remove-participant", "Remove participant")
        .open(true)
        .width(400.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_remove_participant)
        .build(k, layer);
}

fn confirm_remove_participant(s: &mut AppUiState) {
    let Some((chat, user, _)) = s.groups.confirm_remove_participant.as_ref().cloned() else {
        return;
    };
    if !s.begin_destructive(crate::ui::state::DestructiveAction::RemoveGroupParticipant(
        chat.clone(),
        user.clone(),
    )) {
        return;
    }
    apply_participant_action(
        s,
        &chat,
        GroupParticipantAction::Remove,
        std::slice::from_ref(&user),
    );
    s.dispatch(UiCommand::UpdateGroupParticipants {
        chat,
        action: GroupParticipantAction::Remove,
        users: vec![user],
    });
}

pub(super) fn participant_menu_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some((chat, user)) = s.groups.participant_menu.as_ref() else {
        return;
    };
    let Some(group) = s.groups.group_info.get(chat) else {
        return;
    };
    let Some(participant) = group.participants.iter().find(|p| &p.id == user) else {
        return;
    };
    let admin = is_group_admin(s, group);
    let own = is_own_participant(s, participant);
    let target_admin = participant.is_admin || participant.is_super_admin;
    let owner = participant.is_super_admin || group.owner.as_ref() == Some(&participant.id);
    let mut body = col().w_full().gap(2.0);
    let user_message = user.clone();
    body = body.child(menu_action_row(
        t,
        "participant-action-message",
        "Message",
        false,
        move |s| {
            s.groups.participant_menu.close();
            open_dm_with_participant(s, &user_message);
        },
    ));
    if admin && !own {
        if target_admin && !owner {
            let chat = chat.clone();
            let user = user.clone();
            body = body.child(menu_action_row(
                t,
                "participant-action-admin",
                "Dismiss as admin",
                false,
                move |s| {
                    s.groups.participant_menu.close();
                    apply_participant_action(
                        s,
                        &chat,
                        GroupParticipantAction::Demote,
                        std::slice::from_ref(&user),
                    );
                    s.dispatch(UiCommand::UpdateGroupParticipants {
                        chat: chat.clone(),
                        action: GroupParticipantAction::Demote,
                        users: vec![user.clone()],
                    });
                },
            ));
        } else if !target_admin {
            let chat = chat.clone();
            let user = user.clone();
            body = body.child(menu_action_row(
                t,
                "participant-action-admin",
                "Make admin",
                false,
                move |s| {
                    s.groups.participant_menu.close();
                    apply_participant_action(
                        s,
                        &chat,
                        GroupParticipantAction::Promote,
                        std::slice::from_ref(&user),
                    );
                    s.dispatch(UiCommand::UpdateGroupParticipants {
                        chat: chat.clone(),
                        action: GroupParticipantAction::Promote,
                        users: vec![user.clone()],
                    });
                },
            ));
        }
        if !owner {
            let chat = chat.clone();
            let user = user.clone();
            let display_name = user_display_name(s, &user, participant.name.as_deref());
            body = body.child(menu_action_row(
                t,
                "participant-action-remove",
                "Remove from group",
                true,
                move |s| {
                    s.groups.participant_menu.close();
                    s.groups.confirm_remove_participant.open((
                        chat.clone(),
                        user.clone(),
                        display_name.clone(),
                    ));
                },
            ));
        }
    }
    Popover::new("participant-menu")
        .open(true)
        .anchor_key(format!("participant-{}", participant.id))
        .placement(Placement::BottomStart)
        .min_width(200.0)
        .label("Participant actions")
        .on_close(|s: &mut AppUiState| {
            s.groups.participant_menu.close();
        })
        .child(body)
        .build_overlay(&t.kit, layer);
}
