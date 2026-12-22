use super::*;
use crate::domain::ScheduledMessageItem;
use crate::ui::format::{encode_mentions, format_local_datetime_input, format_scheduled_time};
use crate::ui::state::PendingSchedule;

pub fn open_schedule_dialog(s: &mut AppUiState) {
    let Some(_) = s.chat.active_chat.id() else {
        return;
    };
    if s.composer.composer_draft.text.trim().is_empty() {
        return;
    }
    s.composer_step(ComposerEvent::CloseAttachMenu);
    s.composer_step(ComposerEvent::CloseEmojiPicker);
    let when = format_local_datetime_input(now_ts().saturating_add(3_600));
    let mut edit = TextEdit::new(when);
    edit.focused = true;
    s.scheduled
        .schedule_dialog
        .open(ScheduleSendDialogState {
            when: edit,
            error: None,
        });
}

pub fn close_schedule_dialog(s: &mut AppUiState) {
    s.scheduled.schedule_dialog.close();
}

pub fn open_scheduled_list(s: &mut AppUiState) {
    let Some(chat) = s.chat.active_chat.id_cloned() else {
        return;
    };
    s.scheduled.list_dialog.open(chat);
    s.dispatch(UiCommand::LoadScheduledMessages);
}

pub fn close_scheduled_list(s: &mut AppUiState) {
    s.scheduled.list_dialog.close();
}

pub(super) fn submit_schedule_dialog(s: &mut AppUiState) {
    let Some(chat) = s.chat.active_chat.id_cloned() else {
        return;
    };
    let Some(dialog) = s.scheduled.schedule_dialog.as_ref() else {
        return;
    };
    let Some(send_at) = parse_local_datetime(&dialog.when.text) else {
        if let Some(dialog) = s.scheduled.schedule_dialog.as_mut() {
            dialog.error = Some("Enter a time as YYYY-MM-DD HH:MM".into());
        }
        return;
    };
    if send_at <= now_ts() {
        if let Some(dialog) = s.scheduled.schedule_dialog.as_mut() {
            dialog.error = Some("Choose a time in the future".into());
        }
        return;
    }
    let body = s.composer.composer_draft.text.trim().to_owned();
    if body.is_empty() {
        close_schedule_dialog(s);
        return;
    }
    let (text, mentions) = encode_mentions(&body, &s.composer.composer_mentions);
    let (reply_to, reply_chat) = s
        .composer
        .reply()
        .cloned()
        .map_or((None, None), |quote| (Some(quote.message_id), quote.remote_jid));
    s.scheduled.pending = Some(PendingSchedule {
        chat: chat.clone(),
        draft_text: body,
    });
    close_schedule_dialog(s);
    s.dispatch(UiCommand::ScheduleMessage {
        chat,
        text,
        send_at,
        reply_to,
        reply_chat,
        mentions,
    });
}

fn quick_choice(
    label: &str,
    key: &str,
    seconds: i64,
    t: &WhatsAppTheme,
) -> El {
    let target = now_ts().saturating_add(seconds);
    let value = format_local_datetime_input(target);
    let ink = t.text_secondary;
    el().key(format!("schedule-quick-{key}"))
        .h(28.0)
        .px(10.0)
        .center_y()
        .radius(14.0)
        .fill(t.text.alpha(0.05))
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(move |s: &mut AppUiState| {
            if let Some(dialog) = s.scheduled.schedule_dialog.as_mut() {
                dialog.when = TextEdit::new(value.clone());
                dialog.error = None;
            }
        })
        .child(text(label).font(typo::CAPTION_STRONG).color(ink))
}

pub(super) fn schedule_dialog_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.scheduled.schedule_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let when = TextInput::new(&dialog.when)
        .placeholder("2026-12-22 18:00")
        .label("Send at")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.scheduled
                .schedule_dialog
                .as_mut()
                .map(|dialog| &mut dialog.when)
        })
        .on_submit(|s: &mut AppUiState, _tx| submit_schedule_dialog(s))
        .build(k)
        .key("schedule-dialog-when");
    let presets = row()
        .w_full()
        .gap(6.0)
        .flex_wrap()
        .child(quick_choice("In 1 hour", "1h", 3_600, t))
        .child(quick_choice("In 3 hours", "3h", 10_800, t))
        .child(quick_choice("Tomorrow 9:00", "tomorrow", 15 * 3_600, t));
    let preview = s.composer.composer_draft.text.trim();
    let preview_text = if preview.chars().count() > 120 {
        format!("{}…", preview.chars().take(120).collect::<String>())
    } else {
        preview.to_owned()
    };
    let mut body = col()
        .w_full()
        .gap(12.0)
        .child(
            text(preview_text)
                .font(typo::BODY)
                .color(t.text)
                .wrap()
                .w_full(),
        )
        .child(field(t, "Send at (YYYY-MM-DD HH:MM)", when))
        .child(presets)
        .child(
            text("Only text messages can be scheduled. WhatsApp will send it at that time.")
                .font(typo::META)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        );
    if let Some(error) = &dialog.error {
        body = body.child(
            text(error.clone())
                .font(typo::CAPTION)
                .color(t.danger)
                .wrap()
                .w_full(),
        );
    }
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_schedule_dialog)
                .build(k)
                .key("schedule-dialog-cancel"),
        )
        .child(
            Button::new("Schedule")
                .variant(ButtonVariant::Submit)
                .on_press(submit_schedule_dialog)
                .build(k)
                .key("schedule-dialog-submit"),
        );
    Dialog::new("schedule-send-dialog", "Schedule send")
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_schedule_dialog)
        .build(k, layer);
}

fn scheduled_row(item: &ScheduledMessageItem, t: &WhatsAppTheme) -> El {
    let chat = item.chat_id.clone();
    let id = item.id.clone();
    let preview = if item.preview.chars().count() > 140 {
        format!("{}…", item.preview.chars().take(140).collect::<String>())
    } else {
        item.preview.clone()
    };
    let publishing = item.state.is_publishing();
    let unconfirmed = item.state.is_unconfirmed();
    let ink = if unconfirmed { t.danger } else { t.accent };
    let mut info = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(format_scheduled_time(item.send_at))
                .font(typo::CAPTION_STRONG)
                .color(ink)
                .truncate(),
        );
    if unconfirmed {
        info = info.child(
            text("Couldn't confirm. It may still be sent.")
                .font(typo::CAPTION)
                .color(t.danger)
                .wrap()
                .w_full(),
        );
    } else if publishing {
        info = info.child(
            text("Scheduling…")
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        );
    }
    info = info.child(
        text(preview)
            .font(typo::BODY)
            .color(t.text)
            .wrap()
            .w_full(),
    );
    row()
        .key(format!("scheduled-row-{}", item.id))
        .w_full()
        .gap(10.0)
        .center_y()
        .py(6.0)
        .child(info)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .disabled(publishing)
                .on_press(move |s: &mut AppUiState| {
                    s.dispatch(UiCommand::CancelScheduledMessage {
                        chat: chat.clone(),
                        id: id.clone(),
                    });
                })
                .build(&t.kit)
                .key(format!("scheduled-cancel-{}", item.id)),
        )
}

pub(super) fn scheduled_list_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(chat) = s.scheduled.list_dialog.state() else {
        return;
    };
    let k = &t.kit;
    let items = s.scheduled_for(chat);
    let mut list = col().key("scheduled-list").w_full().gap(4.0);
    if items.is_empty() {
        list = list.child(
            text("No scheduled messages in this chat")
                .font(typo::UI)
                .color(t.text_secondary),
        );
    }
    for item in items {
        list = list.child(scheduled_row(item, t));
    }
    let footer = row().w_full().gap(8.0).child(el().grow(1.0)).child(
        Button::new("Done")
            .variant(ButtonVariant::Ghost)
            .on_press(close_scheduled_list)
            .build(k)
            .key("scheduled-list-close"),
    );
    Dialog::new("scheduled-messages", "Scheduled messages")
        .open(true)
        .width(440.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(list)
        .footer(footer)
        .on_close(close_scheduled_list)
        .build(k, layer);
}
