use rune::{Cursor, El, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, glyphs};

use crate::bridge::UiCommand;
use crate::theme::WhatsAppTheme;
use crate::ui::state::{AppUiState, SettingsEvent};
use crate::ui::typo;

use super::chat_actions::pin_message;
use super::forward::selection_mark;

const PIN_24_HOURS: u32 = 86_400;
const PIN_7_DAYS: u32 = 604_800;
const PIN_30_DAYS: u32 = 2_592_000;

struct Confirm<'a> {
    key: &'a str,
    title: &'a str,
    body: String,
    action: &'a str,
}

fn confirm_dialog(
    t: &WhatsAppTheme,
    layer: &mut Vec<El>,
    c: Confirm,
    cancel: impl Fn(&mut AppUiState) + Clone + 'static,
    confirm: impl Fn(&mut AppUiState) + 'static,
) {
    let k = &t.kit;
    let footer = row()
        .w_full()
        .gap(8.0)
        .child(el().grow(1.0))
        .child(
            el().key(format!("cancel-{}", c.key)).child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(cancel.clone())
                    .build(k),
            ),
        )
        .child(
            el().key(format!("confirm-{}", c.key)).child(
                Button::new(c.action)
                    .variant(ButtonVariant::Danger)
                    .on_press(confirm)
                    .build(k),
            ),
        );
    Dialog::new(format!("confirm-{}-dialog", c.key), c.title)
        .open(true)
        .width(400.0)
        .fit()
        .body_padded(true)
        .child(
            text(c.body)
                .font(typo::UI)
                .color(t.text_secondary)
                .wrap_anywhere()
                .max_lines(5)
                .w_full(),
        )
        .footer(footer)
        .on_close(cancel)
        .build(k, layer);
}

pub(super) fn pin_picker_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some((chat, message_id)) = s.dialogs.pin_picker_for.state().cloned() else {
        return;
    };
    let k = &t.kit;
    let mut options = row().w_full().gap(8.0);
    for (label, key, secs) in [
        ("24 hours", "pin-duration-24h", PIN_24_HOURS),
        ("7 days", "pin-duration-7d", PIN_7_DAYS),
        ("30 days", "pin-duration-30d", PIN_30_DAYS),
        ("Always", "pin-duration-always", 0),
    ] {
        let (chat, message_id) = (chat.clone(), message_id.clone());
        options = options.child(
            el().key(key).grow(1.0).child(
                Button::new(label)
                    .variant(ButtonVariant::Outline)
                    .on_press(move |s: &mut AppUiState| {
                        s.dialogs.pin_picker_for.close();
                        pin_message(s, &chat, &message_id, secs);
                    })
                    .build(k),
            ),
        );
    }
    let footer = row().w_full().gap(8.0).child(el().grow(1.0)).child(
        el().key("pin-cancel").child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| {
                    s.dialogs.pin_picker_for.close();
                })
                .build(k),
        ),
    );
    let body = col()
        .w_full()
        .gap(12.0)
        .child(
            text("How long should this message stay pinned?")
                .font(typo::UI)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        )
        .child(options);
    Dialog::new("pin-message-dialog", "Pin message")
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| {
            s.dialogs.pin_picker_for.close();
        })
        .build(k, layer);
}

pub(super) fn delete_confirm_overlays(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if let Some(chat_id) = s.settings_ui.confirm_delete_chat.state().cloned() {
        let title = s
            .chat_list
            .chats
            .iter()
            .find(|c| c.id == chat_id)
            .map_or_else(|| "this chat".to_owned(), |c| format!("“{}”", c.title));
        confirm_dialog(
            t,
            layer,
            Confirm {
                key: "delete-chat",
                title: "Delete chat?",
                body: format!(
                    "Delete {title} and its message history for you across your linked devices?"
                ),
                action: "Delete chat",
            },
            |s: &mut AppUiState| {
                s.settings_step(SettingsEvent::CancelDeleteChat);
            },
            move |s: &mut AppUiState| {
                s.settings_step(SettingsEvent::CancelDeleteChat);
                s.dispatch(UiCommand::DeleteChat {
                    chat: chat_id.clone(),
                });
            },
        );
    }

    if let Some(chat_id) = s.settings_ui.confirm_clear_chat.state().cloned() {
        let k = &t.kit;
        let title = s
            .chat_list
            .chats
            .iter()
            .find(|c| c.id == chat_id)
            .map_or_else(|| "this chat".to_owned(), |c| format!("“{}”", c.title));
        let delete_starred = s.settings_ui.clear_chat_delete_starred.is_delete();
        let media_only = s.settings_ui.clear_chat_mode.is_media_only();
        let toggle_row = row()
            .key("clear-chat-starred")
            .role("checkbox")
            .label("Also delete starred messages")
            .checked(delete_starred)
            .focusable(true)
            .press_on_return()
            .press_on_down()
            .cursor(Cursor::Pointer)
            .w_full()
            .py(10.0)
            .px(8.0)
            .gap(12.0)
            .center_y()
            .radius(8.0)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(|s: &mut AppUiState| {
                s.settings_step(SettingsEvent::ToggleClearStarred);
            })
            .child(icon(&glyphs::STAR_FILLED, 18.0).color(t.text_secondary))
            .child(
                text("Also delete starred messages")
                    .font(typo::UI)
                    .color(t.text)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0),
            )
            .child(selection_mark(delete_starred, t));
        let media_toggle = row()
            .key("clear-chat-media-only")
            .role("checkbox")
            .label("Media only")
            .checked(media_only)
            .focusable(true)
            .press_on_return()
            .press_on_down()
            .cursor(Cursor::Pointer)
            .w_full()
            .py(10.0)
            .px(8.0)
            .gap(12.0)
            .center_y()
            .radius(8.0)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(|s: &mut AppUiState| s.toggle_clear_media_only())
            .child(icon(&glyphs::FILE_IMAGE, 18.0).color(t.text_secondary))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(1.0)
                    .child(text("Media only").font(typo::UI).color(t.text))
                    .child(
                        text("Delete downloaded files and keep the messages")
                            .font(typo::CAPTION)
                            .color(t.text_secondary),
                    ),
            )
            .child(selection_mark(media_only, t));
        let cached = s.storage.cached_chat_files(&chat_id).cloned();
        let media_summary = if media_only {
            match &cached {
                None => Some((
                    "Checking downloaded media…".to_owned(),
                    format!(
                        "{} · 0 B",
                        crate::ui::format::pluralize(0, "file", "files")
                    ),
                )),
                Some(files) if files.files.is_empty() => Some((
                    "No downloaded media in this chat.".to_owned(),
                    format!(
                        "{} · 0 B",
                        crate::ui::format::pluralize(0, "file", "files")
                    ),
                )),
                Some(files) => {
                    let count = files.files.len();
                    let size: u64 = files.files.iter().map(|file| file.size_bytes).sum();
                    let irreplaceable =
                        files.files.iter().filter(|file| file.irreplaceable).count();
                    let mut detail = format!(
                        "{} · {}",
                        crate::ui::format::pluralize(count as u64, "file", "files"),
                        crate::ui::format::format_file_size(size)
                    );
                    if irreplaceable > 0 {
                        detail.push_str(&format!(
                            " · {irreplaceable} can't download again"
                        ));
                    }
                    Some((
                        "Messages stay in the chat as \"Download again\" or \"Media deleted\"."
                            .to_owned(),
                        detail,
                    ))
                }
            }
        } else {
            None
        };
        let can_clear_media = cached
            .as_ref()
            .is_some_and(|files| !files.files.is_empty());
        let confirm_disabled = media_only && !can_clear_media;
        let footer = row()
            .w_full()
            .gap(8.0)
            .child(el().grow(1.0))
            .child(
                el().key("cancel-clear-chat").child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppUiState| s.cancel_clear_chat())
                        .build(k),
                ),
            )
            .child(
                el().key("confirm-clear-chat").child(
                    Button::new(if media_only { "Delete media" } else { "Clear chat" })
                        .variant(ButtonVariant::Danger)
                        .disabled(confirm_disabled)
                        .on_press(move |s: &mut AppUiState| {
                            let chat = s.settings_ui.confirm_clear_chat.state().cloned();
                            let media_only = s.settings_ui.clear_chat_mode.is_media_only();
                            s.cancel_clear_chat();
                            if let Some(chat) = chat {
                                if media_only {
                                    s.request_clear_chat_media(chat);
                                } else {
                                    s.dispatch(UiCommand::ClearChat {
                                        chat,
                                        delete_starred,
                                    });
                                }
                            }
                        })
                        .build(k),
                ),
            );
        let mut body = col()
            .w_full()
            .gap(12.0)
            .child(
                text(if media_only {
                    format!(
                        "Delete downloaded media in {title}? Messages stay in the chat and can be downloaded again when available."
                    )
                } else {
                    format!(
                        "Clear all messages in {title} for you across your linked devices?"
                    )
                })
                .font(typo::UI)
                .color(t.text_secondary)
                .wrap_anywhere()
                .w_full(),
            )
            .child(media_toggle);
        if media_only {
            if let Some((copy, detail)) = media_summary {
                body = body.child(
                    col()
                        .w_full()
                        .key("clear-chat-media-summary")
                        .gap(2.0)
                        .px(8.0)
                        .child(
                            text(detail)
                                .font(typo::CAPTION_STRONG)
                                .color(t.text)
                                .key("clear-chat-media-count"),
                        )
                        .child(
                            text(copy)
                                .font(typo::CAPTION)
                                .color(t.text_secondary)
                                .wrap()
                                .w_full(),
                        ),
                );
            }
        } else {
            body = body.child(toggle_row);
        }
        Dialog::new("confirm-clear-chat", "Clear chat?")
            .open(true)
            .width(420.0)
            .fit()
            .body_padded(true)
            .child(body)
            .footer(footer)
            .on_close(|s: &mut AppUiState| s.cancel_clear_chat())
            .build(k, layer);
    }

    if let Some((chat_id, msg_id)) = s.settings_ui.confirm_delete_for_everyone.state().cloned() {
        confirm_dialog(
            t,
            layer,
            Confirm {
                key: "delete-msg",
                title: "Delete for everyone?",
                body: "This message will be removed for everyone in this chat.".to_owned(),
                action: "Delete for everyone",
            },
            |s: &mut AppUiState| {
                s.settings_step(SettingsEvent::CancelDeleteForEveryone);
            },
            move |s: &mut AppUiState| {
                s.settings_step(SettingsEvent::CancelDeleteForEveryone);
                s.dispatch(UiCommand::DeleteMessage {
                    chat: chat_id.clone(),
                    message_id: msg_id.clone(),
                    for_everyone: true,
                });
            },
        );
    }

    if let Some((chat_id, msg_ids)) = s
        .settings_ui
        .confirm_bulk_delete_for_everyone
        .state()
        .cloned()
    {
        confirm_dialog(
            t,
            layer,
            Confirm {
                key: "delete-bulk",
                title: "Delete for everyone?",
                body: format!(
                    "{} selected {} removed for everyone in this chat.",
                    msg_ids.len(),
                    if msg_ids.len() == 1 {
                        "message will be"
                    } else {
                        "messages will be"
                    }
                ),
                action: "Delete for everyone",
            },
            |s: &mut AppUiState| {
                s.settings_step(SettingsEvent::CancelBulkDelete);
            },
            move |s: &mut AppUiState| {
                let _ = (&chat_id, &msg_ids);
                s.confirm_delete_selected_for_everyone();
            },
        );
    }
}
