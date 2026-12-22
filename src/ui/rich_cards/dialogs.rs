use super::*;

pub fn open_poll_dialog(s: &mut AppUiState) {
    if s.chat.active_chat.is_none() {
        return;
    }
    s.composer_step(ComposerEvent::CloseAttachMenu);
    s.composer_step(ComposerEvent::CloseEmojiPicker);
    let mut question = TextEdit::default();
    question.focused = true;
    s.composer_step(ComposerEvent::OpenPollDialog(PollDialogState {
        question,
        options: vec![TextEdit::default(), TextEdit::default()],
        multiple: false,
        is_quiz: false,
        correct_option: None,
    }));
}

pub fn close_poll_dialog(s: &mut AppUiState) {
    s.composer_step(ComposerEvent::ClosePollDialog);
}

pub fn open_event_dialog(s: &mut AppUiState) {
    if s.chat.active_chat.is_none() {
        return;
    }
    s.composer_step(ComposerEvent::CloseAttachMenu);
    s.composer_step(ComposerEvent::CloseEmojiPicker);
    let mut name = TextEdit::default();
    name.focused = true;
    s.composer_step(ComposerEvent::OpenEventDialog(EventDialogState {
        name,
        description: TextEdit::default(),
        start: TextEdit::default(),
        end: TextEdit::default(),
        location: TextEdit::default(),
        join_link: TextEdit::default(),
        extra_guests_allowed: false,
    }));
}

pub fn close_event_dialog(s: &mut AppUiState) {
    s.composer_step(ComposerEvent::CloseEventDialog);
}

pub fn open_contact_dialog(s: &mut AppUiState) {
    if s.chat.active_chat.is_none() {
        return;
    }
    s.composer_step(ComposerEvent::CloseAttachMenu);
    s.composer_step(ComposerEvent::CloseEmojiPicker);
    let mut display_name = TextEdit::default();
    display_name.focused = true;
    s.composer_step(ComposerEvent::OpenContactDialog(ContactDialogState {
        display_name,
        phone: TextEdit::default(),
    }));
}

pub fn close_contact_dialog(s: &mut AppUiState) {
    s.composer_step(ComposerEvent::CloseContactDialog);
}

pub(super) fn submit_poll_dialog(s: &mut AppUiState) {
    let Some(chat) = s.chat.active_chat.id_cloned() else {
        return;
    };
    let Some(dialog) = s.composer.create_poll_dialog.as_ref() else {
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
        .collect();
    if options.len() < 2 {
        s.push_toast("Add at least two options", true);
        return;
    }
    if options.iter().any(|option| option.is_empty()) {
        s.push_toast("Fill in every option or remove it", true);
        return;
    }
    let unique: HashSet<&str> = options.iter().map(String::as_str).collect();
    if unique.len() != options.len() {
        s.push_toast("Poll options must be unique", true);
        return;
    }
    let correct_option = if dialog.is_quiz {
        let Some(index) = dialog.correct_option.filter(|index| *index < options.len()) else {
            s.push_toast("Pick the correct answer", true);
            return;
        };
        Some(index)
    } else {
        None
    };
    let selectable_count = if dialog.is_quiz {
        1
    } else if dialog.multiple {
        options.len() as u32
    } else {
        1
    };
    s.composer_step(ComposerEvent::ClosePollDialog);
    s.prepare_for_send(&chat);
    s.dispatch(UiCommand::CreatePoll {
        chat,
        question,
        options,
        selectable_count,
        correct_option,
    });
}

pub(crate) fn parse_local_datetime(input: &str) -> Option<i64> {
    let words: Vec<&str> = input.split_whitespace().collect();
    let normalized = if words.len() == 1 {
        words[0].replace('T', " ")
    } else {
        words.join(" ")
    };
    let normalized = normalized.trim();
    if normalized.is_empty() {
        return None;
    }
    let pattern = if normalized.matches('T').count() == 1 {
        "%Y-%m-%dT%H:%M"
    } else if normalized.matches(' ').count() == 1 {
        "%Y-%m-%d %H:%M"
    } else {
        "%Y-%m-%d"
    };
    let datetime = jiff::civil::DateTime::strptime(pattern, normalized).ok()?;
    let zoned = datetime
        .to_zoned_datetime(jiff::tz::TimeZone::system())
        .ok()?;
    Some(zoned.timestamp().as_second())
}

fn trimmed_edit(edit: &TextEdit) -> Option<String> {
    let value = edit.text.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

pub(super) fn submit_event_dialog(s: &mut AppUiState) {
    let Some(chat) = s.chat.active_chat.id_cloned() else {
        return;
    };
    let Some(dialog) = s.composer.create_event_dialog.as_ref() else {
        return;
    };
    let name = dialog.name.text.trim().to_owned();
    if name.is_empty() {
        s.push_toast("Enter a name for the event", true);
        return;
    }
    let Some(start_time) = parse_local_datetime(&dialog.start.text) else {
        s.push_toast("Enter the start as YYYY-MM-DD HH:MM", true);
        return;
    };
    let end_input = dialog.end.text.trim();
    let end_time = if end_input.is_empty() {
        None
    } else {
        let Some(end) = parse_local_datetime(end_input) else {
            s.push_toast("Enter the end as YYYY-MM-DD HH:MM", true);
            return;
        };
        if end <= start_time {
            s.push_toast("The event must end after it starts", true);
            return;
        }
        Some(end)
    };
    let description = trimmed_edit(&dialog.description);
    let location_name = trimmed_edit(&dialog.location);
    let join_link = trimmed_edit(&dialog.join_link);
    let extra_guests_allowed = dialog.extra_guests_allowed;
    s.composer_step(ComposerEvent::CloseEventDialog);
    s.prepare_for_send(&chat);
    s.dispatch(UiCommand::CreateEvent {
        chat,
        name,
        description,
        start_time,
        end_time,
        location_name,
        join_link,
        extra_guests_allowed,
    });
}

pub(super) fn submit_contact_dialog(s: &mut AppUiState) {
    let Some(chat) = s.chat.active_chat.id_cloned() else {
        return;
    };
    let Some(dialog) = s.composer.create_contact_dialog.as_ref() else {
        return;
    };
    let display_name = dialog.display_name.text.trim().to_owned();
    if display_name.is_empty() {
        s.push_toast("Enter a name for the contact", true);
        return;
    }
    let phone: String = dialog
        .phone
        .text
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    if !(7..=15).contains(&phone.len()) {
        s.push_toast("Enter the phone number with its country code", true);
        return;
    }
    s.composer_step(ComposerEvent::CloseContactDialog);
    s.prepare_for_send(&chat);
    s.dispatch(UiCommand::SendContactCard {
        chat,
        display_name,
        phone,
    });
}

pub fn overlays(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    poll_dialog_overlay(s, t, layer);
    event_dialog_overlay(s, t, layer);
    contact_dialog_overlay(s, t, layer);
    super::interactive_dialogs::interactive_overlays(s, t, layer);
    super::location_dialog::location_dialog_overlay(s, t, layer);
    super::schedule_dialog_overlay(s, t, layer);
    super::scheduled_list_overlay(s, t, layer);
}
