use super::*;

pub fn open_join_channel_dialog(s: &mut AppUiState) {
    let mut input = TextEdit::default();
    input.focused = true;
    s.channels.channel_join_dialog.open(ChannelJoinDialogState {
        input,
        phase: ChannelJoinPhase::Input,
    });
}

pub fn close_join_channel_dialog(s: &mut AppUiState) {
    s.channels.channel_join_dialog.close();
}

pub fn open_create_channel_dialog(s: &mut AppUiState) {
    let mut name = TextEdit::default();
    name.focused = true;
    s.channels
        .channel_editor_dialog
        .open(ChannelEditorDialogState {
            target: ChannelEditorTarget::New,
            name,
            description: TextEdit::default(),
        });
}

pub fn open_edit_channel_dialog(s: &mut AppUiState, channel: &ChatId) {
    let Some(summary) = s
        .channels
        .items
        .iter()
        .find(|summary| &summary.id == channel)
    else {
        return;
    };
    let mut name = TextEdit::new(summary.name.clone());
    name.focused = true;
    s.channels
        .channel_editor_dialog
        .open(ChannelEditorDialogState {
            target: ChannelEditorTarget::Existing(channel.clone()),
            name,
            description: TextEdit::new(summary.description.clone().unwrap_or_default()),
        });
}

pub fn close_channel_editor(s: &mut AppUiState) {
    s.channels.channel_editor_dialog.close();
}

pub fn open_channel_poll_dialog(s: &mut AppUiState) {
    if s.channels.selected_channel.is_none() {
        s.push_toast("Select a channel first", true);
        return;
    }
    let mut question = TextEdit::default();
    question.focused = true;
    s.channels.channel_poll_dialog.open(ChannelPollDialogState {
        question,
        options: vec![TextEdit::default(), TextEdit::default()],
        multiple: false,
    });
}

pub fn close_channel_poll_dialog(s: &mut AppUiState) {
    s.channels.channel_poll_dialog.close();
}

pub fn close_leave_channel(s: &mut AppUiState) {
    s.channels.confirm_leave_channel.close();
}

pub fn close_delete_channel(s: &mut AppUiState) {
    s.channels.confirm_delete_channel.close();
}

pub(super) fn submit_join_channel(s: &mut AppUiState) {
    let Some(dialog) = s.channels.channel_join_dialog.as_ref() else {
        return;
    };
    let invite = dialog.input.text.trim().to_owned();
    if invite.is_empty() {
        s.push_toast("Paste a channel invite link or code", true);
        return;
    }
    s.dispatch(UiCommand::PreviewChannelInvite { invite });
}

pub(super) fn follow_channel_from_preview(s: &mut AppUiState) {
    let Some(dialog) = s.channels.channel_join_dialog.as_ref() else {
        return;
    };
    let ChannelJoinPhase::Preview { preview } = &dialog.phase else {
        return;
    };
    let invite = preview.code.clone();
    s.channels.channel_join_dialog.close();
    s.dispatch(UiCommand::JoinChannelByInvite { invite });
}

pub(super) fn back_to_join_channel_input(s: &mut AppUiState) {
    let Some(dialog) = s.channels.channel_join_dialog.as_mut() else {
        return;
    };
    dialog.phase = ChannelJoinPhase::Input;
}

pub(super) fn submit_channel_editor(s: &mut AppUiState) {
    let Some(dialog) = s.channels.channel_editor_dialog.as_ref() else {
        return;
    };
    let name = dialog.name.text.trim().to_owned();
    if name.is_empty() {
        s.push_toast("Enter a channel name", true);
        return;
    }
    let description = dialog.description.text.trim().to_owned();
    let target = dialog.target.chat().cloned();
    s.channels.channel_editor_dialog.close();
    match target {
        Some(channel) => {
            s.dispatch(UiCommand::UpdateChannel {
                channel,
                name: Some(name),
                description: Some(description),
            });
        }
        None => {
            s.dispatch(UiCommand::CreateChannel {
                name,
                description: (!description.is_empty()).then_some(description),
            });
        }
    }
}

pub(super) fn submit_channel_poll(s: &mut AppUiState) {
    let Some(dialog) = s.channels.channel_poll_dialog.as_ref() else {
        return;
    };
    let Some(channel) = s.channels.selected_channel.selected().cloned() else {
        s.push_toast("Select a channel first", true);
        return;
    };
    let question = dialog.question.text.trim().to_owned();
    if question.is_empty() {
        s.push_toast("Enter a question for the poll", true);
        return;
    }
    let options: Vec<String> = dialog
        .options
        .iter()
        .map(|option| option.text.trim().to_owned())
        .filter(|option| !option.is_empty())
        .collect();
    if options.len() < 2 {
        s.push_toast("Add at least two options", true);
        return;
    }
    if options.len() > 12 {
        s.push_toast("Add at most 12 options", true);
        return;
    }
    let max_selections = if dialog.multiple { 0 } else { 1 };
    s.channels.channel_poll_dialog.close();
    s.dispatch(UiCommand::SendChannelPoll {
        channel,
        question,
        options,
        max_selections,
    });
}

pub(super) fn submit_channel_text(s: &mut AppUiState) {
    let Some(channel) = s.channels.selected_channel.selected().cloned() else {
        return;
    };
    let text = s.channels.channel_draft.text.trim().to_owned();
    if text.is_empty() {
        s.push_toast("Write a post first", true);
        return;
    }
    s.channels.channel_draft = TextEdit::default();
    s.dispatch(UiCommand::SendChannelText { channel, text });
}

pub(super) fn confirm_leave_channel(s: &mut AppUiState) {
    let Some(channel) = s.channels.confirm_leave_channel.as_ref().cloned() else {
        return;
    };
    if !s.begin_destructive(crate::ui::state::DestructiveAction::LeaveChannel(
        channel.clone(),
    )) {
        return;
    }
    s.dispatch(UiCommand::LeaveChannel { channel });
}

pub(super) fn confirm_delete_channel(s: &mut AppUiState) {
    let Some(channel) = s.channels.confirm_delete_channel.take() else {
        return;
    };
    s.dispatch(UiCommand::DeleteChannel { channel });
}


pub fn open_channel_followers(s: &mut AppUiState, channel: ChatId) {
    s.channels.channel_info_dialog.close();
    s.channels
        .channel_followers_load
        .insert(channel.clone(), LoadState::Loading);
    s.channels
        .channel_followers_dialog
        .open(ChannelFollowersDialogState {
            channel: channel.clone(),
            query: TextEdit::default(),
        });
    s.dispatch(UiCommand::LoadChannelFollowers { channel });
}

pub fn close_channel_followers(s: &mut AppUiState) {
    s.channels.channel_followers_dialog.close();
}

pub fn open_channel_admins(s: &mut AppUiState, channel: ChatId) {
    s.channels.channel_info_dialog.close();
    s.channels
        .channel_admin_info_load
        .insert(channel.clone(), LoadState::Loading);
    s.channels
        .channel_followers_load
        .insert(channel.clone(), LoadState::Loading);
    s.channels
        .channel_admins_dialog
        .open(ChannelAdminsDialogState {
            channel: channel.clone(),
            query: TextEdit::default(),
        });
    s.dispatch(UiCommand::LoadChannelAdminInfo {
        channel: channel.clone(),
    });
    s.dispatch(UiCommand::LoadChannelFollowers { channel });
}

pub fn close_channel_admins(s: &mut AppUiState) {
    s.channels.channel_admins_dialog.close();
}

pub fn request_demote_channel_admin(
    s: &mut AppUiState,
    channel: ChatId,
    user: UserId,
    name: String,
) {
    s.channels
        .confirm_demote_admin
        .open((channel, user, name));
}

pub fn close_demote_channel_admin(s: &mut AppUiState) {
    s.channels.confirm_demote_admin.close();
}

pub(super) fn confirm_demote_channel_admin(s: &mut AppUiState) {
    let Some((channel, user, _)) = s.channels.confirm_demote_admin.as_ref().cloned() else {
        return;
    };
    if !s.begin_destructive(
        crate::ui::state::DestructiveAction::DemoteChannelAdmin(channel.clone(), user.clone()),
    ) {
        return;
    }
    s.dispatch(UiCommand::DemoteChannelAdmin { channel, user });
}

pub fn open_transfer_channel_ownership(
    s: &mut AppUiState,
    channel: ChatId,
    user: UserId,
    user_name: String,
) {
    let Some(summary) = s
        .channels
        .items
        .iter()
        .find(|summary| summary.id == channel)
    else {
        return;
    };
    let mut confirmation = TextEdit::default();
    confirmation.focused = true;
    s.channels
        .channel_transfer_dialog
        .open(ChannelTransferDialogState {
            channel,
            user,
            user_name,
            expected_name: summary.name.clone(),
            confirmation,
        });
}

pub fn close_transfer_channel_ownership(s: &mut AppUiState) {
    s.channels.channel_transfer_dialog.close();
}

pub(super) fn submit_transfer_channel_ownership(s: &mut AppUiState) {
    let Some(dialog) = s.channels.channel_transfer_dialog.as_ref() else {
        return;
    };
    if dialog.confirmation.text.trim() != dialog.expected_name.trim() {
        s.push_toast("Type the channel name exactly to confirm", true);
        return;
    }
    let Some(dialog) = s.channels.channel_transfer_dialog.as_ref() else {
        return;
    };
    let channel = dialog.channel.clone();
    let user = dialog.user.clone();
    if !s.begin_destructive(
        crate::ui::state::DestructiveAction::TransferChannelOwnership(
            channel.clone(),
            user.clone(),
        ),
    ) {
        return;
    }
    s.dispatch(UiCommand::TransferChannelOwnership { channel, user });
}

pub fn open_edit_channel_post(s: &mut AppUiState, channel: ChatId, server_id: u64, text: String) {
    let mut input = TextEdit::new(text);
    input.focused = true;
    s.channels
        .channel_edit_post_dialog
        .open(ChannelEditPostDialogState {
            channel,
            server_id,
            text: input,
        });
}

pub fn close_edit_channel_post(s: &mut AppUiState) {
    s.channels.channel_edit_post_dialog.close();
}

pub(super) fn submit_edit_channel_post(s: &mut AppUiState) {
    let Some(dialog) = s.channels.channel_edit_post_dialog.as_ref() else {
        return;
    };
    let text = dialog.text.text.trim().to_owned();
    if text.is_empty() {
        s.push_toast("Write a post first", true);
        return;
    }
    let Some(dialog) = s.channels.channel_edit_post_dialog.take() else {
        return;
    };
    s.dispatch(UiCommand::EditChannelPost {
        channel: dialog.channel,
        server_id: dialog.server_id,
        text,
    });
}

pub fn open_channel_media_dialog(s: &mut AppUiState) {
    let Some(channel) = s.channels.selected_channel.selected().cloned() else {
        s.push_toast("Select a channel first", true);
        return;
    };
    s.channels
        .channel_media_dialog
        .open(ChannelMediaDialogState {
            channel,
            path: None,
            caption: TextEdit::default(),
        });
}

pub fn close_channel_media_dialog(s: &mut AppUiState) {
    s.channels.channel_media_dialog.close();
}

pub(super) fn submit_channel_media(s: &mut AppUiState) {
    let Some(dialog) = s.channels.channel_media_dialog.as_ref() else {
        return;
    };
    let Some(path) = dialog.path.clone() else {
        s.push_toast("Choose a photo or video", true);
        return;
    };
    let caption = dialog.caption.text.trim().to_owned();
    let caption = (!caption.is_empty()).then_some(caption);
    let Some(dialog) = s.channels.channel_media_dialog.take() else {
        return;
    };
    s.dispatch(UiCommand::SendChannelMedia {
        channel: dialog.channel,
        path,
        caption,
    });
}
