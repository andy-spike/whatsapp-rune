use super::*;

pub fn open_create_group(s: &mut AppUiState) {
    s.close_new_chat();
    let mut name = TextEdit::default();
    name.focused = true;
    s.groups.create_group_dialog.open(CreateGroupDialogState {
        name,
        query: TextEdit::default(),
        avatar_path: None,
        selected: HashSet::new(),
    });
    s.dispatch(UiCommand::LoadContacts);
}

pub fn close_create_group(s: &mut AppUiState) {
    s.groups.create_group_dialog.close();
}

pub fn open_join_group_dialog(s: &mut AppUiState) {
    s.close_new_chat();
    let mut input = TextEdit::default();
    input.focused = true;
    s.groups
        .join_group_dialog
        .open(JoinGroupDialogState {
            input,
            phase: JoinGroupPhase::Input,
        });
}

pub fn close_join_group(s: &mut AppUiState) {
    s.groups.join_group_dialog.close();
}

pub fn open_add_participants(s: &mut AppUiState, chat: ChatId) {
    s.groups.participant_menu.close();
    s.groups
        .add_participants_dialog
        .open(AddParticipantsDialogState {
            chat,
            query: TextEdit::default(),
            selected: HashSet::new(),
            share_history: false,
        });
    s.dispatch(UiCommand::LoadContacts);
}

pub fn close_add_participants(s: &mut AppUiState) {
    s.groups.add_participants_dialog.close();
}

pub fn close_leave_group(s: &mut AppUiState) {
    s.groups.confirm_leave_group.close();
}

pub(super) fn open_create_avatar_picker(tx: &mut Tx) {
    let mut options =
        FileDialogOptions::new().filter("Images", &["jpg", "jpeg", "png", "webp", "gif"]);
    options.title = "Choose group photo".into();
    tx.open_file(options, |s: &mut AppUiState, result, _tx| {
        if s.is_app_lock_locked() {
            return;
        }
        if let Ok(Some(path)) = result
            && let Some(dialog) = s.groups.create_group_dialog.as_mut()
        {
            dialog.avatar_path = Some(path);
        }
    });
}

pub(super) fn open_group_avatar_picker(tx: &mut Tx, chat: ChatId) {
    let mut options =
        FileDialogOptions::new().filter("Images", &["jpg", "jpeg", "png", "webp", "gif"]);
    options.title = "Choose group photo".into();
    tx.open_file(options, move |s: &mut AppUiState, result, _tx| {
        if s.is_app_lock_locked() || s.is_chat_locked_hidden(&chat) {
            return;
        }
        if let Ok(Some(path)) = result {
            s.dispatch(UiCommand::SetGroupAvatar {
                chat: chat.clone(),
                path: Some(path),
            });
        }
    });
}

pub(super) fn submit_create_group(s: &mut AppUiState) {
    let Some(dialog) = s.groups.create_group_dialog.as_ref() else {
        return;
    };
    let subject = dialog.name.text.trim().to_owned();
    let selected = dialog.selected.clone();
    let avatar_path = dialog.avatar_path.clone();
    if subject.is_empty() {
        s.push_toast("Enter a group name", true);
        return;
    }
    if selected.is_empty() {
        s.push_toast("Choose at least one participant", true);
        return;
    }
    let participants = ordered_selected(&s.contacts.contact_directory, &selected);
    s.groups.create_group_dialog.close();
    s.dispatch(UiCommand::CreateGroup {
        subject,
        participants,
        avatar_path,
    });
}

pub(super) fn submit_join_group(s: &mut AppUiState) {
    let Some(dialog) = s.groups.join_group_dialog.as_ref() else {
        return;
    };
    let code_or_url = dialog.input.text.trim().to_owned();
    if code_or_url.is_empty() {
        s.push_toast("Paste an invite link or code", true);
        return;
    }
    s.dispatch(UiCommand::PreviewGroupInvite { code_or_url });
}

pub(super) fn follow_group_from_preview(s: &mut AppUiState) {
    let Some(dialog) = s.groups.join_group_dialog.as_ref() else {
        return;
    };
    let JoinGroupPhase::Preview { preview } = &dialog.phase else {
        return;
    };
    let code_or_url = preview.code.clone();
    s.dispatch(UiCommand::JoinGroupByLink { code_or_url });
}

pub(super) fn back_to_join_input(s: &mut AppUiState) {
    let Some(dialog) = s.groups.join_group_dialog.as_mut() else {
        return;
    };
    dialog.phase = JoinGroupPhase::Input;
}

pub(super) fn cancel_pending_join_request(s: &mut AppUiState) {
    let Some(dialog) = s.groups.join_group_dialog.as_ref() else {
        return;
    };
    let JoinGroupPhase::Pending { chat, .. } = &dialog.phase else {
        return;
    };
    let chat = chat.clone();
    s.dispatch(UiCommand::CancelJoinRequest { chat });
}

pub(super) fn submit_add_participants(s: &mut AppUiState) {
    let Some(dialog) = s.groups.add_participants_dialog.as_ref() else {
        return;
    };
    let chat = dialog.chat.clone();
    let selected = dialog.selected.clone();
    if selected.is_empty() {
        s.push_toast("Choose at least one contact", true);
        return;
    }
    let users = ordered_selected(&s.contacts.contact_directory, &selected);
    let share_history = dialog.share_history
        && s.groups
            .group_info
            .get(&chat)
            .is_some_and(|group| group.has_group_history);
    s.groups.add_participants_dialog.close();
    apply_participant_action(s, &chat, GroupParticipantAction::Add, &users);
    if share_history {
        s.dispatch(UiCommand::AddGroupParticipantsWithHistory { chat, users });
    } else {
        s.dispatch(UiCommand::UpdateGroupParticipants {
            chat,
            action: GroupParticipantAction::Add,
            users,
        });
    }
}

pub(super) fn confirm_leave_group(s: &mut AppUiState) {
    let Some(chat) = s.groups.confirm_leave_group.as_ref().cloned() else {
        return;
    };
    if !s.begin_destructive(crate::ui::state::DestructiveAction::LeaveGroup(chat.clone())) {
        return;
    }
    s.dispatch(UiCommand::LeaveGroup { chat });
}

pub(super) fn save_group_subject(s: &mut AppUiState) {
    let Some(chat) = s.chat.active_chat.id_cloned() else {
        return;
    };
    let subject = s.groups.group_subject_input.text.trim().to_owned();
    if subject.is_empty() {
        s.push_toast("Enter a group name", true);
        return;
    }
    let _ = s.groups.group_subject_editing.step(EditEvent::Stop);
    s.groups.group_subject_input = TextEdit::default();
    update_cached_group(s, &chat, |group| group.subject = subject.clone());
    if let Some(summary) = s.chat_mut(&chat) {
        summary.title = subject.clone();
        summary.initials = initials_of(&subject);
    }
    s.dispatch(UiCommand::SetGroupSubject { chat, subject });
}

pub(super) fn save_group_description(s: &mut AppUiState) {
    let Some(chat) = s.chat.active_chat.id_cloned() else {
        return;
    };
    let raw = s.groups.group_description_input.text.trim().to_owned();
    let description = (!raw.is_empty()).then_some(raw);
    let _ = s.groups.group_description_editing.step(EditEvent::Stop);
    s.groups.group_description_input = TextEdit::default();
    update_cached_group(s, &chat, |group| group.description = description.clone());
    s.dispatch(UiCommand::SetGroupDescription { chat, description });
}

pub(super) fn open_dm_with_participant(s: &mut AppUiState, user: &UserId) {
    let phone = user
        .as_str()
        .strip_suffix("@s.whatsapp.net")
        .map(str::to_owned)
        .or_else(|| {
            s.contacts
                .items
                .get(user)
                .and_then(|contact| contact.phone.clone())
        });
    if let Some(existing) = s
        .chat_list
        .chats
        .iter()
        .find(|chat| {
            chat.id.as_str() == user.as_str()
                || phone
                    .as_ref()
                    .is_some_and(|phone| chat.id.as_str() == format!("{phone}@s.whatsapp.net"))
        })
        .map(|chat| chat.id.clone())
    {
        s.select_chat(existing);
        return;
    }
    let digits: String = phone
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    if digits.is_empty() {
        s.push_toast("Can't message this participant yet", true);
        return;
    }
    s.dispatch(UiCommand::StartChatByPhone { phone: digits });
}


pub fn open_member_label_dialog(s: &mut AppUiState, chat: &ChatId) {
    let current = own_member_label(s, chat).unwrap_or_default();
    let mut input = TextEdit::new(current);
    input.focused = true;
    s.groups
        .member_label_dialog
        .open(MemberLabelDialogState {
            chat: chat.clone(),
            input,
        });
}

pub fn close_member_label_dialog(s: &mut AppUiState) {
    s.groups.member_label_dialog.close();
}

pub fn save_member_label(s: &mut AppUiState) {
    let Some(dialog) = s.groups.member_label_dialog.as_ref() else {
        return;
    };
    let label = dialog.input.text.trim().to_owned();
    if label.chars().count() > 100 {
        s.push_toast("Label must be 100 characters or fewer", true);
        return;
    }
    let Some(dialog) = s.groups.member_label_dialog.take() else {
        return;
    };
    if let Some(group) = s.groups.group_info.get_mut(&dialog.chat)
        && let Some(own) = s
            .session
            .own_user_id
            .as_ref()
            .and_then(|own| group.participants.iter_mut().find(|p| &p.id == own))
    {
        own.label = (!label.is_empty()).then_some(label.clone());
    }
    s.dispatch(UiCommand::SetGroupMemberLabel {
        chat: dialog.chat,
        label,
    });
}
