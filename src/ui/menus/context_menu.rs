use rune::{El, Tx, el};
use rune_kit::{MenuItem, context_menu, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{ChatId, ChatKind, ChatNotify, MUTED_FOREVER, MessageId, MessageKind, QuotedMessage};
use crate::theme::WhatsAppTheme;
use crate::ui::chat::REPLY_ICON;
use crate::ui::format::{
    ARCHIVE_ICON, BELL_ICON, EDIT_ICON, EMOJI_ICON, FORWARD_ICON, TICK_DOUBLE, UNREAD_ICON, now_ts,
};
use crate::ui::media::TRASH_ICON;
use crate::ui::sidebar::{LABELS, LOCK, MUTED, PIN};
use crate::ui::state::{AppUiState, ComposerEvent, ContextMenuTarget, SettingsEvent};

use super::chat_actions::{
    message_text, set_archived, set_chat_notify_for, set_favorite, set_locked, set_muted,
    set_pinned, unpin_message,
};
use super::forward::open_forward_dialog;

const EIGHT_HOURS: i64 = 8 * 60 * 60;
const ONE_WEEK: i64 = 7 * 24 * 60 * 60;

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

pub(super) fn context_menu_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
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
    if let Some(c) = s.chat_by_id(chat) {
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

        if c.kind == ChatKind::Group {
            for (mode, label, key) in [
                (ChatNotify::All, "Notify for: All messages", "ctx-notify-all"),
                (
                    ChatNotify::Highlights,
                    "Notify for: Highlights (mentions and replies)",
                    "ctx-notify-highlights",
                ),
            ] {
                let id = chat.clone();
                items.push(Some(
                    MenuItem::new(label)
                        .key(key)
                        .icon(&BELL_ICON)
                        .radio(c.notify_for == mode)
                        .on_select(move |s: &mut AppUiState| {
                            set_chat_notify_for(s, &id, mode);
                            close_menu(s);
                        }),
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
                    s.mark_chat_read(&id);
                })
                .icon(&TICK_DOUBLE),
            ));
        } else {
            items.push(Some(
                menu_action("Mark as unread", "ctx-unread", move |s| {
                    s.mark_chat_unread(&id);
                })
                .icon(&UNREAD_ICON),
            ));
        }
        let id = chat.clone();
        items.push(Some(
            menu_action("Export chat", "ctx-export-chat", move |s| {
                crate::ui::export::request_export_chat(s, id.clone());
            })
            .icon(&glyphs::FILE),
        ));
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
            if s.groups
                .group_info
                .get(chat)
                .is_some_and(|group| group.allow_admin_reports)
            {
                let (c, i) = (chat.clone(), id.clone());
                items.push(Some(
                    menu_action("Report to admins", "ctx-report-admins", move |s| {
                        s.dispatch(UiCommand::ReportMessageToAdmins {
                            chat: c.clone(),
                            message_id: i.clone(),
                        });
                        s.push_toast("Reported to group admins", false);
                    })
                    .icon(&glyphs::WARNING),
                ));
            }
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

        if !m.view_once {
            let (c, i) = (chat.clone(), id.clone());
            items.push(Some(
                menu_action("Labels…", "ctx-message-labels", move |s| {
                    crate::ui::labels::open_message_labels(s, c.clone(), i.clone());
                })
                .icon(&LABELS),
            ));
        }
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
        if !m.view_once {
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
                        s.set_message_starred(&c, &i, !starred);
                    },
                )
                .icon(if starred {
                    &glyphs::STAR_FILLED
                } else {
                    &glyphs::STAR
                }),
            ));

            let pinned_here = s.chat_by_id(chat).is_some_and(|summary| {
                summary
                    .active_pins(now_ts())
                    .iter()
                    .any(|pin| &pin.message_id == id)
                    || (summary.pinned_messages.is_empty()
                        && summary.pinned_message_id.as_ref() == Some(id)
                        && summary.pinned_until.is_none_or(|until| until > now_ts()))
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
                            s.set_message_kept(&c, &i, !kept);
                        },
                    )
                    .icon(&glyphs::CLOCK),
                ));
            }
        }

        if matches!(m.kind, MessageKind::Sticker { .. }) {
            let local_path = m.kind.media().and_then(|media| media.local_path.as_deref());
            let favorite = local_path.is_some_and(|path| {
                s.composer
                    .stickers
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
                s.settings_step(SettingsEvent::RequestDeleteForEveryone(
                    c.clone(),
                    i.clone(),
                ));
            })
            .icon(&TRASH_ICON)
            .danger(true),
        ));
    }
    items
}
