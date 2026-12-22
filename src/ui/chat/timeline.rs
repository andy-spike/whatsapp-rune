use std::borrow::Cow;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use rune::{Color, El, GrowthSpec, ScrollSpec, Tx, col, el, icon, memo, row, text};
use rune_kit::{Button, ButtonVariant, ScrollBar, Spinner, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{ChatId, ConnectionState, MessageId, MessageItem, MessageKind};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{now_ts, same_local_day};
use crate::ui::state::{AppUiState, DEFAULT_MESSAGE_PAGE_SIZE, PendingJumpEvent, TimelineEvent};
use crate::ui::typo;

use super::album::{album_message_row, album_row_version};
use super::bubbles::message_row;
use super::rows::{
    RowContext, TimelineRowModel, group_timeline_rows, message_row_version, own_user_id,
};
use super::{META, TIMELINE_KEY, message_key};

pub(super) fn timeline(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    scale: f32,
    pane_px: f32,
    bubble_max_w: f32,
    media_max_w: f32,
) -> El {
    let msgs = s
        .chat
        .messages
        .get(chat_id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let is_group = s.is_active_chat_group();
    let own = Rc::new(s.session.own_user_id.clone().or_else(|| own_user_id(msgs)));
    let now = now_ts();
    let has_more = s.chat.has_more.get(chat_id).copied();

    let banner = if msgs.is_empty() && has_more.is_none() {
        row()
            .w_full()
            .py(40.0)
            .center()
            .child(Spinner::new().build(&t.kit))
    } else if has_more != Some(false) && !msgs.is_empty() {
        load_older(s, t, chat_id)
    } else if !msgs.is_empty()
        && s.session.connection == ConnectionState::Connected
        && !s.chat.remote_history_exhausted.contains(chat_id)
    {
        col()
            .w_full()
            .center()
            .gap(4.0)
            .child(encryption_notice(t))
            .child(remote_history_button(s, t, chat_id))
    } else {
        encryption_notice(t)
    };

    let at_bottom_chat = chat_id.clone();
    let mut scroll = col()
        .key(TIMELINE_KEY)
        .w_full()
        .h_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec::stick_bottom()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
        .on_at_bottom(move |s: &mut AppUiState, at: bool| {
            let _ = s.chat.timeline.step(TimelineEvent::AtBottom(at));
            if at
                && s.runtime.window.is_focused()
                && s.runtime.window.is_visible()
                && !s.chat.viewing_around.contains(&at_bottom_chat)
            {
                s.mark_active_chat_read();
            }
        })
        .on_far_from_bottom(120.0, |s: &mut AppUiState, far: bool| {
            let _ = s.chat.timeline.step(TimelineEvent::FarFromBottom(far));
        })
        .child(col().w_full().pt(12.0).child(banner));

    if msgs.is_empty() {
        scroll = scroll.child(col().key("chat/messages").w_full().pb(16.0));
    } else {
        let selecting = s.selection_active_for(chat_id);
        let rows = cached_timeline_rows(s, chat_id, msgs, selecting);
        let mut version_hasher = std::collections::hash_map::DefaultHasher::new();
        chat_id.hash(&mut version_hasher);
        s.chat
            .messages_version
            .get(chat_id)
            .copied()
            .unwrap_or(0)
            .hash(&mut version_hasher);
        msgs.len().hash(&mut version_hasher);
        rows.len().hash(&mut version_hasher);
        selecting.hash(&mut version_hasher);
        let version = version_hasher.finish();

        let row_count = rows.len();
        let key_chat = chat_id.clone();
        let build_chat = chat_id.clone();
        let older_chat = chat_id.clone();
        let key_rows = Rc::clone(&rows);
        let build_rows = Rc::clone(&rows);
        let visible_rows = Rc::clone(&rows);
        let theme: &'static WhatsAppTheme = WhatsAppTheme::cached(t.dark);

        scroll = scroll.child(
            col()
                .key("chat/messages")
                .w_full()
                .pb(16.0)
                .selection_group(true)
                .growth(GrowthSpec::default())
                .virtual_rows_version(version)
                .on_visible_rows(move |s: &mut AppUiState, range| {
                    let ids: Vec<MessageId> = {
                        let list = s
                            .chat
                            .messages
                            .get(&older_chat)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        range
                            .clone()
                            .filter_map(|row_index| visible_rows.get(row_index))
                            .flat_map(|row| match row {
                                TimelineRowModel::Single(index) => vec![*index],
                                TimelineRowModel::Album(indices) => indices.clone(),
                            })
                            .filter_map(|index| list.get(index).map(|m| m.id.clone()))
                            .collect()
                    };
                    let downloading = s.download_visible_message_ids(&older_chat, &ids);
                    if range.start <= 5
                        && !s.chat.timeline.is_at_bottom()
                        && s.chat.has_more.get(&older_chat).copied() == Some(true)
                        && !s.chat.loading_older.contains(&older_chat)
                        && s.chat
                            .messages
                            .get(&older_chat)
                            .is_some_and(|l| l.len() >= 15)
                    {
                        s.request_older_messages(&older_chat);
                        return true;
                    }
                    downloading
                })
                .virtual_rows(
                    row_count,
                    64.0,
                    move |s: &AppUiState, row_index| -> Cow<'_, str> {
                        let Some(row) = key_rows.get(row_index) else {
                            return Cow::Owned(format!("msg-missing-{row_index}"));
                        };
                        let message_index = match row {
                            TimelineRowModel::Single(index) => *index,
                            TimelineRowModel::Album(indices) => {
                                indices.first().copied().unwrap_or(0)
                            }
                        };
                        match s
                            .chat
                            .messages
                            .get(&key_chat)
                            .and_then(|list| list.get(message_index))
                        {
                            Some(msg) => Cow::Owned(message_key(&msg.id)),
                            None => Cow::Owned(format!("msg-missing-{row_index}")),
                        }
                    },
                    move |s: &AppUiState, row_index| {
                        let Some(list) = s.chat.messages.get(&build_chat) else {
                            return el().h(64.0);
                        };
                        let Some(row) = build_rows.get(row_index) else {
                            return el().h(64.0);
                        };
                        let ctx = RowContext {
                            theme,
                            is_group,
                            own: own.as_ref().as_ref(),
                            scale,
                            pane_px,
                            bubble_max_w,
                            media_max_w,
                            now,
                        };
                        match row {
                            TimelineRowModel::Single(index) => {
                                let Some(msg) = list.get(*index) else {
                                    return el().h(64.0);
                                };
                                let prev = index.checked_sub(1).and_then(|j| list.get(j));
                                let new_day = prev
                                    .is_none_or(|p| !same_local_day(p.timestamp, msg.timestamp));
                                let continued = !new_day
                                    && prev.is_some_and(|p| {
                                        p.sender_id == msg.sender_id
                                            && p.outgoing == msg.outgoing
                                            && !matches!(p.kind, MessageKind::System(_))
                                            && msg.timestamp - p.timestamp < 15 * 60
                                    });
                                let row_version =
                                    message_row_version(s, msg, &ctx, new_day, continued);
                                memo(message_key(&msg.id), row_version, || {
                                    message_row(s, msg, &ctx, new_day, continued)
                                })
                            }
                            TimelineRowModel::Album(indices) => {
                                let selected: Vec<&MessageItem> = indices
                                    .iter()
                                    .filter_map(|index| list.get(*index))
                                    .collect();
                                let Some(first) = selected.first().copied() else {
                                    return el().h(64.0);
                                };
                                let first_index = indices.first().copied().unwrap_or(0);
                                let prev = first_index.checked_sub(1).and_then(|j| list.get(j));
                                let new_day = prev
                                    .is_none_or(|p| !same_local_day(p.timestamp, first.timestamp));
                                let continued = !new_day
                                    && prev.is_some_and(|p| {
                                        p.sender_id == first.sender_id
                                            && p.outgoing == first.outgoing
                                            && !matches!(p.kind, MessageKind::System(_))
                                            && first.timestamp - p.timestamp < 15 * 60
                                    });
                                let row_version =
                                    album_row_version(s, &selected, &ctx, new_day, continued);
                                memo(format!("album/{}", first.id), row_version, || {
                                    album_message_row(s, first, &selected, &ctx, new_day, continued)
                                })
                            }
                        }
                    },
                ),
        );
    }

    let mut host = el()
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .child(scroll.scroll_bar(&t.kit));

    let viewing_around = s.chat.viewing_around.contains(chat_id);
    if s.chat.timeline.is_far() || s.chat.timeline.unseen_below > 0 || viewing_around {
        let jump_chat = chat_id.clone();
        let unseen = s.chat.timeline.unseen_below;
        let mut btn = row()
            .key("chat/jump-latest")
            .pin(None, None, Some(18.0), Some(14.0))
            .h(36.0)
            .min_w(36.0)
            .px(if unseen > 0 { 12.0 } else { 0.0 })
            .gap(6.0)
            .center()
            .radius(18.0)
            .fill(t.header)
            .border(1.0, t.separator)
            .shadow(
                2.0,
                10.0,
                Color::BLACK.alpha(if t.dark { 0.35 } else { 0.16 }),
            )
            .hover(t.row_selected)
            .press(t.tok.press)
            .cursor(rune::Cursor::Pointer)
            .role("button")
            .label("Jump to latest messages")
            .focusable(true)
            .press_on_return()
            .preserve_focus_on_press(true)
            .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
                let _ = s.chat.timeline.step(TimelineEvent::ClearUnseen);
                s.set_highlighted_message(None);
                let was_around = s.leave_viewing_around(&jump_chat);
                let latest_ts = s
                    .chat_by_id(&jump_chat)
                    .map_or(0, |c| c.last_message_ts);
                let tail_ts = s
                    .chat
                    .messages
                    .get(&jump_chat)
                    .and_then(|l| l.last())
                    .map_or(0, |m| m.timestamp);
                if was_around || (latest_ts > 0 && tail_ts < latest_ts) {
                    s.request_scroll_bottom();
                    s.dispatch(UiCommand::LoadMessages {
                        chat: jump_chat.clone(),
                        before: None,
                        limit: DEFAULT_MESSAGE_PAGE_SIZE,
                    });
                } else {
                    let _ = s.chat.timeline.step(TimelineEvent::AtBottom(true));
                    if s.runtime.window.is_focused() && s.runtime.window.is_visible() {
                        s.mark_active_chat_read();
                    }
                    tx.scroll_to_bottom(TIMELINE_KEY);
                }
            });
        if unseen > 0 {
            btn = btn.child(
                el().h(20.0)
                    .min_w(20.0)
                    .px(5.0)
                    .radius(10.0)
                    .center()
                    .fill(t.accent)
                    .child(
                        text(unseen.min(99).to_string())
                            .font(typo::BADGE)
                            .color(t.on_accent),
                    ),
            );
        }
        btn = btn.child(icon(&glyphs::CHEVRON_DOWN, 16.0).color(t.text));
        host = host.child(btn);
    }

    host
}
fn cached_timeline_rows(
    s: &AppUiState,
    chat_id: &ChatId,
    msgs: &[MessageItem],
    selecting: bool,
) -> Rc<Vec<TimelineRowModel>> {
    let version = s
        .chat
        .messages_version
        .get(chat_id)
        .copied()
        .unwrap_or(0);
    let cached = {
        let cache = s.chat.timeline_rows_cache.borrow();
        cache.as_ref().and_then(
            |(cached_chat, cached_version, cached_len, cached_selecting, rows)| {
                (cached_chat == chat_id
                    && *cached_version == version
                    && *cached_len == msgs.len()
                    && *cached_selecting == selecting)
                    .then(|| Rc::clone(rows))
            },
        )
    };
    if let Some(rows) = cached {
        return rows;
    }
    let rows = Rc::new(if selecting {
        (0..msgs.len()).map(TimelineRowModel::Single).collect()
    } else {
        group_timeline_rows(msgs)
    });
    *s.chat.timeline_rows_cache.borrow_mut() = Some((
        chat_id.clone(),
        version,
        msgs.len(),
        selecting,
        Rc::clone(&rows),
    ));
    rows
}

fn load_older(s: &AppUiState, t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    let slot = row().key("chat/older").w_full().h(40.0).center();
    if s.chat.loading_older.contains(chat_id) {
        return slot.child(Spinner::new().size(18.0).build(&t.kit));
    }
    let chat = chat_id.clone();
    slot.child(
        Button::new("Load older messages")
            .variant(ButtonVariant::Ghost)
            .on_press(move |s: &mut AppUiState| s.request_older_messages(&chat))
            .build(&t.kit)
            .key("chat/load-older"),
    )
}

fn remote_history_button(s: &AppUiState, t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    if s.chat.fetching_remote_history.contains(chat_id) {
        return row()
            .w_full()
            .h(40.0)
            .center()
            .child(Spinner::new().size(16.0).build(&t.kit));
    }
    let chat = chat_id.clone();
    row().w_full().center().child(
        Button::new("Load older from phone")
            .variant(ButtonVariant::Ghost)
            .on_press(move |s: &mut AppUiState| s.request_remote_history(&chat))
            .build(&t.kit)
            .key("chat/fetch-remote-history"),
    )
}

fn encryption_notice(t: &WhatsAppTheme) -> El {
    row().w_full().center().px(16.0).pb(8.0).child(
        row()
            .key("chat/e2e")
            .w_full()
            .max_w(420.0)
            .px(12.0)
            .py(6.0)
            .gap(6.0)
            .center_y()
            .radius(8.0)
            .fill(t.warning.alpha(if t.dark { 0.14 } else { 0.16 }))
            .child(icon(&glyphs::LOCK, 12.0).color(t.text_secondary))
            .child(
                text(
                    "Messages are end-to-end encrypted. No one outside of this chat can read them.",
                )
                .font(META)
                .color(t.text_secondary)
                .wrap()
                .shrink()
                .min_w(0.0),
            ),
    )
}
pub fn jump_to_message(s: &mut AppUiState, tx: &mut Tx, chat: &ChatId, message_id: &MessageId) {
    s.set_highlighted_message(Some(message_id.clone()));
    let _ = s.chat.pending_jump.step(PendingJumpEvent::ClearAround);
    let loaded = s
        .chat
        .messages
        .get(chat)
        .is_some_and(|list| list.iter().any(|m| &m.id == message_id));
    if loaded {
        let target = s
            .chat
            .messages
            .get(chat)
            .and_then(|list| {
                let index = list.iter().position(|m| &m.id == message_id)?;
                let selecting = s.selection_active_for(chat);
                let rows = cached_timeline_rows(s, chat, list, selecting);
                let row = rows.iter().find(|row| match row {
                    TimelineRowModel::Single(i) => *i == index,
                    TimelineRowModel::Album(indices) => indices.contains(&index),
                })?;
                let first = match row {
                    TimelineRowModel::Single(i) => *i,
                    TimelineRowModel::Album(indices) => *indices.first()?,
                };
                list.get(first).map(|m| message_key(&m.id))
            })
            .unwrap_or_else(|| message_key(message_id));
        tx.scroll_center_in(TIMELINE_KEY, target);
    } else {
        s.request_messages_around(chat.clone(), message_id.clone(), DEFAULT_MESSAGE_PAGE_SIZE);
    }
}
