use rune::{Cursor, Cx, El, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, Dialog, MenuItem, ScrollBar, TextInput, Toast, ToastRegion, context_menu,
    glyphs, popover,
};

use crate::bridge::UiCommand;
use crate::domain::{
    ChatId, ChatSummary, MUTED_FOREVER, MessageId, MessageItem, MessageKind, QuotedMessage,
};
use crate::theme::WhatsAppTheme;
use crate::ui::chat::REPLY_ICON;
use crate::ui::chat::own_user_id;
use crate::ui::format::{
    ARCHIVE_ICON, BELL_ICON, EDIT_ICON, EMOJI_ICON, FORWARD_ICON, TICK_DOUBLE, UNREAD_ICON, now_ts,
};
use crate::ui::media::TRASH_ICON;
use crate::ui::sidebar::{MUTED, PIN};
use crate::ui::state::{AppUiState, ContextMenuTarget, ForwardDialogState};
use crate::ui::typo;
use crate::ui::widgets::{chat_avatar, icon_disc, row_surface};

pub const QUICK_REACTIONS: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];

const EIGHT_HOURS: i64 = 8 * 60 * 60;
const ONE_WEEK: i64 = 7 * 24 * 60 * 60;

pub fn overlays_view(
    s: &AppUiState,
    t: &WhatsAppTheme,
    _cx: &mut Cx<AppUiState>,
    layer: &mut Vec<El>,
) {
    context_menu_overlay(s, t, layer);
    reaction_picker_overlay(s, t, layer);
    forward_dialog_overlay(s, t, layer);
    delete_confirm_overlays(s, t, layer);
    toast_overlay(s, t, layer);
}

pub fn set_pinned(s: &mut AppUiState, chat: &ChatId, pinned: bool) {
    if let Some(c) = s.chat_mut(chat) {
        c.pinned = pinned;
    }
    s.sort_chats();
    s.dispatch(UiCommand::SetPinned {
        chat: chat.clone(),
        pinned,
    });
}

pub fn set_muted(s: &mut AppUiState, chat: &ChatId, until: Option<i64>) {
    if let Some(c) = s.chat_mut(chat) {
        c.muted_until = until;
    }
    s.dispatch(UiCommand::SetMuted {
        chat: chat.clone(),
        until,
    });
}

pub fn set_archived(s: &mut AppUiState, chat: &ChatId, archived: bool) {
    if let Some(c) = s.chat_mut(chat) {
        c.archived = archived;
    }
    s.dispatch(UiCommand::SetArchived {
        chat: chat.clone(),
        archived,
    });
}

pub fn message_text(msg: &MessageItem) -> Option<String> {
    if msg.deleted {
        return None;
    }
    match &msg.kind {
        MessageKind::Text(body) => Some(body.clone()),
        MessageKind::Image { caption, .. }
        | MessageKind::Video { caption, .. }
        | MessageKind::Document { caption, .. } => caption.clone(),
        _ => None,
    }
    .filter(|t| !t.is_empty())
}

fn close_menu(s: &mut AppUiState) {
    s.context_menu = None;
}

fn menu_action(
    label: impl Into<String>,
    key: &'static str,
    action: impl Fn(&mut AppUiState) + 'static,
) -> MenuItem {
    MenuItem::new(label).key(key).on_select(move |s: &mut AppUiState| {
        action(s);
        close_menu(s);
    })
}

fn context_menu_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(menu) = &s.context_menu else {
        return;
    };
    let items = match &menu.target {
        ContextMenuTarget::Chat(chat) => chat_items(s, chat),
        ContextMenuTarget::Message {
            chat_id,
            message_id,
        } => message_items(s, chat_id, message_id),
    };
    let label = match &menu.target {
        ContextMenuTarget::Chat(_) => "Chat actions",
        ContextMenuTarget::Message { .. } => "Message actions",
    };
    let mut m = context_menu("ctx-menu", el(), Some(menu.at))
        .label(label)
        .min_width(200.0)
        .modal_secondary_repost(true)
        .on_close(close_menu);
    for entry in items {
        m = match entry {
            Some(item) => m.item(item),
            None => m.separator(),
        };
    }
    m.build_overlay(&t.kit, layer);
}

fn chat_items(s: &AppUiState, chat: &ChatId) -> Vec<Option<MenuItem>> {
    let mut items = Vec::new();
    if let Some(c) = s.chats.iter().find(|c| &c.id == chat) {
        let id = chat.clone();
        let pinned = c.pinned;
        items.push(Some(
            menu_action(
                if pinned { "Unpin chat" } else { "Pin chat" },
                "ctx-pin",
                move |s| set_pinned(s, &id, !pinned),
            )
            .icon(&PIN),
        ));

        if c.is_muted(now_ts()) {
            let id = chat.clone();
            items.push(Some(
                menu_action("Unmute notifications", "ctx-unmute", move |s| {
                    set_muted(s, &id, None)
                })
                .icon(&BELL_ICON),
            ));
        } else {
            for (label, key, secs) in [
                ("Mute for 8 hours", "ctx-mute-8h", Some(EIGHT_HOURS)),
                ("Mute for 1 week", "ctx-mute-1w", Some(ONE_WEEK)),
                ("Mute always", "ctx-mute-forever", None),
            ] {
                let id = chat.clone();
                items.push(Some(menu_action(label, key, move |s| {
                    let until = secs.map_or(MUTED_FOREVER, |secs| now_ts().saturating_add(secs));
                    set_muted(s, &id, Some(until));
                })
                .icon(&MUTED)));
            }
        }

        let id = chat.clone();
        let archived = c.archived;
        items.push(Some(menu_action(
            if archived { "Unarchive chat" } else { "Archive chat" },
            "ctx-archive",
            move |s| set_archived(s, &id, !archived),
        )
        .icon(&ARCHIVE_ICON)));

        let id = chat.clone();
        if c.unread_count > 0 {
            items.push(Some(menu_action("Mark as read", "ctx-read", move |s| {
                s.manually_marked_unread.remove(&id);
                if let Some(c) = s.chat_mut(&id) {
                    c.unread_count = 0;
                }
                s.dispatch(UiCommand::MarkRead { chat: id.clone() });
            })
            .icon(&TICK_DOUBLE)));
        } else {
            items.push(Some(menu_action("Mark as unread", "ctx-unread", move |s| {
                s.manually_marked_unread.insert(id.clone());
                s.dispatch(UiCommand::MarkUnread { chat: id.clone() });
            })
            .icon(&UNREAD_ICON)));
        }
        items.push(None);
    }

    let id = chat.clone();
    items.push(Some(
        menu_action("Delete chat", "ctx-delete-chat", move |s| {
            s.confirm_delete_chat = Some(id.clone());
        })
        .icon(&TRASH_ICON)
        .danger(true),
    ));
    items
}

fn message_items(s: &AppUiState, chat: &ChatId, id: &MessageId) -> Vec<Option<MenuItem>> {
    let msg = s.message(chat, id);
    let deleted = msg.is_some_and(|m| m.deleted);
    let outgoing = msg.is_some_and(|m| m.outgoing);
    let body = msg.and_then(message_text);
    let mut items = Vec::new();

    if let Some(m) = msg.filter(|m| !m.deleted) {
        let quote = QuotedMessage {
            message_id: m.id.clone(),
            sender_name: if m.outgoing { "You".into() } else { m.sender_name.clone() },
            preview: m.kind.preview(),
        };
        items.push(Some(
            menu_action("Reply", "ctx-reply", move |s| {
                s.cancel_edit_preserving_draft();
                s.reply_to = Some(quote.clone());
                s.composer_draft.focused = true;
                s.pending_focus_composer = true;
            })
            .icon(&REPLY_ICON),
        ));

        let (c, i) = (chat.clone(), id.clone());
        items.push(Some(
            menu_action("React", "ctx-react", move |s| {
                s.reaction_picker_for = Some((c.clone(), i.clone()));
            })
            .icon(&EMOJI_ICON),
        ));
    }

    if let Some(body) = body.clone() {
        items.push(Some(
            MenuItem::new("Copy text")
                .key("ctx-copy")
                .icon(&glyphs::COPY)
                .on_select_tx(move |s: &mut AppUiState, tx: &mut Tx| {
                    tx.copy(body.clone());
                    s.push_toast("Copied", false);
                    close_menu(s);
                }),
        ));
    }

    if let Some(m) = msg.filter(|m| !m.deleted) {
        let (c, i) = (chat.clone(), id.clone());
        items.push(Some(
            menu_action("Forward", "ctx-forward", move |s| {
                open_forward_dialog(s, c.clone(), vec![i.clone()]);
            })
            .icon(&FORWARD_ICON),
        ));

        let starred = m.starred;
        let (c, i) = (chat.clone(), id.clone());
        items.push(Some(
            menu_action(if starred { "Unstar" } else { "Star" }, "ctx-star", move |s| {
                if let Some(m) = s.message_mut(&c, &i) {
                    m.starred = !starred;
                }
                s.dispatch(UiCommand::SetStarred {
                    chat: c.clone(),
                    message_id: i.clone(),
                    starred: !starred,
                });
            })
            .icon(if starred { &glyphs::STAR_FILLED } else { &glyphs::STAR }),
        ));
    }

    let can_edit_kind = msg.is_some_and(|m| {
        matches!(
            m.kind,
            MessageKind::Text(_) | MessageKind::Image { .. } | MessageKind::Video { .. }
        )
    });
    if outgoing && !deleted && can_edit_kind && let Some(body) = body {
        let (c, i) = (chat.clone(), id.clone());
        items.push(Some(
            menu_action("Edit", "ctx-edit", move |s| {
                if s.editing_message.is_none() {
                    s.stashed_draft_for_edit = Some(s.composer_draft.text.clone());
                    s.stashed_reply_for_edit = s.reply_to.take();
                } else {
                    s.reply_to = None;
                }
                s.editing_message = Some((c.clone(), i.clone()));
                s.composer_draft = TextEdit::new(body.clone());
                s.composer_draft.focused = true;
                s.pending_focus_composer = true;
            })
            .icon(&EDIT_ICON),
        ));
    }

    if !items.is_empty() {
        items.push(None);
    }
    let (c, i) = (chat.clone(), id.clone());
    items.push(Some(
        menu_action("Delete for me", "ctx-delete-me", move |s| {
            s.dispatch(UiCommand::DeleteMessage {
                chat: c.clone(),
                message_id: i.clone(),
                for_everyone: false,
            });
        })
        .icon(&TRASH_ICON)
        .danger(true),
    ));
    if outgoing && !deleted {
        let (c, i) = (chat.clone(), id.clone());
        items.push(Some(
            menu_action("Delete for everyone", "ctx-delete-all", move |s| {
                s.confirm_delete_for_everyone = Some((c.clone(), i.clone()));
            })
            .icon(&TRASH_ICON)
            .danger(true),
        ));
    }
    items
}

fn close_reactions(s: &mut AppUiState) {
    s.reaction_picker_for = None;
}

fn reaction_picker_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some((chat, id)) = &s.reaction_picker_for else {
        return;
    };
    let own = s
        .own_user_id
        .clone()
        .or_else(|| s.messages.get(chat).and_then(|l| own_user_id(l)));
    let current = s.message(chat, id).and_then(|m| {
        m.reactions
            .iter()
            .find(|r| own.as_ref() == Some(&r.sender_id))
            .map(|r| r.emoji.clone())
    });

    let mut pill = row().gap(2.0).center_y();
    for (i, emoji) in QUICK_REACTIONS.iter().enumerate() {
        let mine = current.as_deref() == Some(*emoji);
        let (c, m) = (chat.clone(), id.clone());
        let send = if mine {
            String::new()
        } else {
            (*emoji).to_owned()
        };
        let mut button = el()
            .key(format!("react-{i}"))
            .size(40.0, 40.0)
            .radius(20.0)
            .center()
            .role("button")
            .label(if mine {
                format!("Remove reaction {emoji}")
            } else {
                format!("React with {emoji}")
            })
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .child(text(*emoji).font(typo::EMOJI_LARGE))
            .on_press(move |s: &mut AppUiState| {
                s.dispatch(UiCommand::React {
                    chat: c.clone(),
                    message_id: m.clone(),
                    emoji: send.clone(),
                });
                close_reactions(s);
            });
        if mine {
            button = button.fill(t.row_selected);
        }
        pill = pill.child(button);
    }
    pill = pill
        .child(el().w(1.0).h(24.0).mx(4.0).fill(t.separator))
        .child(
            icon_disc("react-close", 32.0, "Close", &glyphs::CLOSE, 14.0, t.text_secondary)
                .hover(t.tok.hover)
                .on_press(close_reactions),
        );

    let surface = popover::raised(&t.kit, pill.padding(6.0), 26.0)
        .key("reaction-picker")
        .role("dialog")
        .label("Quick reactions")
        .modal(true, close_reactions);
    layer.push(
        col()
            .key("reaction-picker-layer")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .items_center()
            .justify_center()
            .child(surface),
    );
}

pub fn open_forward_dialog(s: &mut AppUiState, from_chat: ChatId, message_ids: Vec<MessageId>) {
    let mut query = TextEdit::default();
    query.focused = true;
    s.forward_dialog = Some(ForwardDialogState {
        from_chat,
        message_ids,
        query,
        selected: Default::default(),
    });
}

fn close_forward(s: &mut AppUiState) {
    s.forward_dialog = None;
}

pub fn forward_candidates<'a>(s: &'a AppUiState, query: &str) -> Vec<&'a ChatSummary> {
    let q = query.trim().to_lowercase();
    let mut list: Vec<&ChatSummary> = s
        .chats
        .iter()
        .filter(|c| !c.archived)
        .filter(|c| q.is_empty() || c.title.to_lowercase().contains(&q))
        .collect();
    list.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
    list
}

fn submit_forward(s: &mut AppUiState) {
    let Some(fd) = s.forward_dialog.take() else {
        return;
    };
    if fd.selected.is_empty() {
        s.forward_dialog = Some(fd);
        return;
    }
    let mut to: Vec<ChatId> = s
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
    s.dispatch(UiCommand::ForwardMessages {
        from: fd.from_chat,
        message_ids: fd.message_ids,
        to,
    });
    s.push_toast(
        if n == 1 {
            "Message forwarded".to_owned()
        } else {
            format!("Message forwarded to {n} chats")
        },
        false,
    );
}

fn forward_dialog_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(fd) = &s.forward_dialog else {
        return;
    };
    let k = &t.kit;
    let search = TextInput::new(&fd.query)
        .placeholder("Search chats")
        .label("Search chats to forward to")
        .plain()
        .text_style(typo::BODY)
        .width(None)
        .on_edit(|s: &mut AppUiState| match s.forward_dialog {
            Some(ref mut fd) => &mut fd.query,
            None => &mut s.emoji_search,
        })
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
                text(if fd.query.text.trim().is_empty() { "Recent chats" } else { "Chats" })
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

fn selection_mark(checked: bool, t: &WhatsAppTheme) -> El {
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
    let subtitle = if chat.last_message_preview.is_empty() {
        " ".to_owned()
    } else {
        chat.last_message_preview.clone()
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
            if let Some(fd) = s.forward_dialog.as_mut()
                && !fd.selected.remove(&id)
            {
                fd.selected.insert(id.clone());
            }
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

fn delete_confirm_overlays(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if let Some(chat_id) = s.confirm_delete_chat.clone() {
        let title = s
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
            |s: &mut AppUiState| s.confirm_delete_chat = None,
            move |s: &mut AppUiState| {
                s.confirm_delete_chat = None;
                s.dispatch(UiCommand::DeleteChat {
                    chat: chat_id.clone(),
                });
            },
        );
    }

    if let Some((chat_id, msg_id)) = s.confirm_delete_for_everyone.clone() {
        confirm_dialog(
            t,
            layer,
            Confirm {
                key: "delete-msg",
                title: "Delete for everyone?",
                body: "This message will be removed for everyone in this chat.".to_owned(),
                action: "Delete for everyone",
            },
            |s: &mut AppUiState| s.confirm_delete_for_everyone = None,
            move |s: &mut AppUiState| {
                s.confirm_delete_for_everyone = None;
                s.dispatch(UiCommand::DeleteMessage {
                    chat: chat_id.clone(),
                    message_id: msg_id.clone(),
                    for_everyone: true,
                });
            },
        );
    }
}

fn toast_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if s.toasts.is_empty() {
        return;
    }
    let k = &t.kit;
    let mut region = ToastRegion::new().pin(None, Some(68.0), Some(20.0), None);
    for entry in &s.toasts {
        let id = entry.id;
        let (glyph, tint) = if entry.is_error {
            (&glyphs::WARNING, t.danger)
        } else {
            (&glyphs::CIRCLE_CHECK, t.accent)
        };
        let toast = Toast::new(format!("toast-{id}"), entry.message.clone())
            .role(if entry.is_error { "alert" } else { "status" })
            .wrap_title(true)
            .width(340.0)
            .lead(icon(glyph, 16.0).color(tint))
            .on_close(move |s: &mut AppUiState| s.dismiss_toast(id))
            .build(k);
        region = region.toast(toast);
    }
    layer.push(region.build(k));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ChatKind, MediaMeta, ReceiptState, UserId};
    use crate::ui::state::ContextMenuState;
    use rune::{Env, KeyEvent, Mods, PointerPress, Runtime};

    const CHAT: &str = "alice@s.whatsapp.net";

    fn chat(id: &str, title: &str, ts: i64) -> ChatSummary {
        ChatSummary {
            id: ChatId::new(id),
            kind: ChatKind::Direct,
            title: title.into(),
            avatar_path: None,
            initials: title.chars().take(1).collect(),
            last_message_preview: String::new(),
            last_message_ts: ts,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
        }
    }

    fn msg(id: &str, outgoing: bool, kind: MessageKind) -> MessageItem {
        MessageItem {
            id: MessageId::new(id),
            chat_id: ChatId::new(CHAT),
            sender_id: UserId::new(if outgoing { "me@s.whatsapp.net" } else { CHAT }),
            sender_name: if outgoing {
                "Me".into()
            } else {
                "Alice".into()
            },
            outgoing,
            timestamp: 1_700_000_000,
            kind,
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Read,
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
        }
    }

    fn state() -> AppUiState {
        let mut s = AppUiState::default();
        let mut alice = chat(CHAT, "Alice", 300);
        alice.unread_count = 2;
        let team = chat("team@g.us", "Team", 200);
        let mut old = chat("old@s.whatsapp.net", "Old", 100);
        old.archived = true;
        s.chats = vec![alice, team, old];
        s.active_chat = Some(ChatId::new(CHAT));
        s.messages.insert(
            ChatId::new(CHAT),
            vec![
                msg("in1", false, MessageKind::Text("hello there".into())),
                msg("out1", true, MessageKind::Text("my text".into())),
                msg(
                    "img1",
                    false,
                    MessageKind::Image {
                        media: MediaMeta::default(),
                        caption: None,
                    },
                ),
            ],
        );
        s
    }

    fn view(s: &AppUiState, cx: &mut Cx<AppUiState>) -> El {
        let t = WhatsAppTheme::new(false);
        let mut layer = Vec::new();
        overlays_view(s, &t, cx, &mut layer);
        col().key("root").w_full().h_full().children(layer)
    }

    fn runtime(s: AppUiState) -> Runtime<AppUiState> {
        let mut rt = Runtime::new(s, view, (1000.0, 800.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt
    }

    fn has_key(rt: &Runtime<AppUiState>, key: &str) -> bool {
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(key) && !e.exiting)
    }

    fn open_menu(s: &mut AppUiState, target: ContextMenuTarget) {
        s.context_menu = Some(ContextMenuState {
            target,
            at: PointerPress { x: 200.0, y: 200.0 },
        });
    }

    fn message_target(id: &str) -> ContextMenuTarget {
        ContextMenuTarget::Message {
            chat_id: ChatId::new(CHAT),
            message_id: MessageId::new(id),
        }
    }

    fn reopen(rt: &mut Runtime<AppUiState>, target: ContextMenuTarget) {
        rt.update(move |s, _| open_menu(s, target));
        rt.frame(1.0 / 60.0);
    }

    fn click(rt: &mut Runtime<AppUiState>, key: &str) {
        rt.click(key);
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn chat_menu_pins_and_marks_read() {
        let mut s = state();
        open_menu(&mut s, ContextMenuTarget::Chat(ChatId::new("team@g.us")));
        let mut rt = runtime(s);
        assert!(
            has_key(&rt, "ctx-unread"),
            "team has no unread → mark unread"
        );
        assert!(has_key(&rt, "ctx-delete-chat"));
        click(&mut rt, "ctx-pin");
        assert!(rt.state.context_menu.is_none());
        assert_eq!(
            rt.state.dispatched_commands,
            vec![UiCommand::SetPinned {
                chat: ChatId::new("team@g.us"),
                pinned: true
            }]
        );
        assert_eq!(
            rt.state.chats[0].id,
            ChatId::new("team@g.us"),
            "pinned sorts first"
        );

        reopen(&mut rt, ContextMenuTarget::Chat(ChatId::new(CHAT)));
        click(&mut rt, "ctx-read");
        assert!(rt.state.dispatched_commands.contains(&UiCommand::MarkRead {
            chat: ChatId::new(CHAT)
        }));
    }

    #[test]
    fn chat_menu_mutes_forever_and_deletes() {
        let mut s = state();
        open_menu(&mut s, ContextMenuTarget::Chat(ChatId::new(CHAT)));
        let mut rt = runtime(s);
        click(&mut rt, "ctx-mute-forever");
        assert_eq!(
            rt.state.dispatched_commands,
            vec![UiCommand::SetMuted {
                chat: ChatId::new(CHAT),
                until: Some(MUTED_FOREVER)
            }]
        );
        reopen(&mut rt, ContextMenuTarget::Chat(ChatId::new(CHAT)));
        assert!(has_key(&rt, "ctx-unmute"));
        click(&mut rt, "ctx-delete-chat");
        assert_eq!(rt.state.confirm_delete_chat, Some(ChatId::new(CHAT)));
        assert!(rt.state.dispatched_commands.last() != Some(&UiCommand::DeleteChat { chat: ChatId::new(CHAT) }));
        click(&mut rt, "confirm-delete-chat");
        assert_eq!(
            rt.state.dispatched_commands.last(),
            Some(&UiCommand::DeleteChat {
                chat: ChatId::new(CHAT)
            })
        );
    }

    #[test]
    fn escape_closes_the_menu() {
        let mut s = state();
        open_menu(&mut s, ContextMenuTarget::Chat(ChatId::new(CHAT)));
        let mut rt = runtime(s);
        rt.key(KeyEvent {
            key: rune::Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.context_menu.is_none());
        assert!(rt.state.dispatched_commands.is_empty());
    }

    #[test]
    fn message_menu_reply_star_and_delete() {
        let mut s = state();
        open_menu(&mut s, message_target("in1"));
        let mut rt = runtime(s);
        assert!(
            !has_key(&rt, "ctx-edit"),
            "incoming messages can't be edited"
        );
        assert!(!has_key(&rt, "ctx-delete-all"));
        click(&mut rt, "ctx-reply");
        let quote = rt.state.reply_to.clone().expect("reply set");
        assert_eq!(quote.message_id, MessageId::new("in1"));
        assert_eq!(quote.sender_name, "Alice");
        assert_eq!(quote.preview, "hello there");
        assert!(rt.state.composer_draft.focused);
        assert!(rt.state.context_menu.is_none());

        reopen(&mut rt, message_target("in1"));
        click(&mut rt, "ctx-star");
        assert_eq!(
            rt.state.dispatched_commands,
            vec![UiCommand::SetStarred {
                chat: ChatId::new(CHAT),
                message_id: MessageId::new("in1"),
                starred: true
            }]
        );
        assert!(rt.state.messages[&ChatId::new(CHAT)][0].starred);

        reopen(&mut rt, message_target("in1"));
        click(&mut rt, "ctx-delete-me");
        assert_eq!(
            rt.state.dispatched_commands.last(),
            Some(&UiCommand::DeleteMessage {
                chat: ChatId::new(CHAT),
                message_id: MessageId::new("in1"),
                for_everyone: false
            })
        );
    }

    #[test]
    fn outgoing_message_can_be_edited_and_deleted_for_everyone() {
        let mut s = state();
        open_menu(&mut s, message_target("out1"));
        let mut rt = runtime(s);
        click(&mut rt, "ctx-edit");
        assert_eq!(
            rt.state.editing_message,
            Some((ChatId::new(CHAT), MessageId::new("out1")))
        );
        assert_eq!(rt.state.composer_draft.text, "my text");
        assert!(rt.state.composer_draft.focused);

        reopen(&mut rt, message_target("out1"));
        click(&mut rt, "ctx-delete-all");
        assert_eq!(
            rt.state.confirm_delete_for_everyone,
            Some((ChatId::new(CHAT), MessageId::new("out1")))
        );
        assert!(rt.state.dispatched_commands.is_empty());
        click(&mut rt, "confirm-delete-msg");
        assert_eq!(
            rt.state.dispatched_commands,
            vec![UiCommand::DeleteMessage {
                chat: ChatId::new(CHAT),
                message_id: MessageId::new("out1"),
                for_everyone: true
            }]
        );
    }

    #[test]
    fn copy_pushes_a_toast_and_media_without_caption_has_no_copy() {
        let mut s = state();
        open_menu(&mut s, message_target("img1"));
        let mut rt = runtime(s);
        assert!(!has_key(&rt, "ctx-copy"));
        reopen(&mut rt, message_target("in1"));
        click(&mut rt, "ctx-copy");
        assert_eq!(rt.state.toasts.len(), 1);
        assert_eq!(rt.state.toasts[0].message, "Copied");
        assert!(rt.state.context_menu.is_none());
    }

    #[test]
    fn quick_reaction_dispatches_and_closes() {
        let mut s = state();
        open_menu(&mut s, message_target("in1"));
        let mut rt = runtime(s);
        click(&mut rt, "ctx-react");
        assert_eq!(
            rt.state.reaction_picker_for,
            Some((ChatId::new(CHAT), MessageId::new("in1")))
        );
        rt.frame(1.0 / 60.0);
        assert!(has_key(&rt, "reaction-picker"));
        click(&mut rt, "react-1");
        assert_eq!(
            rt.state.dispatched_commands,
            vec![UiCommand::React {
                chat: ChatId::new(CHAT),
                message_id: MessageId::new("in1"),
                emoji: "❤️".into()
            }]
        );
        assert!(rt.state.reaction_picker_for.is_none());
    }

    #[test]
    fn reaction_picker_dismisses_with_escape() {
        let mut s = state();
        s.reaction_picker_for = Some((ChatId::new(CHAT), MessageId::new("in1")));
        let mut rt = runtime(s);
        rt.key(KeyEvent {
            key: rune::Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.reaction_picker_for.is_none());
        assert!(rt.state.dispatched_commands.is_empty());
    }

    #[test]
    fn forward_dialog_selects_and_submits() {
        let mut s = state();
        open_menu(&mut s, message_target("in1"));
        let mut rt = runtime(s);
        click(&mut rt, "ctx-forward");
        let fd = rt.state.forward_dialog.as_ref().expect("dialog open");
        assert_eq!(fd.message_ids, vec![MessageId::new("in1")]);
        rt.frame(1.0 / 60.0);
        assert!(has_key(&rt, "fwd-team@g.us"));
        assert!(
            !has_key(&rt, "fwd-old@s.whatsapp.net"),
            "archived chats hidden"
        );

        click(&mut rt, "fwd-team@g.us");
        assert_eq!(rt.state.forward_dialog.as_ref().unwrap().selected.len(), 1);
        click(&mut rt, "fwd-alice@s.whatsapp.net");
        assert_eq!(rt.state.forward_dialog.as_ref().unwrap().selected.len(), 2);
        click(&mut rt, "fwd-alice@s.whatsapp.net");
        assert_eq!(rt.state.forward_dialog.as_ref().unwrap().selected.len(), 1);
        click(&mut rt, "forward-submit");
        assert!(rt.state.forward_dialog.is_none());
        assert_eq!(
            rt.state.dispatched_commands,
            vec![UiCommand::ForwardMessages {
                from: ChatId::new(CHAT),
                message_ids: vec![MessageId::new("in1")],
                to: vec![ChatId::new("team@g.us")],
            }]
        );
    }

    #[test]
    fn forward_search_filters_candidates() {
        let s = state();
        assert_eq!(forward_candidates(&s, "te").len(), 1);
        assert_eq!(forward_candidates(&s, "").len(), 2);
        assert!(forward_candidates(&s, "zzz").is_empty());
    }

    #[test]
    fn toasts_render_and_dismiss() {
        let mut s = state();
        s.push_toast("Something failed", true);
        s.push_toast("Saved", false);
        let mut rt = runtime(s);
        assert!(has_key(&rt, "toast-1"));
        assert!(has_key(&rt, "toast-2"));
        click(&mut rt, "toast-1/top/close");
        assert_eq!(rt.state.toasts.len(), 1);
        assert_eq!(rt.state.toasts[0].message, "Saved");
    }
}
