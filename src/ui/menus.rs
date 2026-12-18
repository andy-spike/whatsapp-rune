use rune::{Cursor, Cx, El, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, Dialog, MenuItem, Placement, ScrollBar, TextInput, Toast, ToastRegion,
    context_menu, glyphs, popover,
};

use crate::bridge::UiCommand;
use crate::domain::{
    ChatId, ChatSummary, MUTED_FOREVER, MessageId, MessageItem, MessageKind, QuotedMessage,
    Reaction,
};
use crate::theme::WhatsAppTheme;
use crate::ui::chat::REPLY_ICON;
use crate::ui::chat::own_user_id;
use crate::ui::composer::reaction_emoji_picker;
use crate::ui::format::{
    ARCHIVE_ICON, BELL_ICON, EDIT_ICON, EMOJI_ICON, FORWARD_ICON, TICK_DOUBLE, UNREAD_ICON, now_ts,
    phone_display,
};
use crate::ui::media::TRASH_ICON;
use crate::ui::sidebar::{LABELS, LOCK, MUTED, PIN};
use crate::ui::state::{
    AppUiState, ComposerEvent, ContextMenuTarget, ForwardDialogState, SettingsEvent,
};
use crate::ui::typo;
use crate::ui::widgets::{chat_avatar, icon_disc, initials_of, photo_avatar, row_surface};

pub const QUICK_REACTIONS: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];

const EIGHT_HOURS: i64 = 8 * 60 * 60;
const ONE_WEEK: i64 = 7 * 24 * 60 * 60;
const PIN_24_HOURS: u32 = 86_400;
const PIN_7_DAYS: u32 = 604_800;
const PIN_30_DAYS: u32 = 2_592_000;

pub fn overlays_view(
    s: &AppUiState,
    t: &WhatsAppTheme,
    _cx: &mut Cx<AppUiState>,
    layer: &mut Vec<El>,
) {
    context_menu_overlay(s, t, layer);
    reaction_picker_overlay(s, t, layer);
    reaction_details_overlay(s, t, layer);
    forward_dialog_overlay(s, t, layer);
    pin_picker_overlay(s, t, layer);
    delete_confirm_overlays(s, t, layer);
    crate::ui::message_info::overlay(s, t, layer);
    toast_overlay(s, t, layer);
}

fn pin_message(s: &mut AppUiState, chat: &ChatId, id: &MessageId, duration_secs: u32) {
    if let Some(summary) = s.chat_mut(chat) {
        summary.pinned_message_id = Some(id.clone());
        summary.pinned_until = Some(now_ts().saturating_add(i64::from(duration_secs)));
    }
    s.dispatch(UiCommand::PinMessage {
        chat: chat.clone(),
        message_id: id.clone(),
        duration_secs,
    });
}

fn unpin_message(s: &mut AppUiState, chat: &ChatId, id: &MessageId) {
    if let Some(summary) = s.chat_mut(chat) {
        summary.pinned_message_id = None;
        summary.pinned_until = None;
    }
    s.dispatch(UiCommand::UnpinMessage {
        chat: chat.clone(),
        message_id: id.clone(),
    });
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

pub fn set_favorite(s: &mut AppUiState, chat: &ChatId, favorite: bool) {
    if let Some(c) = s.chat_mut(chat) {
        c.favorite = favorite;
    }
    s.bump_chats_version();
    s.dispatch(UiCommand::SetFavorite {
        chat: chat.clone(),
        favorite,
    });
}

pub fn set_locked(s: &mut AppUiState, chat: &ChatId, locked: bool) {
    if let Some(c) = s.chat_mut(chat) {
        c.locked = locked;
    }
    s.bump_chats_version();
    s.dispatch(UiCommand::SetChatLocked {
        chat: chat.clone(),
        locked,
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
    s.dialogs.context_menu.close();
}

fn menu_action(
    label: impl Into<String>,
    key: &'static str,
    action: impl Fn(&mut AppUiState) + 'static,
) -> MenuItem {
    MenuItem::new(label)
        .key(key)
        .on_select(move |s: &mut AppUiState| {
            action(s);
            close_menu(s);
        })
}

fn context_menu_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(menu) = s.dialogs.context_menu.state() else {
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
    if let Some(c) = s.chat_list.chats.iter().find(|c| &c.id == chat) {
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
                items.push(Some(
                    menu_action(label, key, move |s| {
                        let until =
                            secs.map_or(MUTED_FOREVER, |secs| now_ts().saturating_add(secs));
                        set_muted(s, &id, Some(until));
                    })
                    .icon(&MUTED),
                ));
            }
        }

        let id = chat.clone();
        let archived = c.archived;
        items.push(Some(
            menu_action(
                if archived {
                    "Unarchive chat"
                } else {
                    "Archive chat"
                },
                "ctx-archive",
                move |s| set_archived(s, &id, !archived),
            )
            .icon(&ARCHIVE_ICON),
        ));

        let id = chat.clone();
        let favorite = c.favorite;
        items.push(Some(
            menu_action(
                if favorite {
                    "Remove from favorites"
                } else {
                    "Add to favorites"
                },
                "ctx-favorite",
                move |s| set_favorite(s, &id, !favorite),
            )
            .icon(if favorite {
                &glyphs::STAR_FILLED
            } else {
                &glyphs::STAR
            }),
        ));

        let id = chat.clone();
        items.push(Some(
            menu_action("Labels…", "ctx-labels", move |s| {
                crate::ui::labels::open_chat_labels(s, id.clone());
            })
            .icon(&LABELS),
        ));

        let id = chat.clone();
        let locked = c.locked;
        items.push(Some(
            menu_action(
                if locked { "Unlock chat" } else { "Lock chat" },
                "ctx-lock",
                move |s| set_locked(s, &id, !locked),
            )
            .icon(&LOCK),
        ));

        let id = chat.clone();
        if c.unread_count > 0 {
            items.push(Some(
                menu_action("Mark as read", "ctx-read", move |s| {
                    s.chat_list.manually_marked_unread.remove(&id);
                    if let Some(c) = s.chat_mut(&id) {
                        c.unread_count = 0;
                    }
                    s.dispatch(UiCommand::MarkRead { chat: id.clone() });
                })
                .icon(&TICK_DOUBLE),
            ));
        } else {
            items.push(Some(
                menu_action("Mark as unread", "ctx-unread", move |s| {
                    s.chat_list.manually_marked_unread.insert(id.clone());
                    s.dispatch(UiCommand::MarkUnread { chat: id.clone() });
                })
                .icon(&UNREAD_ICON),
            ));
        }
        let id = chat.clone();
        items.push(Some(
            menu_action("Clear chat", "ctx-clear-chat", move |s| {
                s.request_clear_chat(id.clone());
            })
            .icon(&glyphs::CIRCLE_X),
        ));
        items.push(None);
    }

    let id = chat.clone();
    items.push(Some(
        menu_action("Delete chat", "ctx-delete-chat", move |s| {
            s.settings_step(SettingsEvent::RequestDeleteChat(id.clone()));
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
        let quote = QuotedMessage::from_message(
            m,
            if m.outgoing {
                "You"
            } else {
                m.sender_name.as_str()
            },
        );
        items.push(Some(
            menu_action("Reply", "ctx-reply", move |s| {
                s.cancel_edit_preserving_draft();
                s.composer_step(ComposerEvent::SetReply(quote.clone()));
                s.composer.composer_draft.focused = true;
                s.request_focus_composer();
            })
            .icon(&REPLY_ICON),
        ));

        if s.is_announcement_chat(chat) {
            let (c, i) = (chat.clone(), id.clone());
            items.push(Some(
                menu_action("Comment", "ctx-comment", move |s| {
                    s.open_comments(c.clone(), i.clone());
                })
                .icon(&REPLY_ICON),
            ));
        }

        if !m.outgoing && s.is_group_chat(chat) {
            let (c, i) = (chat.clone(), id.clone());
            items.push(Some(
                menu_action("Reply privately", "ctx-reply-privately", move |s| {
                    s.start_private_reply(&c, &i);
                })
                .icon(&REPLY_ICON),
            ));
        }

        let (c, i) = (chat.clone(), id.clone());
        items.push(Some(
            menu_action("React", "ctx-react", move |s| {
                s.open_reaction_picker(c.clone(), i.clone());
            })
            .icon(&EMOJI_ICON),
        ));

        let (c, i) = (chat.clone(), id.clone());
        items.push(Some(
            menu_action("Select messages", "ctx-select", move |s| {
                s.begin_message_selection(&c, &i);
            })
            .icon(&glyphs::CHECK_SMALL),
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
            menu_action(
                if starred { "Unstar" } else { "Star" },
                "ctx-star",
                move |s| {
                    if let Some(m) = s.message_mut(&c, &i) {
                        m.starred = !starred;
                    }
                    s.dispatch(UiCommand::SetStarred {
                        chat: c.clone(),
                        message_id: i.clone(),
                        starred: !starred,
                    });
                },
            )
            .icon(if starred {
                &glyphs::STAR_FILLED
            } else {
                &glyphs::STAR
            }),
        ));

        let pinned_here = s.chat_list.chats.iter().any(|summary| {
            &summary.id == chat
                && summary.pinned_message_id.as_ref() == Some(id)
                && summary.pinned_until.is_none_or(|until| until > now_ts())
        });
        let (c, i) = (chat.clone(), id.clone());
        if pinned_here {
            items.push(Some(
                menu_action("Unpin message", "ctx-unpin-message", move |s| {
                    unpin_message(s, &c, &i);
                })
                .icon(&PIN),
            ));
        } else {
            items.push(Some(
                menu_action("Pin message", "ctx-pin-message", move |s| {
                    s.dialogs.pin_picker_for.open((c.clone(), i.clone()));
                })
                .icon(&PIN),
            ));
        }

        if m.ephemeral_expiration > 0 {
            let kept = m.kept;
            let (c, i) = (chat.clone(), id.clone());
            items.push(Some(
                menu_action(
                    if kept { "Unkeep" } else { "Keep" },
                    if kept { "ctx-unkeep" } else { "ctx-keep" },
                    move |s| {
                        if let Some(target) = s.message_mut(&c, &i) {
                            target.kept = !kept;
                        }
                        s.dispatch(UiCommand::KeepMessage {
                            chat: c.clone(),
                            message_id: i.clone(),
                            keep: !kept,
                        });
                    },
                )
                .icon(&glyphs::CLOCK),
            ));
        }

        if matches!(m.kind, MessageKind::Sticker { .. }) {
            let local_path = m.kind.media().and_then(|media| media.local_path.as_deref());
            let favorite = local_path.is_some_and(|path| {
                s.composer.stickers
                    .iter()
                    .any(|entry| entry.favorite && entry.path == path)
            });
            let (c, i) = (chat.clone(), id.clone());
            items.push(Some(
                menu_action(
                    if favorite {
                        "Remove from favorites"
                    } else {
                        "Add to favorites"
                    },
                    "ctx-sticker-favorite",
                    move |s| {
                        s.dispatch(UiCommand::SetFavoriteSticker {
                            chat: c.clone(),
                            message_id: i.clone(),
                            favorite: !favorite,
                        });
                    },
                )
                .icon(if favorite {
                    &glyphs::STAR_FILLED
                } else {
                    &glyphs::STAR
                }),
            ));
        }
    }

    let can_edit_kind = msg.is_some_and(|m| {
        matches!(
            m.kind,
            MessageKind::Text(_) | MessageKind::Image { .. } | MessageKind::Video { .. }
        )
    });
    if outgoing
        && !deleted
        && can_edit_kind
        && let Some(body) = body
    {
        let (c, i) = (chat.clone(), id.clone());
        items.push(Some(
            menu_action("Edit", "ctx-edit", move |s| {
                s.composer_step(ComposerEvent::StartEdit {
                    chat: c.clone(),
                    message_id: i.clone(),
                    body: body.clone(),
                });
                s.request_focus_composer();
            })
            .icon(&EDIT_ICON),
        ));
    }

    if outgoing && !deleted {
        let (c, i) = (chat.clone(), id.clone());
        items.push(Some(
            menu_action("Message info", "ctx-message-info", move |s| {
                s.open_message_info(&c, &i);
            })
            .icon(&glyphs::INFO),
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
    if !deleted && (outgoing || s.is_own_user_group_admin(chat)) {
        let (c, i) = (chat.clone(), id.clone());
        items.push(Some(
            menu_action("Delete for everyone", "ctx-delete-all", move |s| {
                s.settings_step(SettingsEvent::RequestDeleteForEveryone(c.clone(), i.clone()));
            })
            .icon(&TRASH_ICON)
            .danger(true),
        ));
    }
    items
}

const REACTION_EMOJI: rune::tok::TextStyle = rune::tok::TextStyle::new(19.0, 400.0);

fn close_reactions(s: &mut AppUiState) {
    s.close_reaction_picker();
}

fn reaction_picker_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some((chat, id, expanded)) = s.composer.reaction.picker_target() else {
        return;
    };
    let own = s.session.own_user_id
        .clone()
        .or_else(|| s.chat.messages.get(chat).and_then(|l| own_user_id(l)));
    let current = s.message(chat, id).and_then(|m| {
        m.reactions
            .iter()
            .find(|r| own.as_ref() == Some(&r.sender_id))
            .map(|r| r.emoji.clone())
    });

    let outgoing = s.message(chat, id).is_some_and(|m| m.outgoing);
    let mut pill = row().gap(0.0).center_y();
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
            .size(34.0, 34.0)
            .radius(17.0)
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
            .child(text(*emoji).font(REACTION_EMOJI))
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
    let mut more = el()
        .key("react-more")
        .size(34.0, 34.0)
        .radius(17.0)
        .center()
        .role("button")
        .label(if expanded {
            "Hide all emojis"
        } else {
            "More reactions"
        })
        .help("All emojis")
        .cursor(Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .child(
            icon(&glyphs::PLUS, 15.0).color(if expanded {
                t.accent
            } else {
                t.text_secondary
            }),
        )
        .on_press(|s: &mut AppUiState| {
            s.composer_step(ComposerEvent::ToggleReactionPickerExpanded);
        });
    if expanded {
        more = more.fill(t.row_selected);
    }
    pill = pill
        .child(more)
        .child(el().w(1.0).h(20.0).mx(3.0).fill(t.separator))
        .child(
            icon_disc(
                "react-close",
                28.0,
                "Close",
                &glyphs::CLOSE,
                12.0,
                t.text_secondary,
            )
            .hover(t.tok.hover)
            .on_press(close_reactions),
        );

    let mut content = col().gap(2.0);
    if expanded {
        content = content.w(352.0);
    }
    content = content.child(pill.padding(4.0).key("reaction-quick-row"));
    if expanded {
        content = content
            .child(rune::rule(1.0, t.separator).key("reaction-picker-rule"))
            .child(reaction_emoji_picker(s, t));
    }
    let surface = popover::raised(&t.kit, content, if expanded { 16.0 } else { 21.0 })
        .key("reaction-picker")
        .role("dialog")
        .label("Reactions")
        .modal(true, close_reactions);
    let placement = if outgoing {
        Placement::TopEnd
    } else {
        Placement::TopStart
    };
    layer.push(popover::anchored(
        &t.kit,
        surface,
        &format!("hover-actions/{id}"),
        placement,
        6.0,
    ));
}

fn close_reaction_details(s: &mut AppUiState) {
    s.close_reaction_details();
}

fn reaction_display_name(s: &AppUiState, reaction: &Reaction) -> String {
    if let Some(name) = reaction
        .sender_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        return phone_display(name);
    }
    if let Some(contact) = s.contacts.items.get(&reaction.sender_id) {
        return phone_display(&contact.display_name());
    }
    let raw = reaction.sender_id.as_str();
    let user = raw.split('@').next().unwrap_or(raw);
    if raw.ends_with("@s.whatsapp.net") {
        format!("+{user}")
    } else {
        user.to_owned()
    }
}

fn reaction_filter_tab(
    key: String,
    label: String,
    selected: bool,
    t: &WhatsAppTheme,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    let mut tab = row()
        .key(key)
        .h(28.0)
        .px(10.0)
        .center_y()
        .radius(14.0)
        .role("tab")
        .a11y_selected(selected)
        .label(label.clone())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .child(
            text(label)
                .font(typo::LABEL)
                .color(if selected { t.accent } else { t.text_secondary }),
        )
        .on_press(on_press);
    if selected {
        tab = tab.fill(t.accent.alpha(0.14));
    }
    tab
}

fn reaction_details_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some((chat, id, selected)) = s.composer.reaction.details() else {
        return;
    };
    let Some(msg) = s.message(chat, id).filter(|m| !m.deleted) else {
        return;
    };
    let reactions: Vec<&Reaction> = msg
        .reactions
        .iter()
        .filter(|r| !r.emoji.is_empty())
        .collect();
    if reactions.is_empty() {
        return;
    }
    let own = s.session.own_user_id
        .clone()
        .or_else(|| s.chat.messages.get(chat).and_then(|l| own_user_id(l)));
    let mut counts: Vec<(String, usize)> = Vec::new();
    for reaction in &reactions {
        if let Some(entry) = counts
            .iter_mut()
            .find(|(emoji, _)| emoji == &reaction.emoji)
        {
            entry.1 += 1;
        } else {
            counts.push((reaction.emoji.clone(), 1));
        }
    }
    let total = reactions.len();
    let active = selected
        .map(str::to_owned)
        .filter(|emoji| counts.iter().any(|(candidate, _)| candidate == emoji));
    let mut tabs = row()
        .key("reaction-details-tabs")
        .w_full()
        .gap(4.0)
        .px(10.0)
        .py(8.0)
        .flex_wrap();
    let (all_chat, all_id) = (chat.clone(), id.clone());
    tabs = tabs.child(reaction_filter_tab(
        "reaction-filter/all".to_owned(),
        format!("All {total}"),
        active.is_none(),
        t,
        move |s: &mut AppUiState| {
            let _ = (&all_chat, &all_id);
            s.composer_step(ComposerEvent::SetReactionDetailsFilter(None));
        },
    ));
    for (emoji, count) in &counts {
        let (tab_chat, tab_id, tab_emoji) = (chat.clone(), id.clone(), emoji.clone());
        tabs = tabs.child(reaction_filter_tab(
            format!("reaction-filter/{emoji}"),
            format!("{emoji} {count}"),
            active.as_deref() == Some(emoji.as_str()),
            t,
            move |s: &mut AppUiState| {
                let _ = (&tab_chat, &tab_id);
                s.composer_step(ComposerEvent::SetReactionDetailsFilter(Some(
                    tab_emoji.clone(),
                )));
            },
        ));
    }
    let mut list = col()
        .key("reaction-details-list")
        .w_full()
        .gap(2.0)
        .padding(4.0);
    for reaction in reactions
        .iter()
        .filter(|r| active.as_deref().is_none_or(|emoji| r.emoji.as_str() == emoji))
    {
        let name = reaction_display_name(s, reaction);
        let mine = own.as_ref() == Some(&reaction.sender_id);
        let avatar_path = s.contacts.items
            .get(&reaction.sender_id)
            .and_then(|c| c.avatar_path.as_deref());
        let mut info = col()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .gap(1.0)
            .child(
                text(name.clone())
                    .font(typo::ROW_TITLE)
                    .color(t.text)
                    .truncate(),
            );
        let mut row_el = row()
            .key(format!(
                "reaction-detail/{}/{}/{}",
                id, reaction.sender_id, reaction.emoji
            ))
            .w_full()
            .min_h(48.0)
            .px(8.0)
            .py(5.0)
            .gap(10.0)
            .center_y()
            .radius(8.0);
        if mine {
            info = info.child(
                text("Click to remove")
                    .font(typo::CAPTION)
                    .color(t.text_secondary)
                    .truncate(),
            );
            let (target_chat, target_id) = (chat.clone(), id.clone());
            row_el = row_el
                .role("button")
                .label(format!("Remove your {} reaction", reaction.emoji))
                .focusable(true)
                .press_on_return()
                .hover(t.row_selected)
                .press(t.tok.press)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut AppUiState| {
                    s.dispatch(UiCommand::React {
                        chat: target_chat.clone(),
                        message_id: target_id.clone(),
                        emoji: String::new(),
                    });
                    s.close_reaction_details();
                });
        }
        list = list.child(
            row_el
                .child(photo_avatar(
                    s,
                    t,
                    reaction.sender_id.as_str(),
                    &initials_of(&name),
                    avatar_path,
                    32.0,
                    2.0,
                ))
                .child(info)
                .child(
                    text(reaction.emoji.clone())
                        .font(REACTION_EMOJI)
                        .color(t.text),
                ),
        );
    }
    let body = col()
        .key("reaction-details-body")
        .w(280.0)
        .gap(0.0)
        .child(tabs)
        .child(rune::rule(1.0, t.separator))
        .child(
            col()
                .key("reaction-details-scroll")
                .w_full()
                .max_h(260.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec::default())
                .scroll_bar(&t.kit)
                .child(list),
        );
    let surface = popover::raised(&t.kit, body, 14.0)
        .key("reaction-details")
        .role("dialog")
        .label("Reactions")
        .modal(true, close_reaction_details);
    let placement = if msg.outgoing {
        Placement::BottomEnd
    } else {
        Placement::BottomStart
    };
    layer.push(popover::anchored(
        &t.kit,
        surface,
        &format!("reactions/{id}"),
        placement,
        6.0,
    ));
}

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
    let mut list: Vec<&ChatSummary> = s.chat_list.chats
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
    let mut to: Vec<ChatId> = s.chat_list.chats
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

fn forward_dialog_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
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
        .on_edit(|s: &mut AppUiState| match s.dialogs.forward_dialog.state_mut() {
            Some(fd) => &mut fd.query,
            None => &mut s.composer.emoji_search,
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
            if let Some(fd) = s.dialogs.forward_dialog.as_mut()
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

fn pin_picker_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some((chat, message_id)) = s.dialogs.pin_picker_for.state().cloned() else {
        return;
    };
    let k = &t.kit;
    let mut options = row().w_full().gap(8.0);
    for (label, key, secs) in [
        ("24 hours", "pin-duration-24h", PIN_24_HOURS),
        ("7 days", "pin-duration-7d", PIN_7_DAYS),
        ("30 days", "pin-duration-30d", PIN_30_DAYS),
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
    let footer = row()
        .w_full()
        .gap(8.0)
        .child(el().grow(1.0))
        .child(
            el().key("pin-cancel").child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppUiState| { s.dialogs.pin_picker_for.close(); })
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
        .on_close(|s: &mut AppUiState| { s.dialogs.pin_picker_for.close(); })
        .build(k, layer);
}

fn delete_confirm_overlays(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if let Some(chat_id) = s.settings_ui.confirm_delete_chat.state().cloned() {
        let title = s.chat_list.chats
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
        let title = s.chat_list.chats
            .iter()
            .find(|c| c.id == chat_id)
            .map_or_else(|| "this chat".to_owned(), |c| format!("“{}”", c.title));
        let delete_starred = s.settings_ui.clear_chat_delete_starred.is_delete();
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
                    Button::new("Clear chat")
                        .variant(ButtonVariant::Danger)
                        .on_press(move |s: &mut AppUiState| {
                            let chat = s.settings_ui.confirm_clear_chat.state().cloned();
                            s.cancel_clear_chat();
                            if let Some(chat) = chat {
                                s.dispatch(UiCommand::ClearChat {
                                    chat,
                                    delete_starred,
                                });
                            }
                        })
                        .build(k),
                ),
            );
        let body = col()
            .w_full()
            .gap(12.0)
            .child(
                text(format!(
                    "Clear all messages in {title} for you across your linked devices?"
                ))
                .font(typo::UI)
                .color(t.text_secondary)
                .wrap_anywhere()
                .w_full(),
            )
            .child(toggle_row);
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

    if let Some((chat_id, msg_ids)) = s.settings_ui.confirm_bulk_delete_for_everyone.state().cloned() {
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

fn toast_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if s.toasts.entries.is_empty() {
        return;
    }
    let k = &t.kit;
    let mut region = ToastRegion::new().pin(None, Some(68.0), Some(20.0), None);
    for entry in &s.toasts.entries {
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
