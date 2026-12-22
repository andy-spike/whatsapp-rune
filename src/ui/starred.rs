use rune::{Cursor, El, ScrollSpec, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, IconButton, IconButtonVariant, ScrollBar, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{ChatId, MessageId, MessageItem};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{
    format_date_divider, format_jid_phone, format_time, now_ts, phone_display,
};
use crate::ui::state::AppUiState;
use crate::ui::typo;

pub const STARRED_LIMIT: usize = 200;

pub fn open_starred(s: &mut AppUiState, chat: Option<ChatId>) {
    s.open_starred(chat);
}

pub fn close_starred(s: &mut AppUiState) {
    s.close_starred();
}

fn chat_title(s: &AppUiState, chat: &ChatId) -> String {
    s.chat_list
        .chats
        .iter()
        .find(|summary| &summary.id == chat)
        .map(|summary| summary.title.clone())
        .unwrap_or_else(|| chat.to_string())
}

fn sender_label(msg: &MessageItem) -> String {
    if msg.outgoing {
        "You".to_owned()
    } else if msg.sender_name.trim().is_empty() {
        format_jid_phone(msg.sender_id.as_str()).unwrap_or_else(|| {
            msg.sender_id
                .as_str()
                .split('@')
                .next()
                .unwrap_or("")
                .to_owned()
        })
    } else {
        phone_display(&msg.sender_name)
    }
}

fn timestamp_label(msg: &MessageItem, now: i64) -> String {
    format!(
        "{} · {}",
        format_date_divider(msg.timestamp, now),
        format_time(msg.timestamp)
    )
}

fn unstar(s: &mut AppUiState, chat: ChatId, message_id: MessageId) {
    s.starred
        .messages
        .retain(|msg| !(msg.chat_id == chat && msg.id == message_id));
    s.dispatch(UiCommand::SetStarred {
        chat,
        message_id,
        starred: false,
    });
}

fn unlabel(s: &mut AppUiState, chat: ChatId, message_id: MessageId, label_id: String) {
    s.starred
        .messages
        .retain(|msg| !(msg.chat_id == chat && msg.id == message_id));
    if let Some(message) = s.message_mut(&chat, &message_id) {
        message.label_ids.retain(|id| id != &label_id);
    }
    s.dispatch(UiCommand::SetMessageLabel {
        chat,
        message_id,
        label_id,
        labeled: false,
    });
}

fn starred_row(
    s: &AppUiState,
    msg: &MessageItem,
    t: &WhatsAppTheme,
    now: i64,
    label_mode: Option<&str>,
) -> El {
    let title = phone_display(&chat_title(s, &msg.chat_id));
    let sender = sender_label(msg);
    let timestamp = timestamp_label(msg, now);
    let preview = crate::ui::chat::formatted_preview(s, msg);
    let open_chat = msg.chat_id.clone();
    let open_message = msg.id.clone();
    let clickable = col()
        .key(format!("starred-open-{}-{}", msg.chat_id, msg.id))
        .role("button")
        .label(format!("{title}: {preview}"))
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(Cursor::Pointer)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(3.0)
        .on_press(move |s: &mut AppUiState| {
            s.close_starred();
            crate::ui::search::open_search_hit(s, open_chat.clone(), open_message.clone());
        })
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(title)
                        .font(typo::ROW_TITLE)
                        .color(t.text)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                )
                .child(text(timestamp).font(typo::META).color(t.text_secondary)),
        )
        .child(
            text(sender)
                .font(typo::CAPTION_STRONG)
                .color(t.text_secondary)
                .truncate(),
        )
        .child(
            text(preview)
                .font(typo::UI)
                .color(t.text)
                .wrap_anywhere()
                .max_lines(3)
                .w_full(),
        );

    let action_chat = msg.chat_id.clone();
    let action_message = msg.id.clone();
    let action = if let Some(label_id) = label_mode {
        let label = label_id.to_owned();
        let button = IconButton::new(&glyphs::CLOSE)
            .variant(IconButtonVariant::GhostMuted)
            .label("Remove label")
            .help("Remove label")
            .on_press(move |s: &mut AppUiState| {
                unlabel(
                    s,
                    action_chat.clone(),
                    action_message.clone(),
                    label.clone(),
                );
            })
            .build(&t.kit);
        el().key(format!("starred-unlabel-{}-{}", msg.chat_id, msg.id))
            .child(button)
    } else {
        let button = IconButton::new(&glyphs::STAR_FILLED)
            .variant(IconButtonVariant::GhostMuted)
            .label("Unstar")
            .help("Unstar")
            .on_press(move |s: &mut AppUiState| {
                unstar(s, action_chat.clone(), action_message.clone());
            })
            .build(&t.kit);
        el().key(format!("starred-unstar-{}-{}", msg.chat_id, msg.id))
            .child(button)
    };
    row()
        .key(format!("starred-row-{}-{}", msg.chat_id, msg.id))
        .w_full()
        .pl(12.0)
        .pr(6.0)
        .py(10.0)
        .gap(8.0)
        .center_y()
        .radius(10.0)
        .hover(t.tok.hover)
        .child(clickable)
        .child(action)
}

pub fn starred_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if !s.starred.is_open() {
        return;
    }
    let k = &t.kit;
    let now = now_ts();
    let label_mode = s.starred.label().map(str::to_owned);
    let (title, loading, empty_title, empty_detail) = if let Some(label_id) = &label_mode {
        let name = s
            .labels
            .items
            .iter()
            .find(|label| &label.id == label_id)
            .map(|label| label.name.clone())
            .unwrap_or_else(|| "Label".to_owned());
        (
            format!("Messages labeled {name}"),
            "Loading labeled messages…",
            "No labeled messages",
            "Label a message from its menu to find it here.",
        )
    } else {
        (
            "Starred messages".to_owned(),
            "Loading starred messages…",
            "No starred messages",
            "Star messages from a chat to find them here.",
        )
    };
    let mut list = col().key("starred-list").w_full().gap(2.0).px(8.0).py(8.0);
    if s.starred.is_loading() && s.starred.messages.is_empty() {
        list = list.child(
            el().key("starred-loading")
                .w_full()
                .py(48.0)
                .center()
                .child(
                    text(loading)
                        .font(typo::UI)
                        .color(t.text_secondary),
                ),
        );
    } else if s.starred.messages.is_empty() {
        list = list.child(
            col()
                .key("starred-empty")
                .w_full()
                .py(48.0)
                .gap(6.0)
                .center()
                .child(
                    text(empty_title)
                        .font(typo::HEADING)
                        .color(t.text),
                )
                .child(
                    text(empty_detail)
                        .font(typo::UI)
                        .color(t.text_secondary)
                        .align(rune::Align::Center),
                ),
        );
    } else {
        for msg in &s.starred.messages {
            list = list.child(starred_row(s, msg, t, now, label_mode.as_deref()));
        }
    }

    let footer = row().w_full().gap(8.0).child(el().grow(1.0)).child(
        el().key("starred-close").child(
            Button::new("Close")
                .variant(ButtonVariant::Ghost)
                .on_press(close_starred)
                .build(k),
        ),
    );

    Dialog::new("starred", title)
        .open(true)
        .width(480.0)
        .fit()
        .body_padded(false)
        .child(
            col().w_full().child(rune::rule(1.0, t.separator)).child(
                col()
                    .key("starred-scroll")
                    .w_full()
                    .h(420.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                    .child(list)
                    .scroll_bar(k),
            ),
        )
        .footer(footer)
        .on_close(close_starred)
        .build(k, layer);
}
