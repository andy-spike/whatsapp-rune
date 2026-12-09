//! Context menus, reaction picker, forward dialog and toast stack (owned by Wave 2C).
//!
//! Everything here renders into the overlay layer the app appends to its root
//! ([`overlays_view`]). Every surface dismisses with Escape or an outside click.

use rune::{Cursor, Cx, El, TextEdit, TextStyle, Tx, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, Checkbox, Dialog, MenuItem, TextInput, Toast, ToastRegion, context_menu,
    glyphs, popover,
};

use crate::bridge::UiCommand;
use crate::domain::{
    ChatId, ChatSummary, MUTED_FOREVER, MessageId, MessageItem, MessageKind, QuotedMessage,
};
use crate::theme::WhatsAppTheme;
use crate::ui::chat::{identity_color, own_user_id};
use crate::ui::state::{AppUiState, ContextMenuTarget, ForwardDialogState};

/// WhatsApp's six quick reactions.
pub const QUICK_REACTIONS: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];

const EIGHT_HOURS: i64 = 8 * 60 * 60;
const ONE_WEEK: i64 = 7 * 24 * 60 * 60;

/// Context menu, quick reaction picker, forward dialog and toasts, pushed onto `layer`.
pub fn overlays_view(
    s: &AppUiState,
    t: &WhatsAppTheme,
    _cx: &mut Cx<AppUiState>,
    layer: &mut Vec<El>,
) {
    context_menu_overlay(s, t, layer);
    reaction_picker_overlay(s, t, layer);
    forward_dialog_overlay(s, t, layer);
    toast_overlay(s, t, layer);
}

// ---------------------------------------------------------------------------------------------
// Shared chat actions (also used by the info drawer)
// ---------------------------------------------------------------------------------------------

fn chat_mut<'a>(s: &'a mut AppUiState, chat: &ChatId) -> Option<&'a mut ChatSummary> {
    s.chats.iter_mut().find(|c| &c.id == chat)
}

fn resort(s: &mut AppUiState) {
    s.chats.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
}

/// Pins or unpins `chat`, updating the list at once and telling the backend.
pub fn set_pinned(s: &mut AppUiState, chat: &ChatId, pinned: bool) {
    if let Some(c) = chat_mut(s, chat) {
        c.pinned = pinned;
    }
    resort(s);
    s.dispatch(UiCommand::SetPinned {
        chat: chat.clone(),
        pinned,
    });
}

/// Mutes `chat` until `until` (Unix seconds, or [`MUTED_FOREVER`]); `None` unmutes.
pub fn set_muted(s: &mut AppUiState, chat: &ChatId, until: Option<i64>) {
    if let Some(c) = chat_mut(s, chat) {
        c.muted_until = until;
    }
    s.dispatch(UiCommand::SetMuted {
        chat: chat.clone(),
        until,
    });
}

pub fn set_archived(s: &mut AppUiState, chat: &ChatId, archived: bool) {
    if let Some(c) = chat_mut(s, chat) {
        c.archived = archived;
    }
    s.dispatch(UiCommand::SetArchived {
        chat: chat.clone(),
        archived,
    });
}

fn mute_until(now: i64, secs: i64) -> i64 {
    now.saturating_add(secs)
}

fn find_message<'a>(s: &'a AppUiState, chat: &ChatId, id: &MessageId) -> Option<&'a MessageItem> {
    s.messages.get(chat)?.iter().find(|m| &m.id == id)
}

/// The message's text body or caption, when it has one.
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

// ---------------------------------------------------------------------------------------------
// Context menu
// ---------------------------------------------------------------------------------------------

fn close_menu(s: &mut AppUiState) {
    s.context_menu = None;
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
        .on_close(close_menu);
    for entry in items {
        m = match entry {
            Some(item) => m.item(item),
            None => m.separator(),
        };
    }
    m.build_overlay(&t.kit, layer);
}

/// `None` entries are separators.
fn chat_items(s: &AppUiState, chat: &ChatId) -> Vec<Option<MenuItem>> {
    let mut items = Vec::new();
    let summary = s.chats.iter().find(|c| &c.id == chat);
    if let Some(c) = summary {
        let id = chat.clone();
        let pinned = c.pinned;
        items.push(Some(
            MenuItem::new(if pinned { "Unpin chat" } else { "Pin chat" })
                .key("ctx-pin")
                .on_select(move |s: &mut AppUiState| {
                    set_pinned(s, &id, !pinned);
                    close_menu(s);
                }),
        ));

        let now = crate::ui::format::now_ts();
        if c.is_muted(now) {
            let id = chat.clone();
            items.push(Some(
                MenuItem::new("Unmute notifications")
                    .key("ctx-unmute")
                    .on_select(move |s: &mut AppUiState| {
                        set_muted(s, &id, None);
                        close_menu(s);
                    }),
            ));
        } else {
            for (label, key, secs) in [
                ("Mute for 8 hours", "ctx-mute-8h", Some(EIGHT_HOURS)),
                ("Mute for 1 week", "ctx-mute-1w", Some(ONE_WEEK)),
                ("Mute always", "ctx-mute-forever", None),
            ] {
                let id = chat.clone();
                items.push(Some(MenuItem::new(label).key(key).on_select(
                    move |s: &mut AppUiState| {
                        let until = match secs {
                            Some(secs) => mute_until(crate::ui::format::now_ts(), secs),
                            None => MUTED_FOREVER,
                        };
                        set_muted(s, &id, Some(until));
                        close_menu(s);
                    },
                )));
            }
        }

        let id = chat.clone();
        let archived = c.archived;
        items.push(Some(
            MenuItem::new(if archived {
                "Unarchive chat"
            } else {
                "Archive chat"
            })
            .key("ctx-archive")
            .on_select(move |s: &mut AppUiState| {
                set_archived(s, &id, !archived);
                close_menu(s);
            }),
        ));

        let id = chat.clone();
        if c.unread_count > 0 {
            items.push(Some(
                MenuItem::new("Mark as read").key("ctx-read").on_select(
                    move |s: &mut AppUiState| {
                        if let Some(c) = chat_mut(s, &id) {
                            c.unread_count = 0;
                        }
                        s.dispatch(UiCommand::MarkRead { chat: id.clone() });
                        close_menu(s);
                    },
                ),
            ));
        } else {
            items.push(Some(
                MenuItem::new("Mark as unread").key("ctx-unread").on_select(
                    move |s: &mut AppUiState| {
                        s.dispatch(UiCommand::MarkUnread { chat: id.clone() });
                        close_menu(s);
                    },
                ),
            ));
        }
        items.push(None);
    }

    let id = chat.clone();
    items.push(Some(
        MenuItem::new("Delete chat")
            .key("ctx-delete-chat")
            .danger(true)
            .on_select(move |s: &mut AppUiState| {
                s.dispatch(UiCommand::DeleteChat { chat: id.clone() });
                close_menu(s);
            }),
    ));
    items
}

fn message_items(s: &AppUiState, chat: &ChatId, id: &MessageId) -> Vec<Option<MenuItem>> {
    let msg = find_message(s, chat, id);
    let deleted = msg.is_some_and(|m| m.deleted);
    let outgoing = msg.is_some_and(|m| m.outgoing);
    let body = msg.and_then(message_text);
    let mut items = Vec::new();

    if let Some(m) = msg.filter(|m| !m.deleted) {
        let quote = QuotedMessage {
            message_id: m.id.clone(),
            sender_name: if m.outgoing {
                "You".into()
            } else {
                m.sender_name.clone()
            },
            preview: m.kind.preview(),
        };
        items.push(Some(MenuItem::new("Reply").key("ctx-reply").on_select(
            move |s: &mut AppUiState| {
                s.editing_message = None;
                s.reply_to = Some(quote.clone());
                s.composer_draft.focused = true;
                close_menu(s);
            },
        )));

        let (c, i) = (chat.clone(), id.clone());
        items.push(Some(MenuItem::new("React").key("ctx-react").on_select(
            move |s: &mut AppUiState| {
                s.reaction_picker_for = Some((c.clone(), i.clone()));
                close_menu(s);
            },
        )));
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

    if !deleted && msg.is_some() {
        let (c, i) = (chat.clone(), id.clone());
        items.push(Some(MenuItem::new("Forward").key("ctx-forward").on_select(
            move |s: &mut AppUiState| {
                open_forward_dialog(s, c.clone(), vec![i.clone()]);
                close_menu(s);
            },
        )));

        let starred = msg.is_some_and(|m| m.starred);
        let (c, i) = (chat.clone(), id.clone());
        items.push(Some(
            MenuItem::new(if starred { "Unstar" } else { "Star" })
                .key("ctx-star")
                .icon(if starred {
                    &glyphs::STAR
                } else {
                    &glyphs::STAR_FILLED
                })
                .on_select(move |s: &mut AppUiState| {
                    if let Some(m) = s
                        .messages
                        .get_mut(&c)
                        .and_then(|l| l.iter_mut().find(|m| m.id == i))
                    {
                        m.starred = !starred;
                    }
                    s.dispatch(UiCommand::SetStarred {
                        chat: c.clone(),
                        message_id: i.clone(),
                        starred: !starred,
                    });
                    close_menu(s);
                }),
        ));
    }

    if outgoing
        && !deleted
        && let Some(body) = body
    {
        let (c, i) = (chat.clone(), id.clone());
        items.push(Some(MenuItem::new("Edit").key("ctx-edit").on_select(
            move |s: &mut AppUiState| {
                s.reply_to = None;
                s.editing_message = Some((c.clone(), i.clone()));
                s.composer_draft = TextEdit::new(body.clone());
                s.composer_draft.focused = true;
                close_menu(s);
            },
        )));
    }

    if !items.is_empty() {
        items.push(None);
    }
    let (c, i) = (chat.clone(), id.clone());
    items.push(Some(
        MenuItem::new("Delete for me")
            .key("ctx-delete-me")
            .danger(true)
            .on_select(move |s: &mut AppUiState| {
                s.dispatch(UiCommand::DeleteMessage {
                    chat: c.clone(),
                    message_id: i.clone(),
                    for_everyone: false,
                });
                close_menu(s);
            }),
    ));
    if outgoing && !deleted {
        let (c, i) = (chat.clone(), id.clone());
        items.push(Some(
            MenuItem::new("Delete for everyone")
                .key("ctx-delete-all")
                .danger(true)
                .on_select(move |s: &mut AppUiState| {
                    s.dispatch(UiCommand::DeleteMessage {
                        chat: c.clone(),
                        message_id: i.clone(),
                        for_everyone: true,
                    });
                    close_menu(s);
                }),
        ));
    }
    items
}

// ---------------------------------------------------------------------------------------------
// Quick reaction picker
// ---------------------------------------------------------------------------------------------

fn close_reactions(s: &mut AppUiState) {
    s.reaction_picker_for = None;
}

fn reaction_picker_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some((chat, id)) = &s.reaction_picker_for else {
        return;
    };
    let own = s.messages.get(chat).and_then(|l| own_user_id(l));
    let current = find_message(s, chat, id).and_then(|m| {
        m.reactions
            .iter()
            .find(|r| own.as_ref() == Some(&r.sender_id))
            .map(|r| r.emoji.clone())
    });

    let mut pill = row().gap(2.0).center_y();
    for (i, emoji) in QUICK_REACTIONS.iter().enumerate() {
        let mine = current.as_deref() == Some(*emoji);
        let (c, m) = (chat.clone(), id.clone());
        // Picking your current reaction again removes it, as on the phone.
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
            .child(text(*emoji).font(TextStyle::new(22.0, 400.0)))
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
            el().key("react-close")
                .size(32.0, 32.0)
                .radius(16.0)
                .center()
                .role("button")
                .label("Close")
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .child(icon(&glyphs::CLOSE, 14.0).color(t.text_secondary))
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

// ---------------------------------------------------------------------------------------------
// Forward dialog
// ---------------------------------------------------------------------------------------------

/// Opens the forward dialog for `message_ids` with the search field focused.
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

/// Non-archived chats in list order, filtered by the dialog's query.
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
    // Keep the chat list's order so the backend forwards predictably.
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
        .leading_icon(&glyphs::SEARCH)
        .clear_button()
        .width(None)
        .on_edit(|s: &mut AppUiState| match s.forward_dialog {
            Some(ref mut fd) => &mut fd.query,
            // Unreachable while the field is mounted; a harmless scratch buffer otherwise.
            None => &mut s.emoji_search,
        })
        .on_submit(|s: &mut AppUiState, _tx| submit_forward(s))
        .build(k);

    let candidates = forward_candidates(s, &fd.query.text);
    let mut list = col().key("forward-list").w_full().gap(2.0);
    if candidates.is_empty() {
        list = list.child(
            el().key("forward-empty").w_full().py(24.0).center().child(
                text("No chats found")
                    .font(TextStyle::new(13.0, 400.0))
                    .color(t.text_secondary),
            ),
        );
    }
    for chat in candidates {
        let id = chat.id.clone();
        let checked = fd.selected.contains(&chat.id);
        let tint = identity_color(t, chat.id.as_str());
        let initials = if chat.initials.is_empty() {
            chat.title.chars().take(1).collect()
        } else {
            chat.initials.clone()
        };
        let toggle = move |id: ChatId| {
            move |s: &mut AppUiState| {
                if let Some(fd) = s.forward_dialog.as_mut()
                    && !fd.selected.remove(&id)
                {
                    fd.selected.insert(id.clone());
                }
            }
        };
        list = list.child(
            row()
                .key(format!("fwd-{}", chat.id))
                .w_full()
                .px(8.0)
                .py(6.0)
                .gap(12.0)
                .center_y()
                .radius(8.0)
                .fill(if checked {
                    t.row_selected
                } else {
                    t.header.alpha(0.0)
                })
                .hover(if checked { t.row_selected } else { t.tok.hover })
                .cursor(Cursor::Pointer)
                .on_press(toggle(id.clone()))
                .child(
                    el().size(32.0, 32.0)
                        .radius(16.0)
                        .center()
                        .fill(tint.alpha(0.22))
                        .a11y_hidden()
                        .child(text(initials).font(TextStyle::new(12.5, 600.0)).color(tint)),
                )
                .child(
                    el().grow(1.0).shrink().min_w(0.0).child(
                        Checkbox::new(checked)
                            .label(chat.title.clone())
                            .on_toggle(toggle(id))
                            .build(k),
                    ),
                ),
        );
    }

    let n = fd.selected.len();
    let footer = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(match n {
                0 => "Select chats".to_owned(),
                1 => "1 chat selected".to_owned(),
                n => format!("{n} chats selected"),
            })
            .font(TextStyle::new(12.5, 400.0))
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
                Button::new(format!("Forward ({n})"))
                    .variant(ButtonVariant::Submit)
                    .disabled(n == 0)
                    .on_press(submit_forward)
                    .build(k),
            ),
        );

    Dialog::new("forward-dialog", "Forward message")
        .open(true)
        .width(420.0)
        .height(520.0)
        .body_padded(true)
        .body_scrollable(true)
        .child(col().w_full().gap(10.0).child(search).child(list))
        .footer(footer)
        .on_close(close_forward)
        .build(k, layer);
}

// ---------------------------------------------------------------------------------------------
// Toasts
// ---------------------------------------------------------------------------------------------

fn toast_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if s.toasts.is_empty() {
        return;
    }
    let k = &t.kit;
    let mut region = ToastRegion::new().pin(None, None, Some(20.0), Some(20.0));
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
        // The checkbox itself toggles exactly once (no double toggle through the row).
        click(&mut rt, "fwd-alice@s.whatsapp.net/control");
        assert_eq!(rt.state.forward_dialog.as_ref().unwrap().selected.len(), 2);
        click(&mut rt, "fwd-alice@s.whatsapp.net/control");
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
