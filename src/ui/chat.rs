use std::borrow::Cow;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use rune::tok::TextStyle;
use rune::{
    Color, Cx, El, GrowthSpec, Icon, Key, PointerPress, ScrollSpec, Tx, col, el, icon, memo, row,
    text,
};
use rune_kit::{
    Button, ButtonVariant, IconButton, IconButtonVariant, ScrollBar, Spinner, TextInput, glyphs,
};

use crate::bridge::UiCommand;
use crate::domain::{
    ChatId, ChatSummary, ConnectionState, MediaMeta, MediaStatus, MessageId, MessageItem,
    MessageKind, PresenceState, QuotedMessage, ReceiptState, UserId,
};
use crate::theme::WhatsAppTheme;
use crate::ui::composer::composer_view;
use crate::ui::format::{
    EMOJI_ICON, INFO_ICON, MESSAGE_TEXT, RETRY_ICON, TICK_DOUBLE, TICK_SINGLE, format_date_divider,
    format_last_seen, format_time, now_ts, same_local_day,
};
use crate::ui::info_drawer::{DRAWER_WIDTH, drawer_commit_motion};
use crate::ui::root::{is_drawer_inline, sidebar_width};
use crate::ui::state::{
    AppUiState, ChatSearchState, ContextMenuState, ContextMenuTarget, DEFAULT_MESSAGE_PAGE_SIZE,
};
use crate::ui::typo;
use crate::ui::widgets::{fnv1a, formatted_body, initials_of, photo_avatar};

pub use crate::ui::widgets::identity_color;

pub const TIMELINE_KEY: &str = "chat/timeline";
pub const SEARCH_FOCUS_KEY: &str = "sidebar-search";
pub const CHAT_SEARCH_INPUT_KEY: &str = "chat/search-input";

const BUBBLE_MAX_W: f32 = 560.0;
const PANE_PX: f32 = 56.0;

pub(crate) static REPLY_ICON: Icon = Icon {
    name: "wa-reply",
    view: 16.0,
    body: r#"<path d="M6.5 4.5L2.5 8L6.5 11.5M3 8H9.5C11.7 8 13.5 9.5 13.5 12" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static MORE_ICON: Icon = Icon {
    name: "wa-more",
    view: 16.0,
    body: r#"<circle cx="3.5" cy="8" r="1.2" fill="currentColor"/><circle cx="8" cy="8" r="1.2" fill="currentColor"/><circle cx="12.5" cy="8" r="1.2" fill="currentColor"/>"#,
};

const TITLE: TextStyle = typo::HEADING;
const SUBTITLE: TextStyle = typo::CAPTION;
const META: TextStyle = typo::META;
const SENDER: TextStyle = typo::CAPTION_STRONG;
const PILL: TextStyle = typo::LABEL;

pub fn message_key(id: &MessageId) -> String {
    format!("msg/{id}")
}

pub fn chat_pane_view(
    s: &AppUiState,
    t: &WhatsAppTheme,
    cx: &mut Cx<AppUiState>,
    layer: &mut Vec<El>,
) -> El {
    let Some(chat_id) = s.active_chat.clone() else {
        return empty_state(t);
    };
    let scale = cx.env().scale;
    let (win_w, _) = cx.window_size();
    let drawer_take = if s.info_drawer_open && is_drawer_inline(win_w) {
        DRAWER_WIDTH + 1.0
    } else {
        0.0
    };
    let chat_w = (win_w - sidebar_width(win_w) - 1.0 - drawer_take).max(240.0);
    let pane_px = if chat_w < 520.0 {
        16.0
    } else if chat_w < 680.0 {
        28.0
    } else {
        PANE_PX
    };
    let bubble_max_w = (chat_w - pane_px * 2.0 - 96.0).clamp(180.0, BUBBLE_MAX_W);
    let media_max_w = (bubble_max_w - 22.0).clamp(160.0, 340.0);

    let summary = s.active_chat_summary();
    let mut pane = col()
        .key("chat-pane")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .grow(1.0)
        .shrink()
        .fill(t.chat_bg)
        .child(header(s, t, &chat_id, summary, scale));
    if s.chat_search.open {
        pane = pane.child(chat_search_bar(s, t));
    }
    pane.child(timeline(
        s,
        t,
        &chat_id,
        scale,
        pane_px,
        bubble_max_w,
        media_max_w,
    ))
    .child(composer_view(s, t, cx, layer))
}

fn empty_state(t: &WhatsAppTheme) -> El {
    let badge = el()
        .size(88.0, 88.0)
        .radius(44.0)
        .center()
        .fill(t.accent.alpha(0.12))
        .child(icon(&crate::ui::format::SEND_ICON, 40.0).color(t.accent));
    let kbd = |label: &str| {
        el().px(6.0)
            .py(2.0)
            .radius(5.0)
            .fill(t.tok.card)
            .border(1.0, t.separator)
            .child(text(label).font(typo::META_STRONG).color(t.text))
    };
    let primary_key = if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl"
    };
    let hint = row()
        .center_y()
        .gap(4.0)
        .child(text("Press").font(SUBTITLE).color(t.text_secondary))
        .child(kbd(primary_key))
        .child(kbd("K"))
        .child(
            text("to jump to a chat")
                .font(SUBTITLE)
                .color(t.text_secondary),
        );
    let lock = row()
        .center_y()
        .gap(6.0)
        .child(icon(&glyphs::LOCK, 13.0).color(t.text_secondary))
        .child(
            text("Your personal messages are end-to-end encrypted")
                .font(META)
                .color(t.text_secondary),
        );
    col()
        .key("chat-empty")
        .w_full()
        .h_full()
        .grow(1.0)
        .shrink()
        .fill(t.chat_bg)
        .border_sides([0.0, 0.0, 6.0, 0.0], t.accent)
        .center()
        .gap(14.0)
        .padding(32.0)
        .child(col().grow(1.0))
        .child(badge)
        .child(text("WhatsApp for Desktop").font(typo::DISPLAY).color(t.text))
        .child(
            text("Send and receive messages from your computer. Your phone stays the source of truth.")
                .font(typo::UI)
                .color(t.text_secondary)
                .max_w(420.0)
                .wrap(),
        )
        .child(hint)
        .child(col().grow(1.0))
        .child(lock)
}

fn header(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    summary: Option<&ChatSummary>,
    scale: f32,
) -> El {
    let k = &t.kit;
    let title = summary.map_or_else(
        || chat_id.as_str().split('@').next().unwrap_or("").to_owned(),
        |c| c.title.clone(),
    );
    let initials = summary.map_or_else(|| initials_of(&title), |c| c.initials.clone());
    let is_group = s.is_active_chat_group();
    let (subtitle, live) = header_subtitle(s, chat_id, summary, is_group);

    let mut info = col()
        .grow(1.0)
        .shrink()
        .gap(1.0)
        .child(text(title).font(TITLE).color(t.text).truncate());
    if !subtitle.is_empty() {
        info = info.child(
            text(subtitle)
                .key("chat/subtitle")
                .font(SUBTITLE)
                .color(if live { t.accent } else { t.text_secondary })
                .truncate(),
        );
    }
    let toggle_info = move |s: &mut AppUiState, tx: &mut Tx| {
        drawer_commit_motion(tx, !s.info_drawer_open);
        toggle_info_drawer(s, is_group);
    };
    let avatar_path = summary.and_then(|c| c.avatar_path.as_deref());
    let identity = row()
        .key("chat/identity")
        .grow(1.0)
        .shrink()
        .center_y()
        .gap(12.0)
        .cursor(rune::Cursor::Pointer)
        .on_press_tx(toggle_info)
        .child(photo_avatar(
            s,
            t,
            chat_id.as_str(),
            &initials,
            avatar_path,
            40.0,
            scale,
        ))
        .child(info);

    let search = IconButton::new(&glyphs::SEARCH)
        .variant(IconButtonVariant::GhostMuted)
        .label("Search in chat")
        .pressed(s.chat_search.open)
        .on_press_tx(|s: &mut AppUiState, tx| {
            if s.chat_search.open {
                close_chat_search(s);
            } else {
                open_chat_search(s, tx);
            }
        })
        .build(k)
        .key("chat/search");
    let info_button = IconButton::new(&INFO_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label(if is_group {
            "Group info"
        } else {
            "Contact info"
        })
        .pressed(s.info_drawer_open)
        .on_press_tx(toggle_info)
        .build(k)
        .key("chat/info-toggle");

    row()
        .key("chat/header")
        .w_full()
        .h(60.0)
        .px(16.0)
        .gap(6.0)
        .center_y()
        .fill(t.header)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
        .child(identity)
        .child(search)
        .child(info_button)
}

pub fn open_chat_search(s: &mut AppUiState, tx: &mut Tx) {
    s.chat_search.open = true;
    s.chat_search.query.focused = true;
    tx.focus(CHAT_SEARCH_INPUT_KEY, true);
}

pub fn close_chat_search(s: &mut AppUiState) {
    s.chat_search = ChatSearchState::default();
    s.highlighted_message = None;
    s.pending_around = None;
    s.pending_reveal = None;
    s.pending_focus_composer = true;
}

pub fn step_chat_search(s: &mut AppUiState, delta: isize, tx: &mut Tx) {
    let len = s.chat_search.hits.len();
    if len == 0 {
        return;
    }
    let next = (s.chat_search.index as isize + delta).rem_euclid(len as isize) as usize;
    s.chat_search.index = next;
    let hit = s.chat_search.hits[next].clone();
    jump_to_message(s, tx, &hit.chat_id, &hit.message_id);
}

fn chat_search_bar(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    let total = s.chat_search.hits.len();
    let count_text = if s.chat_search.query.text.trim().is_empty() {
        String::new()
    } else if s.chat_search.searching {
        "Searching…".to_owned()
    } else if total == 0 {
        "No matches".to_owned()
    } else {
        format!("{} / {}", s.chat_search.index + 1, total)
    };
    let input = TextInput::new(&s.chat_search.query)
        .placeholder("Search in this chat…")
        .label("Search in this chat")
        .leading_icon(&glyphs::SEARCH)
        .clear_button()
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.chat_search.query)
        .on_change(|s: &mut AppUiState, _tx| s.trigger_chat_search())
        .on_submit(|s: &mut AppUiState, tx| step_chat_search(s, 1, tx))
        .on_action(|s: &mut AppUiState, _tx| {
            s.chat_search.query = rune::TextEdit::default();
            s.trigger_chat_search();
        })
        .on_key(|s: &mut AppUiState, key, tx| match key.key {
            Key::Escape => {
                close_chat_search(s);
                true
            }
            Key::Enter if key.mods.shift => {
                step_chat_search(s, -1, tx);
                true
            }
            _ => false,
        })
        .build(k)
        .key(CHAT_SEARCH_INPUT_KEY);
    let prev = IconButton::new(&glyphs::CHEVRON_UP)
        .variant(IconButtonVariant::GhostMuted)
        .label("Previous match")
        .disabled(total == 0)
        .on_press_tx(|s: &mut AppUiState, tx| step_chat_search(s, -1, tx))
        .build(k)
        .preserve_focus_on_press(true)
        .key("chat/search-prev");
    let next = IconButton::new(&glyphs::CHEVRON_DOWN)
        .variant(IconButtonVariant::GhostMuted)
        .label("Next match")
        .disabled(total == 0)
        .on_press_tx(|s: &mut AppUiState, tx| step_chat_search(s, 1, tx))
        .build(k)
        .preserve_focus_on_press(true)
        .key("chat/search-next");
    let close = IconButton::new(&glyphs::CLOSE)
        .variant(IconButtonVariant::GhostMuted)
        .label("Close search")
        .on_press(close_chat_search)
        .build(k)
        .key("chat/search-close");

    let mut bar = row()
        .key("chat/search-bar")
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .fill(t.header)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
        .child(el().grow(1.0).shrink().min_w(0.0).child(input));
    if !count_text.is_empty() {
        bar = bar.child(
            text(count_text)
                .key("chat/search-count")
                .font(SUBTITLE)
                .color(t.text_secondary),
        );
    }
    bar.child(prev).child(next).child(close)
}

pub fn toggle_info_drawer(s: &mut AppUiState, is_group: bool) {
    s.info_drawer_open = !s.info_drawer_open;
    if s.info_drawer_open
        && let Some(chat) = s.active_chat.clone()
    {
        if is_group {
            s.dispatch(UiCommand::FetchGroupInfo { chat });
        } else {
            s.dispatch(UiCommand::FetchContactInfo {
                user: UserId::new(chat.as_str()),
            });
        }
    }
}

pub fn header_subtitle(
    s: &AppUiState,
    chat_id: &ChatId,
    summary: Option<&ChatSummary>,
    is_group: bool,
) -> (String, bool) {
    let presence = s.presences.get(chat_id).copied();
    let typing = summary.map(|c| c.typing_users.as_slice()).unwrap_or(&[]);
    if !typing.is_empty() {
        let verb = if presence == Some(PresenceState::Recording) {
            "recording audio…"
        } else {
            "typing…"
        };
        if !is_group {
            return (verb.into(), true);
        }
        let names = match typing {
            [one] => format!("{one} is"),
            [a, b] => format!("{a} and {b} are"),
            [a, rest @ ..] => format!("{a} and {} others are", rest.len()),
            [] => unreachable!(),
        };
        return (format!("{names} {verb}"), true);
    }
    match presence {
        Some(PresenceState::Composing) if !is_group => return ("typing…".into(), true),
        Some(PresenceState::Recording) if !is_group => return ("recording audio…".into(), true),
        _ => {}
    }
    if is_group {
        return (group_subtitle(s, chat_id), false);
    }
    match presence {
        Some(PresenceState::Available) => ("online".into(), false),
        Some(PresenceState::LastSeen(ts)) => (format_last_seen(ts, now_ts()), false),
        _ => (String::new(), false),
    }
}

fn group_subtitle(s: &AppUiState, chat_id: &ChatId) -> String {
    let Some(info) = s.group_info.get(chat_id) else {
        return "Click here for group info".into();
    };
    let mut names: Vec<String> = info
        .participants
        .iter()
        .take(5)
        .map(|p| {
            p.name.clone().unwrap_or_else(|| {
                p.id.as_str().split('@').next().unwrap_or("").to_owned()
            })
        })
        .collect();
    if info.participants.len() > 5 {
        names.push(format!("+{} more", info.participants.len() - 5));
    }
    if names.is_empty() {
        "No participants".into()
    } else {
        format!("{} participants · {}", info.participants.len(), names.join(", "))
    }
}

fn timeline(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    scale: f32,
    pane_px: f32,
    bubble_max_w: f32,
    media_max_w: f32,
) -> El {
    let msgs = s.messages.get(chat_id).map(Vec::as_slice).unwrap_or(&[]);
    let is_group = s.is_active_chat_group();
    let own = Rc::new(s.own_user_id.clone().or_else(|| own_user_id(msgs)));
    let now = now_ts();
    let has_more = s.has_more.get(chat_id).copied();

    let banner = if msgs.is_empty() && has_more.is_none() {
        row()
            .w_full()
            .py(40.0)
            .center()
            .child(Spinner::new().build(&t.kit))
    } else if has_more != Some(false) && !msgs.is_empty() {
        load_older(s, t, chat_id)
    } else if !msgs.is_empty()
        && s.connection == ConnectionState::Connected
        && !s.remote_history_exhausted.contains(chat_id)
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
        .scroll(ScrollSpec::stick_bottom())
        .on_at_bottom(move |s: &mut AppUiState, at: bool| {
            s.timeline_at_bottom = at;
            if at {
                s.unseen_below = 0;
                if s.window_focused
                    && s.window_visible
                    && !s.viewing_around.contains(&at_bottom_chat)
                {
                    s.mark_active_chat_read();
                }
            }
        })
        .on_far_from_bottom(120.0, |s: &mut AppUiState, far: bool| {
            s.timeline_far_from_bottom = far;
        })
        .child(col().w_full().pt(12.0).child(banner));

    if msgs.is_empty() {
        scroll = scroll.child(col().key("chat/messages").w_full().pb(16.0));
    } else {
        let mut version_hasher = std::collections::hash_map::DefaultHasher::new();
        chat_id.hash(&mut version_hasher);
        s.messages_version
            .get(chat_id)
            .copied()
            .unwrap_or(0)
            .hash(&mut version_hasher);
        msgs.len().hash(&mut version_hasher);
        let version = version_hasher.finish();

        let count = msgs.len();
        let key_chat = chat_id.clone();
        let build_chat = chat_id.clone();
        let older_chat = chat_id.clone();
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
                    if range.start <= 5
                        && !s.timeline_at_bottom
                        && s.has_more.get(&older_chat).copied() == Some(true)
                        && !s.loading_older.contains(&older_chat)
                        && s.messages.get(&older_chat).is_some_and(|l| l.len() >= 15)
                    {
                        s.request_older_messages(&older_chat);
                        return true;
                    }
                    false
                })
                .virtual_rows(
                    count,
                    64.0,
                    move |s: &AppUiState, i| -> Cow<'_, str> {
                        match s.messages.get(&key_chat).and_then(|list| list.get(i)) {
                            Some(msg) => Cow::Owned(message_key(&msg.id)),
                            None => Cow::Owned(format!("msg-missing-{i}")),
                        }
                    },
                    move |s: &AppUiState, i| {
                        let Some(list) = s.messages.get(&build_chat) else {
                            return el().h(64.0);
                        };
                        let Some(msg) = list.get(i) else {
                            return el().h(64.0);
                        };
                        let prev = i.checked_sub(1).and_then(|j| list.get(j));
                        let new_day =
                            prev.is_none_or(|p| !same_local_day(p.timestamp, msg.timestamp));
                        let continued = !new_day
                            && prev.is_some_and(|p| {
                                p.sender_id == msg.sender_id
                                    && p.outgoing == msg.outgoing
                                    && !matches!(p.kind, MessageKind::System(_))
                                    && msg.timestamp - p.timestamp < 15 * 60
                            });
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
                        let row_version =
                            message_row_version(s, msg, &ctx, new_day, continued);
                        memo(message_key(&msg.id), row_version, || {
                            message_row(s, msg, &ctx, new_day, continued)
                        })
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

    let viewing_around = s.viewing_around.contains(chat_id);
    if s.timeline_far_from_bottom || s.unseen_below > 0 || viewing_around {
        let jump_chat = chat_id.clone();
        let unseen = s.unseen_below;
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
            .shadow(2.0, 10.0, Color::BLACK.alpha(if t.dark { 0.35 } else { 0.16 }))
            .hover(t.row_selected)
            .press(t.tok.press)
            .cursor(rune::Cursor::Pointer)
            .role("button")
            .label("Jump to latest messages")
            .focusable(true)
            .press_on_return()
            .preserve_focus_on_press(true)
            .on_press_tx(move |s: &mut AppUiState, tx| {
                s.unseen_below = 0;
                s.highlighted_message = None;
                let was_around = s.viewing_around.remove(&jump_chat);
                let latest_ts = s
                    .chats
                    .iter()
                    .find(|c| c.id == jump_chat)
                    .map_or(0, |c| c.last_message_ts);
                let tail_ts = s
                    .messages
                    .get(&jump_chat)
                    .and_then(|l| l.last())
                    .map_or(0, |m| m.timestamp);
                if was_around || (latest_ts > 0 && tail_ts < latest_ts) {
                    s.pending_scroll_bottom = true;
                    s.dispatch(UiCommand::LoadMessages {
                        chat: jump_chat.clone(),
                        before: None,
                        limit: DEFAULT_MESSAGE_PAGE_SIZE,
                    });
                } else {
                    s.timeline_at_bottom = true;
                    if s.window_focused && s.window_visible {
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

struct RowContext<'a> {
    theme: &'a WhatsAppTheme,
    is_group: bool,
    own: Option<&'a UserId>,
    scale: f32,
    pane_px: f32,
    bubble_max_w: f32,
    media_max_w: f32,
    now: i64,
}

fn message_row_version(
    s: &AppUiState,
    msg: &MessageItem,
    ctx: &RowContext<'_>,
    new_day: bool,
    continued: bool,
) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    msg.id.hash(&mut h);
    msg.timestamp.hash(&mut h);
    msg.sender_id.hash(&mut h);
    msg.sender_name.hash(&mut h);
    msg.outgoing.hash(&mut h);
    msg.edited.hash(&mut h);
    msg.deleted.hash(&mut h);
    msg.starred.hash(&mut h);
    msg.forwarded.hash(&mut h);
    msg.receipt.hash(&mut h);
    if let Some(q) = &msg.reply_to {
        q.message_id.hash(&mut h);
        q.sender_name.hash(&mut h);
        q.preview.hash(&mut h);
    }
    for r in &msg.reactions {
        r.emoji.hash(&mut h);
        r.sender_id.hash(&mut h);
    }
    hash_message_kind(&msg.kind, &mut h);
    ctx.is_group.hash(&mut h);
    new_day.hash(&mut h);
    continued.hash(&mut h);
    ctx.own.hash(&mut h);
    (s.highlighted_message.as_ref() == Some(&msg.id)).hash(&mut h);
    (s.highlight_fading.as_ref() == Some(&msg.id)).hash(&mut h);
    let playing_this = s
        .playing_audio
        .as_ref()
        .is_some_and(|(c, i)| c == &msg.chat_id && i == &msg.id);
    playing_this.hash(&mut h);
    if playing_this {
        s.audio_paused.hash(&mut h);
        (s.audio_position_secs as u32).hash(&mut h);
        ((s.audio_progress * 40.0) as u32).hash(&mut h);
    }
    ctx.theme.dark.hash(&mut h);
    ctx.scale.to_bits().hash(&mut h);
    (ctx.pane_px.round() as i32).hash(&mut h);
    (ctx.bubble_max_w.round() as i32).hash(&mut h);
    (ctx.media_max_w.round() as i32).hash(&mut h);
    s.image_cache.is_some().hash(&mut h);
    if new_day {
        (ctx.now / 3600).hash(&mut h);
    }
    h.finish()
}

fn hash_media_meta(media: &MediaMeta, h: &mut impl Hasher) {
    media.mime_type.hash(h);
    media.size_bytes.hash(h);
    media.width.hash(h);
    media.height.hash(h);
    media.local_path.hash(h);
    media.thumbnail_path.hash(h);
    match &media.status {
        MediaStatus::NotDownloaded => 0u8.hash(h),
        MediaStatus::Downloading(p) => {
            1u8.hash(h);
            ((p.clamp(0.0, 1.0) * 100.0).round() as u32).hash(h);
        }
        MediaStatus::Ready => 2u8.hash(h),
        MediaStatus::Failed(err) => {
            3u8.hash(h);
            err.hash(h);
        }
    }
}

fn hash_message_kind(kind: &MessageKind, h: &mut impl Hasher) {
    match kind {
        MessageKind::Text(body) => {
            0u8.hash(h);
            body.hash(h);
        }
        MessageKind::Image { media, caption } => {
            1u8.hash(h);
            hash_media_meta(media, h);
            caption.hash(h);
        }
        MessageKind::Video {
            media,
            caption,
            duration_secs,
        } => {
            2u8.hash(h);
            hash_media_meta(media, h);
            caption.hash(h);
            duration_secs.hash(h);
        }
        MessageKind::Audio {
            media,
            duration_secs,
            ptt,
            waveform,
        } => {
            3u8.hash(h);
            hash_media_meta(media, h);
            duration_secs.hash(h);
            ptt.hash(h);
            waveform.hash(h);
        }
        MessageKind::Document {
            media,
            file_name,
            caption,
        } => {
            4u8.hash(h);
            hash_media_meta(media, h);
            file_name.hash(h);
            caption.hash(h);
        }
        MessageKind::Sticker { media } => {
            5u8.hash(h);
            hash_media_meta(media, h);
        }
        MessageKind::System(body) => {
            6u8.hash(h);
            body.hash(h);
        }
        MessageKind::Unavailable => 7u8.hash(h),
    }
}

fn load_older(s: &AppUiState, t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    let slot = row().key("chat/older").w_full().h(40.0).center();
    if s.loading_older.contains(chat_id) {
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
    if s.fetching_remote_history.contains(chat_id) {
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

fn date_divider(t: &WhatsAppTheme, ts: i64, now: i64) -> El {
    row()
        .key(format!("day/{ts}"))
        .w_full()
        .center()
        .py(10.0)
        .child(
            el().px(12.0)
                .py(5.0)
                .radius(8.0)
                .fill(t.header)
                .shadow(1.0, 2.0, Color::BLACK.alpha(0.08))
                .child(
                    text(format_date_divider(ts, now))
                        .font(PILL)
                        .color(t.text_secondary),
                ),
        )
}

pub fn own_user_id(msgs: &[MessageItem]) -> Option<UserId> {
    msgs.iter()
        .find(|m| m.outgoing && !m.sender_id.as_str().is_empty())
        .map(|m| m.sender_id.clone())
}

fn message_row(
    s: &AppUiState,
    msg: &MessageItem,
    ctx: &RowContext<'_>,
    new_day: bool,
    continued: bool,
) -> El {
    let t = ctx.theme;
    let key = message_key(&msg.id);
    let inner = if let MessageKind::System(body) = &msg.kind
        && !msg.deleted
    {
        row().w_full().center().py(6.0).px(ctx.pane_px).child(
            el().px(12.0)
                .py(5.0)
                .radius(8.0)
                .fill(t.header)
                .max_w(ctx.bubble_max_w)
                .min_w(0.0)
                .child(
                    text(body.clone())
                        .font(PILL)
                        .color(t.text_secondary)
                        .wrap_anywhere(),
                ),
        )
    } else {
        let mut stack = col().max_w(ctx.bubble_max_w).min_w(0.0).shrink();
        stack = if msg.outgoing {
            stack.items_end()
        } else {
            stack.self_start()
        };
        stack = stack.child(bubble(
            s,
            msg,
            ctx,
            ctx.is_group && !msg.outgoing && !continued,
            continued,
        ));
        if let Some(reactions) = reactions_row(t, msg, ctx.own, ctx.bubble_max_w) {
            stack = stack.child(reactions);
        }

        let actions = (!msg.deleted).then(|| hover_actions(t, msg).group_opacity(0.0, 1.0));

        let mut line = row()
            .w_full()
            .px(ctx.pane_px)
            .pt(if continued { 2.0 } else { 8.0 })
            .gap(6.0)
            .center_y()
            .hover_group();
        if msg.outgoing {
            line = line.justify_end();
            if let Some(bar) = actions {
                line = line.child(bar);
            }
            line.child(stack)
        } else {
            line = line.child(stack);
            if let Some(bar) = actions {
                line = line.child(bar);
            }
            line
        }
    };

    if new_day {
        col()
            .key(key)
            .w_full()
            .child(date_divider(t, msg.timestamp, ctx.now))
            .child(inner)
    } else {
        inner.key(key)
    }
}

fn hover_actions(t: &WhatsAppTheme, msg: &MessageItem) -> El {
    let chat_react = msg.chat_id.clone();
    let id_react = msg.id.clone();
    let quote = QuotedMessage {
        message_id: msg.id.clone(),
        sender_name: if msg.outgoing {
            "You".into()
        } else {
            msg.sender_name.clone()
        },
        preview: msg.kind.preview(),
    };
    let chat_more = msg.chat_id.clone();
    let id_more = msg.id.clone();

    let btn = |key: String, glyph: &'static Icon, label: &'static str| {
        el().key(key)
            .size(26.0, 26.0)
            .radius(13.0)
            .center()
            .role("button")
            .label(label)
            .help(label)
            .cursor(rune::Cursor::Pointer)
            .hover(t.row_selected)
            .press(t.tok.press)
            .preserve_focus_on_press(true)
            .child(icon(glyph, 14.0).color(t.text_secondary))
    };

    row()
        .key(format!("hover-actions/{}", msg.id))
        .h(30.0)
        .px(3.0)
        .gap(1.0)
        .center_y()
        .radius(15.0)
        .fill(t.header)
        .border(1.0, t.separator)
        .shadow(1.0, 4.0, Color::BLACK.alpha(if t.dark { 0.30 } else { 0.12 }))
        .child(
            btn(format!("hover-react/{}", msg.id), &EMOJI_ICON, "React").on_press(
                move |s: &mut AppUiState| {
                    s.reaction_picker_for = Some((chat_react.clone(), id_react.clone()));
                },
            ),
        )
        .child(
            btn(format!("hover-reply/{}", msg.id), &REPLY_ICON, "Reply").on_press(
                move |s: &mut AppUiState| {
                    s.cancel_edit_preserving_draft();
                    s.reply_to = Some(quote.clone());
                    s.composer_draft.focused = true;
                    s.pending_focus_composer = true;
                },
            ),
        )
        .child(
            btn(format!("hover-more/{}", msg.id), &MORE_ICON, "More actions").on_press_tx(
                move |s: &mut AppUiState, tx| {
                    let at = tx.press_point().map_or(
                        PointerPress { x: 200.0, y: 200.0 },
                        |pt| PointerPress {
                            x: pt.window_x,
                            y: pt.window_y,
                        },
                    );
                    s.context_menu = Some(ContextMenuState {
                        target: ContextMenuTarget::Message {
                            chat_id: chat_more.clone(),
                            message_id: id_more.clone(),
                        },
                        at,
                    });
                },
            ),
        )
}

fn bubble(
    s: &AppUiState,
    msg: &MessageItem,
    ctx: &RowContext<'_>,
    show_sender: bool,
    continued: bool,
) -> El {
    let t = ctx.theme;
    let sticker = matches!(msg.kind, MessageKind::Sticker { .. }) && !msg.deleted;
    let fill = if sticker {
        t.chat_bg.alpha(0.0)
    } else if msg.outgoing {
        t.bubble_outgoing
    } else {
        t.bubble_incoming
    };
    let corners = match (continued, msg.outgoing) {
        (false, true) => [9.0, 2.0, 9.0, 9.0],
        (false, false) => [2.0, 9.0, 9.0, 9.0],
        _ => [9.0; 4],
    };
    let chat_id = msg.chat_id.clone();
    let message_id = msg.id.clone();
    let mut b = col()
        .key(format!("bubble/{}", msg.id))
        .max_w(ctx.bubble_max_w)
        .min_w(0.0)
        .shrink()
        .corners(corners)
        .fill(fill)
        .px(9.0)
        .pt(6.0)
        .pb(5.0)
        .gap(3.0)
        .on_secondary_press(move |s: &mut AppUiState, at: PointerPress, _tx| {
            s.context_menu = Some(ContextMenuState {
                target: ContextMenuTarget::Message {
                    chat_id: chat_id.clone(),
                    message_id: message_id.clone(),
                },
                at,
            });
        });
    if !sticker {
        b = b.shadow(
            1.0,
            1.5,
            Color::BLACK.alpha(if t.dark { 0.25 } else { 0.10 }),
        );
    }
    if s.highlighted_message.as_ref() == Some(&msg.id) {
        b = b.outline(2.0, 2.0, t.accent);
    } else if s.highlight_fading.as_ref() == Some(&msg.id) {
        b = b.outline(2.0, 2.0, t.accent.alpha(0.0));
    }
    if show_sender {
        b = b.child(
            text(msg.sender_name.clone())
                .key(format!("sender/{}", msg.id))
                .font(SENDER)
                .color(identity_color(t, msg.sender_id.as_str()))
                .truncate(),
        );
    }
    if msg.forwarded && !msg.deleted {
        b = b.child(
            row()
                .key(format!("forwarded/{}", msg.id))
                .gap(4.0)
                .center_y()
                .child(icon(&glyphs::ARROW_RIGHT, 11.0).color(t.text_secondary))
                .child(
                    text("Forwarded")
                        .font(META.italic())
                        .color(t.text_secondary),
                ),
        );
    }
    if let Some(quote) = msg.reply_to.as_ref().filter(|_| !msg.deleted) {
        b = b.child(quote_card(t, &msg.chat_id, &msg.id, quote));
    }

    let footer = footer(t, msg);
    if msg.deleted {
        let label = if msg.outgoing {
            "You deleted this message"
        } else {
            "This message was deleted"
        };
        return b.child(
            row()
                .key(format!("deleted/{}", msg.id))
                .gap(10.0)
                .items_end()
                .child(
                    row()
                        .gap(5.0)
                        .center_y()
                        .shrink()
                        .child(icon(&glyphs::CIRCLE_X, 14.0).color(t.text_secondary))
                        .child(
                            text(label)
                                .font(MESSAGE_TEXT.italic())
                                .color(t.text_secondary),
                        ),
                )
                .child(footer),
        );
    }
    match &msg.kind {
        MessageKind::Text(body) if body.chars().count() <= 40 && !body.contains('\n') => b.child(
            row()
                .min_w(0.0)
                .gap(10.0)
                .items_end()
                .child(formatted_body(t, body).shrink().min_w(0.0))
                .child(footer.mb(-1.0)),
        ),
        MessageKind::Text(body) => b
            .child(formatted_body(t, body).min_w(0.0))
            .child(footer.self_end()),
        _ => b
            .child(crate::ui::media::rich_media_body_scaled(
                msg,
                s,
                t,
                ctx.scale,
                ctx.media_max_w,
            ))
            .child(footer.self_end()),
    }
}

fn quote_card(
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    msg_id: &MessageId,
    quote: &QuotedMessage,
) -> El {
    let bar_color = identity_color(t, &quote.sender_name);
    let chat = chat_id.clone();
    let target = quote.message_id.clone();
    row()
        .key(format!("quote/{msg_id}"))
        .w_full()
        .min_w(0.0)
        .corners([6.0; 4])
        .clip_rounded(6.0)
        .fill(t.text.alpha(0.06))
        .cursor(rune::Cursor::Pointer)
        .on_press_tx(move |s: &mut AppUiState, tx| jump_to_message(s, tx, &chat, &target))
        .child(el().w(4.0).fill(bar_color))
        .child(
            col()
                .shrink()
                .min_w(0.0)
                .px(8.0)
                .py(5.0)
                .gap(1.0)
                .child(
                    text(quote.sender_name.clone())
                        .font(SENDER)
                        .color(bar_color)
                        .truncate(),
                )
                .child(
                    text(quote.preview.clone())
                        .font(typo::CAPTION)
                        .color(t.text_secondary)
                        .wrap_anywhere()
                        .max_lines(2),
                ),
        )
}

pub fn jump_to_message(s: &mut AppUiState, tx: &mut Tx, chat: &ChatId, message_id: &MessageId) {
    s.highlighted_message = Some(message_id.clone());
    s.pending_around = None;
    let loaded = s
        .messages
        .get(chat)
        .is_some_and(|list| list.iter().any(|m| &m.id == message_id));
    if loaded {
        tx.scroll_center_in(TIMELINE_KEY, message_key(message_id));
    } else {
        s.request_messages_around(chat.clone(), message_id.clone(), DEFAULT_MESSAGE_PAGE_SIZE);
    }
}

fn footer(t: &WhatsAppTheme, msg: &MessageItem) -> El {
    let mut f = row().gap(3.0).center_y().h(15.0);
    if msg.edited && !msg.deleted {
        f = f.child(
            text("edited")
                .font(META.italic())
                .color(t.bubble_meta)
                .mr(2.0),
        );
    }
    if msg.starred {
        f = f.child(icon(&glyphs::STAR_FILLED, 11.0).color(t.bubble_meta));
    }
    f = f.child(
        text(format_time(msg.timestamp))
            .font(META)
            .color(t.bubble_meta),
    );
    if msg.outgoing && !msg.deleted {
        f = f.child(receipt(t, msg));
    }
    f
}

fn receipt(t: &WhatsAppTheme, msg: &MessageItem) -> El {
    match msg.receipt {
        ReceiptState::Pending => icon(&glyphs::CLOCK, 12.0)
            .color(t.bubble_meta)
            .key(format!("receipt/{}", msg.id))
            .label("Pending"),
        ReceiptState::Sent => icon(&TICK_SINGLE, 16.0).color(t.bubble_meta).label("Sent"),
        ReceiptState::Delivered => icon(&TICK_DOUBLE, 16.0)
            .color(t.bubble_meta)
            .label("Delivered"),
        ReceiptState::Read => icon(&TICK_DOUBLE, 16.0).color(t.read_tick).label("Read"),
        ReceiptState::Failed => {
            let chat = msg.chat_id.clone();
            let message_id = msg.id.clone();
            row()
                .key(format!("retry/{}", msg.id))
                .gap(3.0)
                .center_y()
                .px(4.0)
                .radius(4.0)
                .hover(t.danger.alpha(0.12))
                .role("button")
                .label("Not sent. Retry")
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .child(icon(&RETRY_ICON, 12.0).color(t.danger))
                .child(
                    text("Retry")
                        .font(typo::META_STRONG)
                        .color(t.danger),
                )
                .on_press(move |s: &mut AppUiState| {
                    s.dispatch(UiCommand::RetrySend {
                        chat: chat.clone(),
                        message_id: message_id.clone(),
                    });
                })
        }
    }
}

pub fn aggregate_reactions(msg: &MessageItem, own: Option<&UserId>) -> Vec<(String, usize, bool)> {
    let mut out: Vec<(String, usize, bool)> = Vec::new();
    for r in msg.reactions.iter().filter(|r| !r.emoji.is_empty()) {
        let mine = own.is_some_and(|o| o == &r.sender_id);
        match out.iter_mut().find(|(e, ..)| e == &r.emoji) {
            Some(entry) => {
                entry.1 += 1;
                entry.2 |= mine;
            }
            None => out.push((r.emoji.clone(), 1, mine)),
        }
    }
    out
}

fn reactions_row(
    t: &WhatsAppTheme,
    msg: &MessageItem,
    own: Option<&UserId>,
    bubble_max_w: f32,
) -> Option<El> {
    let agg = aggregate_reactions(msg, own);
    if agg.is_empty() || msg.deleted {
        return None;
    }
    let mut pills = row()
        .gap(4.0)
        .mt(-4.0)
        .px(8.0)
        .flex_wrap()
        .max_w(bubble_max_w);
    for (emoji, count, mine) in agg {
        let chat = msg.chat_id.clone();
        let message_id = msg.id.clone();
        let send = if mine { String::new() } else { emoji.clone() };
        let mut pill = row()
            .key(format!("reaction/{}/{emoji}", msg.id))
            .h(24.0)
            .px(7.0)
            .gap(4.0)
            .center_y()
            .radius(12.0)
            .fill(t.header)
            .border(
                1.0,
                if mine {
                    t.accent.alpha(0.7)
                } else {
                    t.bubble_border
                },
            )
            .shadow(1.0, 2.0, Color::BLACK.alpha(0.08))
            .hover(t.row_selected)
            .role("button")
            .focusable(true)
            .press_on_return()
            .label(if mine {
                format!("Remove your {emoji} reaction")
            } else {
                format!("React with {emoji}")
            })
            .child(text(emoji.clone()).font(TextStyle::new(13.0, 400.0)))
            .on_press(move |s: &mut AppUiState| {
                s.dispatch(UiCommand::React {
                    chat: chat.clone(),
                    message_id: message_id.clone(),
                    emoji: send.clone(),
                });
            });
        if count > 1 {
            pill = pill.child(text(count.to_string()).font(META).color(t.text_secondary));
        }
        pills = pills.child(pill);
    }
    Some(pills)
}

pub fn waveform_bars(waveform: &[u8], bars: usize, seed: &str) -> Vec<f32> {
    if waveform.is_empty() {
        let h = fnv1a(seed);
        return (0..bars)
            .map(|i| 0.25 + 0.5 * (((h >> (i % 60)) & 7) as f32 / 7.0))
            .collect();
    }
    (0..bars)
        .map(|i| {
            let a = i * waveform.len() / bars;
            let b = ((i + 1) * waveform.len() / bars)
                .max(a + 1)
                .min(waveform.len());
            let peak = waveform[a..b].iter().copied().max().unwrap_or(0);
            (f32::from(peak.min(100)) / 100.0).max(0.08)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use rune::{Env, Runtime};

    use super::*;
    use crate::domain::{ChatKind, ChatSummary, MediaMeta, Reaction};

    const CHAT: &str = "1555@s.whatsapp.net";

    fn view(s: &AppUiState, cx: &mut Cx<AppUiState>) -> El {
        let t = WhatsAppTheme::new(false);
        let mut layer = Vec::new();
        let pane = chat_pane_view(s, &t, cx, &mut layer);
        col().w_full().h_full().child(pane).children(layer)
    }

    fn runtime(s: AppUiState) -> Runtime<AppUiState> {
        let mut rt = Runtime::new(s, view, (960.0, 1400.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt
    }

    fn has_key(rt: &Runtime<AppUiState>, key: &str) -> bool {
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(key) && !e.exiting)
    }

    fn texts(rt: &Runtime<AppUiState>) -> Vec<String> {
        rt.elements().into_iter().filter_map(|e| e.text).collect()
    }

    fn msg(id: &str, outgoing: bool, ts: i64, kind: MessageKind) -> MessageItem {
        MessageItem {
            id: MessageId::new(id),
            chat_id: ChatId::new(CHAT),
            sender_id: UserId::new(if outgoing { "me@s.whatsapp.net" } else { CHAT }),
            sender_name: if outgoing { "You".into() } else { "Ana".into() },
            outgoing,
            timestamp: ts,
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

    fn chat_state(messages: Vec<MessageItem>) -> AppUiState {
        let chat = ChatId::new(CHAT);
        let mut s = AppUiState {
            active_chat: Some(chat.clone()),
            ..Default::default()
        };
        s.chats.push(ChatSummary {
            id: chat.clone(),
            kind: ChatKind::Direct,
            title: "Ana Lima".into(),
            avatar_path: None,
            initials: "AL".into(),
            last_message_preview: String::new(),
            last_message_ts: 0,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
        });
        s.messages.insert(chat.clone(), messages);
        s.has_more.insert(chat, true);
        s
    }

    #[test]
    fn empty_state_without_active_chat() {
        let rt = runtime(AppUiState::default());
        assert!(has_key(&rt, "chat-empty"));
        assert!(texts(&rt).iter().any(|t| t == "WhatsApp for Desktop"));
    }

    #[test]
    fn renders_messages_dividers_and_states() {
        let now = now_ts();
        let mut deleted = msg("m3", false, now - 30, MessageKind::Text("secret".into()));
        deleted.deleted = true;
        let mut failed = msg("m4", true, now - 20, MessageKind::Text("oops".into()));
        failed.receipt = ReceiptState::Failed;
        let mut reacted = msg(
            "m2",
            true,
            now - 60,
            MessageKind::Text("*bold* move".into()),
        );
        reacted.edited = true;
        reacted.reactions = vec![
            Reaction {
                emoji: "👍".into(),
                sender_id: UserId::new(CHAT),
                sender_name: None,
            },
            Reaction {
                emoji: "👍".into(),
                sender_id: UserId::new("me@s.whatsapp.net"),
                sender_name: None,
            },
        ];
        reacted.reply_to = Some(QuotedMessage {
            message_id: MessageId::new("m1"),
            sender_name: "Ana".into(),
            preview: "hello".into(),
        });
        let s = chat_state(vec![
            msg(
                "m0",
                false,
                now - 3 * 86_400,
                MessageKind::System("Ana joined".into()),
            ),
            msg("m1", false, now - 90, MessageKind::Text("hello".into())),
            reacted,
            deleted,
            failed,
        ]);
        let mut rt = runtime(s);
        let all = texts(&rt);
        assert!(all.iter().any(|t| t == "Ana Lima"));
        assert!(all.iter().any(|t| t == "Today"));
        assert!(
            all.iter().any(|t| t == "bold move"),
            "markers stripped: {all:?}"
        );
        assert!(all.iter().any(|t| t == "This message was deleted"));
        assert!(all.iter().any(|t| t == "edited"));
        assert!(all.iter().any(|t| t == "Ana joined"));
        assert!(has_key(&rt, "quote/m2"));
        assert!(has_key(&rt, "chat/load-older"));

        rt.click("reaction/m2/👍");
        rt.frame(0.0);
        assert_eq!(
            rt.state.dispatched_commands.last(),
            Some(&UiCommand::React {
                chat: ChatId::new(CHAT),
                message_id: MessageId::new("m2"),
                emoji: String::new()
            })
        );

        rt.click("retry/m4");
        rt.frame(0.0);
        assert_eq!(
            rt.state.dispatched_commands.last(),
            Some(&UiCommand::RetrySend {
                chat: ChatId::new(CHAT),
                message_id: MessageId::new("m4")
            })
        );

        rt.click("quote/m2");
        rt.frame(0.0);
        assert_eq!(rt.state.highlighted_message, Some(MessageId::new("m1")));

        rt.click("chat/load-older");
        rt.frame(0.0);
        assert!(matches!(
            rt.state.dispatched_commands.last(),
            Some(UiCommand::LoadMessages {
                before: Some(_),
                ..
            })
        ));
        assert!(rt.state.loading_older.contains(&ChatId::new(CHAT)));
        assert!(has_key(&rt, "chat/older"));
        assert!(!has_key(&rt, "chat/load-older"));
    }

    #[test]
    fn right_click_opens_message_context_menu() {
        let now = now_ts();
        let mut rt = runtime(chat_state(vec![msg(
            "m1",
            false,
            now,
            MessageKind::Text("hi".into()),
        )]));
        let r = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("bubble/m1"))
            .expect("bubble")
            .rect;
        let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.0);
        let menu = rt.state.context_menu.as_ref().expect("context menu");
        assert_eq!(
            menu.target,
            ContextMenuTarget::Message {
                chat_id: ChatId::new(CHAT),
                message_id: MessageId::new("m1")
            }
        );
    }

    #[test]
    fn remote_history_button_shows_when_local_history_ends() {
        use crate::bridge::BackendEvent;

        let now = now_ts();
        let chat = ChatId::new(CHAT);
        let mut s = chat_state(vec![msg(
            "m1",
            false,
            now,
            MessageKind::Text("hi".into()),
        )]);
        s.has_more.insert(chat.clone(), false);
        let rt = runtime(s);
        assert!(!has_key(&rt, "chat/fetch-remote-history"));

        let mut s = chat_state(vec![msg(
            "m1",
            false,
            now,
            MessageKind::Text("hi".into()),
        )]);
        s.has_more.insert(chat.clone(), false);
        s.connection = ConnectionState::Connected;
        let mut rt = runtime(s);
        assert!(has_key(&rt, "chat/fetch-remote-history"));
        rt.click("chat/fetch-remote-history");
        rt.frame(0.0);
        assert_eq!(
            rt.state.dispatched_commands.last(),
            Some(&UiCommand::FetchRemoteHistory {
                chat: chat.clone(),
                oldest_id: MessageId::new("m1"),
                oldest_from_me: false,
                oldest_timestamp: now,
                count: DEFAULT_MESSAGE_PAGE_SIZE as u32,
            })
        );
        assert!(!has_key(&rt, "chat/fetch-remote-history"));

        rt.state.apply_event(BackendEvent::RemoteHistoryFetched {
            chat,
            added: 0,
        });
        rt.frame(0.0);
        assert!(!has_key(&rt, "chat/fetch-remote-history"));
    }

    #[test]
    fn header_shows_typing_and_toggles_info() {
        let mut s = chat_state(vec![]);
        s.chats[0].typing_users = vec!["Ana".into()];
        let mut rt = runtime(s);
        assert!(texts(&rt).iter().any(|t| t == "typing…"));
        rt.click("chat/info-toggle");
        rt.frame(0.0);
        assert!(rt.state.info_drawer_open);

        let mut s = chat_state(vec![]);
        s.presences
            .insert(ChatId::new(CHAT), PresenceState::Available);
        assert_eq!(
            header_subtitle(&s, &ChatId::new(CHAT), s.chats.first(), false),
            ("online".into(), false)
        );
    }

    #[test]
    fn group_info_toggle_fetches_metadata() {
        let mut s = AppUiState {
            active_chat: Some(ChatId::new("1203@g.us")),
            ..Default::default()
        };
        toggle_info_drawer(&mut s, true);
        assert_eq!(
            s.dispatched_commands,
            vec![UiCommand::FetchGroupInfo {
                chat: ChatId::new("1203@g.us")
            }]
        );
        toggle_info_drawer(&mut s, true);
        assert_eq!(s.dispatched_commands.len(), 1);
    }

    #[test]
    fn media_download_dispatches() {
        let now = now_ts();
        let doc = MessageKind::Document {
            media: MediaMeta {
                size_bytes: Some(2_400_000),
                ..Default::default()
            },
            file_name: "report.pdf".into(),
            caption: None,
        };
        let mut rt = runtime(chat_state(vec![msg("d1", false, now, doc)]));
        assert!(texts(&rt).iter().any(|t| t.contains("2.4 MB") && t.contains("PDF")));
        rt.click("media-download/d1");
        rt.frame(0.0);
        assert_eq!(
            rt.state.dispatched_commands.last(),
            Some(&UiCommand::DownloadMedia {
                chat: ChatId::new(CHAT),
                message_id: MessageId::new("d1")
            })
        );
    }

    #[test]
    fn waveform_resamples() {
        assert_eq!(waveform_bars(&[0, 100, 50, 50], 2, "x"), vec![1.0, 0.5]);
        assert_eq!(waveform_bars(&[], 5, "x").len(), 5);
        assert_eq!(waveform_bars(&[100], 3, "x").len(), 3);
    }

    #[test]
    fn long_url_wraps_inside_bubble_bounds() {
        let long_url = format!("https://example.com/{}", "a".repeat(260));
        let now = now_ts();
        let rt = runtime(chat_state(vec![msg(
            "url1",
            false,
            now,
            MessageKind::Text(long_url),
        )]));
        let bubble = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("bubble/url1"))
            .expect("bubble");
        assert!(
            bubble.rect[2] <= BUBBLE_MAX_W + 1.0,
            "bubble width {} exceeded max {}",
            bubble.rect[2],
            BUBBLE_MAX_W
        );
    }

    #[test]
    fn in_chat_search_opens_steps_and_closes() {
        let now = now_ts();
        let mut rt = runtime(chat_state(vec![
            msg("m1", false, now - 20, MessageKind::Text("alpha one".into())),
            msg("m2", true, now - 10, MessageKind::Text("alpha two".into())),
        ]));
        rt.click("chat/search");
        rt.frame(0.0);
        assert!(rt.state.chat_search.open);
        assert!(has_key(&rt, "chat/search-bar"));

        rt.update(|s, _| {
            s.chat_search.query = rune::TextEdit::new("alpha");
            s.trigger_chat_search();
            let req = s.chat_search.request_id;
            s.apply_event(crate::bridge::BackendEvent::SearchResults {
                request_id: req,
                hits: vec![
                    crate::domain::SearchHit {
                        chat_id: ChatId::new(CHAT),
                        chat_title: "Ana Lima".into(),
                        message_id: MessageId::new("m1"),
                        sender_name: "Ana".into(),
                        timestamp: now - 20,
                        snippet: "alpha one".into(),
                        highlights: vec![(0, 5)],
                    },
                    crate::domain::SearchHit {
                        chat_id: ChatId::new(CHAT),
                        chat_title: "Ana Lima".into(),
                        message_id: MessageId::new("m2"),
                        sender_name: "You".into(),
                        timestamp: now - 10,
                        snippet: "alpha two".into(),
                        highlights: vec![(0, 5)],
                    },
                ],
            });
        });
        rt.frame(0.0);
        assert_eq!(rt.state.highlighted_message, Some(MessageId::new("m1")));
        assert!(texts(&rt).iter().any(|t| t == "1 / 2"));

        rt.click("chat/search-next");
        rt.frame(0.0);
        assert_eq!(rt.state.chat_search.index, 1);
        assert_eq!(rt.state.highlighted_message, Some(MessageId::new("m2")));

        rt.click("chat/search-close");
        rt.frame(0.0);
        assert!(!rt.state.chat_search.open);
        assert!(rt.state.highlighted_message.is_none());
    }

    #[test]
    fn forwarded_message_renders_forwarded_indicator() {
        let mut forwarded = msg("fwd1", true, 1_700_000_000, MessageKind::Text("hello".into()));
        forwarded.forwarded = true;
        let mut rt = runtime(chat_state(vec![forwarded]));
        rt.frame(0.0);
        assert!(rt
            .elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("forwarded/fwd1")));
        assert!(texts(&rt).iter().any(|t| t == "Forwarded"));
    }
}
