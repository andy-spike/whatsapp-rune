use super::*;

pub fn open_join_channel_dialog(s: &mut AppUiState) {
    let mut input = TextEdit::default();
    input.focused = true;
    s.channels
        .channel_join_dialog
        .open(ChannelJoinDialogState { input });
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
    s.channels.channel_join_dialog.close();
    s.dispatch(UiCommand::JoinChannelByInvite { invite });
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
    let Some(channel) = s.channels.confirm_leave_channel.take() else {
        return;
    };
    s.dispatch(UiCommand::LeaveChannel { channel });
}

pub(super) fn confirm_delete_channel(s: &mut AppUiState) {
    let Some(channel) = s.channels.confirm_delete_channel.take() else {
        return;
    };
    s.dispatch(UiCommand::DeleteChannel { channel });
}
