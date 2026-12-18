use rune::{Cursor, El, TextEdit, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, ScrollBar, TextInput, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{ChatId, ChatSummary, MessageId};
use crate::theme::WhatsAppTheme;
use crate::ui::state::{AppUiState, ForwardDialogState};
use crate::ui::typo;
use crate::ui::widgets::{chat_avatar, format_chat_preview, row_surface};

pub fn open_forward_dialog(s: &mut AppUiState, from_chat: ChatId, message_ids: Vec<MessageId>) {
    let mut query = TextEdit::default();
    query.focused = true;
    s.dialogs.forward_dialog.open(ForwardDialogState {
        from_chat,
        message_ids,
        query,
        selected: Default::default(),
    });
}

fn close_forward(s: &mut AppUiState) {
    s.dialogs.forward_dialog.close();
}

pub fn forward_candidates<'a>(s: &'a AppUiState, query: &str) -> Vec<&'a ChatSummary> {
    let q = query.trim().to_lowercase();
    let mut list: Vec<&ChatSummary> = s
        .chat_list
        .chats
        .iter()
        .filter(|c| !c.archived && !c.locked)
        .filter(|c| q.is_empty() || c.title.to_lowercase().contains(&q))
        .collect();
    list.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
    list
}

fn submit_forward(s: &mut AppUiState) {
    let Some(fd) = s.dialogs.forward_dialog.take() else {
        return;
    };
    if fd.selected.is_empty() {
        s.dialogs.forward_dialog.open(fd);
        return;
    }
    let mut to: Vec<ChatId> = s
        .chat_list
        .chats
        .iter()
        .filter(|c| fd.selected.contains(&c.id))
        .map(|c| c.id.clone())
        .collect();
    for id in &fd.selected {
        if !to.contains(id) {
            to.push(id.clone());
        }
    }
    let n = to.len();
    let from = fd.from_chat.clone();
    s.dispatch(UiCommand::ForwardMessages {
        from: fd.from_chat,
        message_ids: fd.message_ids,
        to,
    });
    if s.selection_active_for(&from) {
        s.cancel_message_selection();
    }
    s.push_toast(
        if n == 1 {
            "Message forwarded".to_owned()
        } else {
            format!("Message forwarded to {n} chats")
        },
        false,
    );
}

pub(super) fn forward_dialog_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(fd) = s.dialogs.forward_dialog.state() else {
        return;
    };
    let k = &t.kit;
    let search = TextInput::new(&fd.query)
        .placeholder("Search chats")
        .label("Search chats to forward to")
        .plain()
        .text_style(typo::BODY)
        .width(None)
        .on_edit(
            |s: &mut AppUiState| match s.dialogs.forward_dialog.state_mut() {
                Some(fd) => &mut fd.query,
                None => &mut s.composer.emoji_search,
            },
        )
        .on_submit(|s: &mut AppUiState, _tx| submit_forward(s))
        .build(k);
    let search_row = row()
        .key("forward-search")
        .w_full()
        .h(48.0)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .child(icon(&glyphs::SEARCH, 16.0).color(t.text_secondary))
        .child(el().grow(1.0).shrink().min_w(0.0).child(search));

    let candidates = forward_candidates(s, &fd.query.text);
    let mut list = col().key("forward-list").w_full().gap(2.0).px(8.0).pb(8.0);
    if candidates.is_empty() {
        list = list.child(
            el().key("forward-empty").w_full().py(40.0).center().child(
                text("No chats found")
                    .font(typo::UI)
                    .color(t.text_secondary),
            ),
        );
    } else {
        list = list.child(
            el().w_full().px(10.0).pt(10.0).pb(6.0).child(
                text(if fd.query.text.trim().is_empty() {
                    "Recent chats"
                } else {
                    "Chats"
                })
                .font(typo::SECTION)
                .color(t.text_secondary),
            ),
        );
    }
    for chat in candidates {
        let checked = fd.selected.contains(&chat.id);
        list = list.child(forward_row(s, chat, checked, t));
    }

    let n = fd.selected.len();
    let footer = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(match n {
                0 => "Choose one or more chats".to_owned(),
                1 => "1 chat selected".to_owned(),
                n => format!("{n} chats selected"),
            })
            .font(typo::CAPTION)
            .color(t.text_secondary),
        )
        .child(el().grow(1.0))
        .child(
            el().key("forward-cancel").child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(close_forward)
                    .build(k),
            ),
        )
        .child(
            el().key("forward-submit").child(
                Button::new(if n == 0 {
                    "Forward".to_owned()
                } else {
                    format!("Forward ({n})")
                })
                .variant(ButtonVariant::Submit)
                .disabled(n == 0)
                .on_press(submit_forward)
                .build(k),
            ),
        );

    let body = col()
        .w_full()
        .child(rune::rule(1.0, t.separator))
        .child(search_row)
        .child(rune::rule(1.0, t.separator))
        .child(
            col()
                .key("forward-scroll")
                .w_full()
                .h(380.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec::default())
                .child(list)
                .scroll_bar(k),
        );

    Dialog::new("forward-dialog", "Forward to")
        .open(true)
        .width(440.0)
        .fit()
        .body_padded(false)
        .child(body)
        .footer(footer)
        .footer_fill(t.chat_bg)
        .on_close(close_forward)
        .build(k, layer);
}

pub(super) fn selection_mark(checked: bool, t: &WhatsAppTheme) -> El {
    let mark = el().size(20.0, 20.0).radius(10.0).center();
    if checked {
        mark.fill(t.accent)
            .child(icon(&glyphs::CHECK_SMALL, 14.0).color(t.on_accent))
    } else {
        mark.border(1.5, t.text_secondary.alpha(0.7))
    }
}

fn forward_row(s: &AppUiState, chat: &ChatSummary, checked: bool, t: &WhatsAppTheme) -> El {
    let id = chat.id.clone();
    let (fill, hover) = row_surface(t, checked);
    let resolved = format_chat_preview(s, chat);
    let subtitle = if resolved.is_empty() {
        " ".to_owned()
    } else {
        resolved
    };
    row()
        .key(format!("fwd-{}", chat.id))
        .role("checkbox")
        .label(chat.title.clone())
        .checked(checked)
        .focusable(true)
        .press_on_return()
        .w_full()
        .h(56.0)
        .px(10.0)
        .gap(12.0)
        .center_y()
        .radius(10.0)
        .fill(fill)
        .hover(hover)
        .press(t.tok.press)
        .press_on_down()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut AppUiState| {
            s.toggle_forward_target(&id);
        })
        .child(chat_avatar(s, chat, t, 40.0, 2.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(chat.title.clone())
                        .font(typo::ROW_TITLE)
                        .color(t.text)
                        .truncate(),
                )
                .child(
                    text(subtitle)
                        .font(typo::UI)
                        .color(t.text_secondary)
                        .truncate(),
                ),
        )
        .child(selection_mark(checked, t))
}
