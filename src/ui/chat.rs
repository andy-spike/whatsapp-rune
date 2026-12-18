use std::borrow::Cow;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use rune::tok::TextStyle;
use rune::{
    Color, Cx, El, GrowthSpec, Icon, Key, PointerPress, ScrollSpec, SurfaceFit, Tx, col, el,
    icon, memo, row, text,
};
use rune_kit::{
    Button, ButtonVariant, IconButton, IconButtonVariant, ScrollBar, Spinner, TextInput, glyphs,
};

use crate::bridge::UiCommand;
use crate::domain::{
    ChatId, ChatSummary, ConnectionState, LinkPreview, MediaMeta, MediaStatus, MessageId,
    MessageItem, MessageKind, PresenceState, QuotedMessage, ReceiptState, UserId,
};
use crate::theme::WhatsAppTheme;
use crate::ui::composer::composer_view;
use crate::ui::format::{
    EMOJI_ICON, INFO_ICON, MESSAGE_TEXT, RETRY_ICON, TICK_DOUBLE, TICK_SINGLE, format_date_divider,
    format_last_seen, format_time, local_day_start, now_ts, open_link, parse_date_input,
    phone_display, same_local_day,
};
use crate::ui::sidebar::PIN;
use crate::ui::info_drawer::drawer_commit_motion;
use crate::ui::root::{NAV_RAIL_WIDTH, drawer_width, is_drawer_inline, sidebar_width};
use crate::ui::state::{
    AppUiState, ChatSearchState, ContextMenuState, ContextMenuTarget, DEFAULT_MESSAGE_PAGE_SIZE,
    message_selectable,
};
use crate::ui::typo;
use crate::ui::widgets::{
    fnv1a, formatted_body, initials_of, mention_labels, photo_avatar, previewable_avatar,
};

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
    let drawer_take = if s.info_drawer_open && is_drawer_inline(s.settings.sidebar_width, win_w) {
        drawer_width(&s.settings, win_w) + 1.0
    } else {
        0.0
    };
    let chat_w = (win_w
        - NAV_RAIL_WIDTH
        - sidebar_width(s.settings.sidebar_width, win_w)
        - 2.0
        - drawer_take)
        .max(240.0);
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
    if let Some(banner) = pinned_banner(s, t, &chat_id, summary) {
        pane = pane.child(banner);
    }
    if s.chat_search.open {
        pane = pane.child(chat_search_bar(s, t));
    }
    let bottom = if s.selection_active_for(&chat_id) {
        bulk_action_bar(s, t, &chat_id)
    } else {
        composer_view(s, t, cx, layer)
    };
    pane.child(timeline(
        s,
        t,
        &chat_id,
        scale,
        pane_px,
        bubble_max_w,
        media_max_w,
    ))
    .child(bottom)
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
            text("Send and receive messages from your computer. Your chats stay in sync with your phone.")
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
        |c| phone_display(&c.title),
    );
    let initials = summary.map_or_else(|| initials_of(&title), |c| c.initials.clone());
    let is_group = s.is_active_chat_group();
    let (subtitle, live) = header_subtitle(s, chat_id, summary, is_group);

    let mut info = col()
        .grow(1.0)
        .shrink()
        .gap(1.0)
        .child(text(title.clone()).font(TITLE).color(t.text).truncate());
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
        .on_press(toggle_info)
        .child(previewable_avatar(
            photo_avatar(s, t, chat_id.as_str(), &initials, avatar_path, 40.0, scale)
                .key("chat/avatar"),
            chat_id,
            avatar_path,
            &title,
        ))
        .child(info);

    let call_disabled = s.active_call.is_some()
        || !matches!(
            s.connection,
            ConnectionState::Connected | ConnectionState::Syncing { .. }
        );
    let voice_call_chat = chat_id.clone();
    let voice_call = IconButton::new(&crate::ui::active_call::VOICE_CALL_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label("Voice call")
        .help("Voice call")
        .disabled(call_disabled)
        .on_press(move |s: &mut AppUiState| {
            if s.active_call.is_some()
                || !matches!(
                    s.connection,
                    ConnectionState::Connected | ConnectionState::Syncing { .. }
                )
            {
                return;
            }
            s.dispatch(UiCommand::StartVoiceCall {
                chat: voice_call_chat.clone(),
            });
        })
        .build(k)
        .key("chat-voice-call");
    let search = IconButton::new(&glyphs::SEARCH)
        .variant(IconButtonVariant::GhostMuted)
        .label("Search in chat")
        .pressed(s.chat_search.open)
        .on_press(|s: &mut AppUiState, tx: &mut Tx| {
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
        .on_press(toggle_info)
        .build(k)
        .key("chat/info-toggle");

    let mut bar = row()
        .key("chat/header")
        .w_full()
        .h(60.0)
        .px(16.0)
        .gap(6.0)
        .center_y()
        .fill(t.header)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
        .child(identity);
    if let Some(summary) = summary.filter(|summary| summary.ephemeral_expiration > 0) {
        let secs = summary.ephemeral_expiration;
        let human = ephemeral_human(secs);
        let indicator = row()
            .key("chat/ephemeral")
            .h(24.0)
            .px(8.0)
            .gap(4.0)
            .center_y()
            .radius(12.0)
            .fill(t.text.alpha(0.06))
            .role("status")
            .label(format!("Disappearing messages: {human}"))
            .help(format!("Disappearing messages: {human}"))
            .child(icon(&glyphs::CLOCK, 13.0).color(t.text_secondary))
            .child(text(ephemeral_label(secs)).font(PILL).color(t.text_secondary));
        bar = bar.child(indicator);
    }
    bar.child(voice_call).child(search).child(info_button)
}

pub fn ephemeral_label(secs: u32) -> String {
    match secs {
        86_400 => "24h".to_owned(),
        604_800 => "7d".to_owned(),
        7_776_000 => "90d".to_owned(),
        secs if secs >= 86_400 && secs % 86_400 == 0 => format!("{}d", secs / 86_400),
        secs if secs >= 3_600 && secs % 3_600 == 0 => format!("{}h", secs / 3_600),
        secs if secs >= 60 && secs % 60 == 0 => format!("{}m", secs / 60),
        secs => format!("{secs}s"),
    }
}

fn ephemeral_human(secs: u32) -> String {
    match secs {
        86_400 => "24 hours".to_owned(),
        604_800 => "7 days".to_owned(),
        7_776_000 => "90 days".to_owned(),
        secs => ephemeral_label(secs),
    }
}

fn pinned_banner(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    summary: Option<&ChatSummary>,
) -> Option<El> {
    let summary = summary?;
    let message_id = summary.pinned_message_id.as_ref()?;
    if summary.pinned_until.is_some_and(|until| until <= now_ts()) {
        return None;
    }
    let preview = s
        .message(chat_id, message_id)
        .filter(|message| !message.deleted)
        .map(|message| message.kind.preview())
        .unwrap_or_else(|| "Pinned message".to_owned());
    let jump_chat = chat_id.clone();
    let jump_id = message_id.clone();
    let open = row()
        .key("chat/pinned-open")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .cursor(rune::Cursor::Pointer)
        .role("button")
        .label("Pinned message")
        .focusable(true)
        .press_on_return()
        .hover(t.tok.hover)
        .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
            jump_to_message(s, tx, &jump_chat, &jump_id);
        })
        .child(icon(&PIN, 14.0).color(t.accent))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(0.0)
                .child(
                    text("Pinned message")
                        .font(typo::META_STRONG)
                        .color(t.accent),
                )
                .child(
                    text(preview)
                        .font(META)
                        .color(t.text_secondary)
                        .truncate(),
                ),
        );
    let unpin_chat = chat_id.clone();
    let unpin_id = message_id.clone();
    let unpin = IconButton::new(&glyphs::CLOSE)
        .variant(IconButtonVariant::GhostMuted)
        .label("Unpin message")
        .help("Unpin")
        .on_press(move |s: &mut AppUiState| {
            if let Some(chat) = s.chat_mut(&unpin_chat) {
                chat.pinned_message_id = None;
                chat.pinned_until = None;
            }
            s.dispatch(UiCommand::UnpinMessage {
                chat: unpin_chat.clone(),
                message_id: unpin_id.clone(),
            });
        })
        .build(&t.kit)
        .key("chat/pinned-unpin");
    Some(
        row()
            .key("chat/pinned")
            .w_full()
            .h(42.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .fill(t.header)
            .border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
            .child(open)
            .child(unpin),
    )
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

fn submit_date_jump(s: &mut AppUiState) {
    let Some(timestamp) = parse_date_input(&s.chat_search.date_input.text) else {
        s.push_toast("Enter a date as YYYY-MM-DD", true);
        return;
    };
    jump_to_date(s, timestamp);
}

fn jump_to_date(s: &mut AppUiState, timestamp: i64) {
    let Some(chat) = s.active_chat.clone() else {
        return;
    };
    s.request_jump_to_date(chat, timestamp);
}

fn date_preset_timestamp(days: i64) -> Option<i64> {
    local_day_start(now_ts().saturating_sub(days.saturating_mul(86_400)))
}

fn date_jump_popover(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    let input = TextInput::new(&s.chat_search.date_input)
        .placeholder("YYYY-MM-DD")
        .label("Jump to date")
        .plain()
        .height(32.0)
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.chat_search.date_input)
        .on_submit(|s: &mut AppUiState, _tx| submit_date_jump(s))
        .on_key(|s: &mut AppUiState, key, _tx| match key.key {
            Key::Escape => {
                s.chat_search.date_popover_open = false;
                true
            }
            _ => false,
        })
        .build(k)
        .key("chat/search-date-input");
    let go = el()
        .key("chat/search-date-go")
        .role("button")
        .label("Jump to date")
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(rune::Cursor::Pointer)
        .h(32.0)
        .px(12.0)
        .center_y()
        .radius(16.0)
        .fill(t.accent)
        .hover(t.accent.alpha(0.86))
        .press(t.tok.press)
        .on_press(|s: &mut AppUiState| submit_date_jump(s))
        .child(text("Go").font(typo::LABEL).color(t.on_accent));
    let mut top = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(el().w(138.0).child(input))
        .child(go);
    for (label, key, days) in [
        ("Yesterday", "chat/search-date-yesterday", 1i64),
        ("1 week ago", "chat/search-date-week", 7),
        ("1 month ago", "chat/search-date-month", 30),
    ] {
        top = top.child(el().grow(1.0));
        top = top.child(
            el()
                .key(key)
                .role("button")
                .label(label)
                .focusable(true)
                .press_on_return()
                .press_on_down()
                .cursor(rune::Cursor::Pointer)
                .h(28.0)
                .px(9.0)
                .center_y()
                .radius(14.0)
                .fill(t.text.alpha(0.06))
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    if let Some(timestamp) = date_preset_timestamp(days) {
                        jump_to_date(s, timestamp);
                    } else {
                        s.push_toast("Could not resolve that date", true);
                    }
                })
                .child(text(label).font(typo::META_STRONG).color(t.text_secondary)),
        );
    }
    col()
        .key("chat/search-date-popover")
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(6.0)
        .fill(t.header)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(text("Jump to date").font(SUBTITLE).color(t.text_secondary))
                .child(el().grow(1.0)),
        )
        .child(top)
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
    let date_toggle = IconButton::new(&glyphs::CALENDAR)
        .variant(IconButtonVariant::GhostMuted)
        .label("Jump to date")
        .help("Jump to date")
        .pressed(s.chat_search.date_popover_open)
        .on_press(|s: &mut AppUiState| {
            let open = !s.chat_search.date_popover_open;
            s.chat_search.date_popover_open = open;
            s.chat_search.date_input = if open {
                let mut edit = rune::TextEdit::default();
                edit.focused = true;
                edit
            } else {
                rune::TextEdit::default()
            };
        })
        .build(k)
        .key("chat/search-date-toggle");
    let prev = IconButton::new(&glyphs::CHEVRON_UP)
        .variant(IconButtonVariant::GhostMuted)
        .label("Previous match")
        .disabled(total == 0)
        .on_press(|s: &mut AppUiState, tx: &mut Tx| step_chat_search(s, -1, tx))
        .build(k)
        .preserve_focus_on_press(true)
        .key("chat/search-prev");
    let next = IconButton::new(&glyphs::CHEVRON_DOWN)
        .variant(IconButtonVariant::GhostMuted)
        .label("Next match")
        .disabled(total == 0)
        .on_press(|s: &mut AppUiState, tx: &mut Tx| step_chat_search(s, 1, tx))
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
    bar = bar
        .child(date_toggle)
        .child(prev)
        .child(next)
        .child(close);
    if !s.chat_search.date_popover_open {
        return bar;
    }
    col()
        .w_full()
        .child(bar)
        .child(date_jump_popover(s, t))
}

pub fn toggle_info_drawer(s: &mut AppUiState, is_group: bool) {
    if s.info_drawer_open {
        crate::ui::info_drawer::close_info_drawer(s);
        return;
    }
    s.info_drawer_open = true;
    if let Some(chat) = s.active_chat.clone() {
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
            p.name
                .clone()
                .unwrap_or_else(|| p.id.as_str().split('@').next().unwrap_or("").to_owned())
        })
        .collect();
    if info.participants.len() > 5 {
        names.push(format!("+{} more", info.participants.len() - 5));
    }
    if names.is_empty() {
        "No participants".into()
    } else {
        format!(
            "{} participants · {}",
            info.participants.len(),
            names.join(", ")
        )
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
        let selecting = s.selection_active_for(chat_id);
        let rows = Rc::new(if selecting {
            (0..msgs.len()).map(TimelineRowModel::Single).collect()
        } else {
            group_timeline_rows(msgs)
        });
        let mut version_hasher = std::collections::hash_map::DefaultHasher::new();
        chat_id.hash(&mut version_hasher);
        s.messages_version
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
                        let list = s.messages.get(&older_chat).map(Vec::as_slice).unwrap_or(&[]);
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
                        && !s.timeline_at_bottom
                        && s.has_more.get(&older_chat).copied() == Some(true)
                        && !s.loading_older.contains(&older_chat)
                        && s.messages.get(&older_chat).is_some_and(|l| l.len() >= 15)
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
                            .messages
                            .get(&key_chat)
                            .and_then(|list| list.get(message_index))
                        {
                            Some(msg) => Cow::Owned(message_key(&msg.id)),
                            None => Cow::Owned(format!("msg-missing-{row_index}")),
                        }
                    },
                    move |s: &AppUiState, row_index| {
                        let Some(list) = s.messages.get(&build_chat) else {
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
                                let new_day =
                                    prev.is_none_or(|p| !same_local_day(p.timestamp, msg.timestamp));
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
                                let new_day = prev.is_none_or(|p| {
                                    !same_local_day(p.timestamp, first.timestamp)
                                });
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
                                    album_message_row(
                                        s, first, &selected, &ctx, new_day, continued,
                                    )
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimelineRowModel {
    Single(usize),
    Album(Vec<usize>),
}

fn album_eligible(msg: &MessageItem) -> bool {
    if msg.deleted
        || msg.edited
        || msg.view_once
        || msg.reply_to.is_some()
        || !msg.reactions.is_empty()
    {
        return false;
    }
    let MessageKind::Image { caption, .. } = &msg.kind else {
        return false;
    };
    caption.as_deref().is_none_or(|caption| caption.trim().is_empty())
}

fn same_album_sender(a: &MessageItem, b: &MessageItem) -> bool {
    a.sender_id == b.sender_id
        && a.outgoing == b.outgoing
        && b.timestamp >= a.timestamp
        && b.timestamp - a.timestamp <= 60
}

pub fn group_timeline_rows(messages: &[MessageItem]) -> Vec<TimelineRowModel> {
    let mut rows = Vec::new();
    let mut i = 0;
    while i < messages.len() {
        let mut end = i + 1;
        if album_eligible(&messages[i]) {
            while end < messages.len()
                && album_eligible(&messages[end])
                && same_album_sender(&messages[end - 1], &messages[end])
            {
                end += 1;
            }
        }
        if end - i >= 2 {
            rows.push(TimelineRowModel::Album((i..end).collect()));
            i = end;
        } else {
            rows.push(TimelineRowModel::Single(i));
            i += 1;
        }
    }
    rows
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
    msg.view_once.hash(&mut h);
    msg.view_once_opened.hash(&mut h);
    msg.kept.hash(&mut h);
    msg.ephemeral_expiration.hash(&mut h);
    if let Some(preview) = &msg.link_preview {
        preview.url.hash(&mut h);
        preview.title.hash(&mut h);
        preview.description.hash(&mut h);
        preview.canonical_url.hash(&mut h);
        preview.thumbnail_path.hash(&mut h);
    }
    if let Some(q) = &msg.reply_to {
        q.message_id.hash(&mut h);
        q.sender_name.hash(&mut h);
        q.preview.hash(&mut h);
        q.thumbnail_path.hash(&mut h);
    }
    for r in &msg.reactions {
        r.emoji.hash(&mut h);
        r.sender_id.hash(&mut h);
    }
    hash_message_kind(&msg.kind, &mut h);
    for m in mention_labels(s, msg) {
        m.label.hash(&mut h);
        m.target.hash(&mut h);
    }
    ctx.is_group.hash(&mut h);
    new_day.hash(&mut h);
    continued.hash(&mut h);
    ctx.own.hash(&mut h);
    (s.highlighted_message.as_ref() == Some(&msg.id)).hash(&mut h);
    (s.highlight_fading.as_ref() == Some(&msg.id)).hash(&mut h);
    s.poll_votes_open
        .contains(&(msg.chat_id.clone(), msg.id.clone()))
        .hash(&mut h);
    s.own_user_id.hash(&mut h);
    s.reaction_picker_for
        .as_ref()
        .is_some_and(|(c, i)| c == &msg.chat_id && i == &msg.id)
        .hash(&mut h);
    s.reaction_details_for
        .as_ref()
        .is_some_and(|(c, i, _)| c == &msg.chat_id && i == &msg.id)
        .hash(&mut h);
    s.selection_active_for(&msg.chat_id).hash(&mut h);
    s.is_message_selected(&msg.chat_id, &msg.id).hash(&mut h);
    let playing_this = s
        .playing_audio
        .as_ref()
        .is_some_and(|(c, i)| c == &msg.chat_id && i == &msg.id);
    playing_this.hash(&mut h);
    if playing_this {
        s.audio_paused.hash(&mut h);
        s.audio_speed.to_bits().hash(&mut h);
        (s.audio_position_secs as u32).hash(&mut h);
        ((s.audio_progress * 40.0) as u32).hash(&mut h);
    }
    let video_active = s
        .video_playback
        .is_active_for(&msg.chat_id, &msg.id);
    video_active.hash(&mut h);
    if video_active && let Some(status) = s.video_playback.status() {
        status.playing.hash(&mut h);
        status.muted.hash(&mut h);
        status.frame_index.hash(&mut h);
        ((status.progress.clamp(0.0, 1.0) * 100.0) as u32).hash(&mut h);
    }
    s.video_is_loading(&msg.chat_id, &msg.id).hash(&mut h);
    match s.inline_gif_cache.preview_image(&msg.chat_id, &msg.id) {
        Some(image) => {
            true.hash(&mut h);
            image.id().hash(&mut h);
        }
        None => false.hash(&mut h),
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
    s.comment_count(&msg.chat_id, &msg.id).hash(&mut h);
    s.is_announcement_chat(&msg.chat_id).hash(&mut h);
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
            gif_playback,
        } => {
            2u8.hash(h);
            hash_media_meta(media, h);
            caption.hash(h);
            duration_secs.hash(h);
            gif_playback.hash(h);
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
        MessageKind::Sticker { media, sound } => {
            5u8.hash(h);
            hash_media_meta(media, h);
            sound.hash(h);
        }
        MessageKind::Poll {
            question,
            options,
            selectable_count,
            is_quiz,
            correct_option,
            votes,
        } => {
            8u8.hash(h);
            question.hash(h);
            for option in options {
                option.name.hash(h);
            }
            selectable_count.hash(h);
            is_quiz.hash(h);
            correct_option.hash(h);
            for vote in votes {
                vote.voter_id.hash(h);
                vote.voter_name.hash(h);
                for selected in &vote.selected {
                    selected.hash(h);
                }
                vote.timestamp.hash(h);
            }
        }
        MessageKind::Event {
            name,
            description,
            start_time,
            end_time,
            location_name,
            location_address,
            join_link,
            canceled,
            extra_guests_allowed,
            responses,
        } => {
            9u8.hash(h);
            name.hash(h);
            description.hash(h);
            start_time.hash(h);
            end_time.hash(h);
            location_name.hash(h);
            location_address.hash(h);
            join_link.hash(h);
            canceled.hash(h);
            extra_guests_allowed.hash(h);
            for response in responses {
                response.user_id.hash(h);
                response.user_name.hash(h);
                response.status.hash(h);
                response.extra_guests.hash(h);
                response.timestamp.hash(h);
            }
        }
        MessageKind::Location {
            latitude,
            longitude,
            name,
            address,
            live,
        } => {
            10u8.hash(h);
            latitude.to_bits().hash(h);
            longitude.to_bits().hash(h);
            name.hash(h);
            address.hash(h);
            live.hash(h);
        }
        MessageKind::ContactCard { contacts } => {
            11u8.hash(h);
            for contact in contacts {
                contact.display_name.hash(h);
                contact.vcard.hash(h);
                contact.phones.hash(h);
            }
        }
        MessageKind::GroupInvite {
            group_jid,
            group_name,
            invite_code,
            expiration,
            caption,
        } => {
            12u8.hash(h);
            group_jid.hash(h);
            group_name.hash(h);
            invite_code.hash(h);
            expiration.hash(h);
            caption.hash(h);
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
        let selecting = s.selection_active_for(&msg.chat_id);
        let selectable = message_selectable(msg);
        let selected = s.is_message_selected(&msg.chat_id, &msg.id);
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

        let reacting = s
            .reaction_picker_for
            .as_ref()
            .is_some_and(|(c, i)| c == &msg.chat_id && i == &msg.id);
        let actions = (!msg.deleted && !selecting).then(|| {
            let bar = hover_actions(t, msg);
            if reacting {
                bar
            } else {
                bar.group_opacity(0.0, 1.0)
            }
        });

        let mut line = row()
            .w_full()
            .px(ctx.pane_px)
            .pt(if continued { 2.0 } else { 8.0 })
            .gap(6.0)
            .center_y()
            .hover_group();
        if selecting && selectable {
            let (select_chat, select_id) = (msg.chat_id.clone(), msg.id.clone());
            let mut mark = el()
                .key(format!("select/{}", msg.id))
                .size(22.0, 22.0)
                .radius(11.0)
                .center()
                .role("checkbox")
                .label("Select message")
                .checked(selected)
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .on_press({
                    let (chat, id) = (select_chat.clone(), select_id.clone());
                    move |s: &mut AppUiState| {
                        s.toggle_message_selection(&chat, &id);
                    }
                });
            if selected {
                mark = mark
                    .fill(t.accent)
                    .child(icon(&glyphs::CHECK_SMALL, 14.0).color(t.on_accent));
            } else {
                mark = mark
                    .border(1.5, t.text_secondary.alpha(0.75))
                    .fill(t.header.alpha(0.35));
            }
            line = line
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut AppUiState| {
                    s.toggle_message_selection(&select_chat, &select_id);
                })
                .child(mark);
        }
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

fn bulk_action_bar(s: &AppUiState, t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    let ids = s.selected_message_ids_in_order(chat_id);
    let count = ids.len();
    let should_star = s.selected_should_star(chat_id);
    let can_delete_everyone = s.selected_can_delete_for_everyone(chat_id);
    let forward_chat = chat_id.clone();
    let forward_ids = ids.clone();
    let forward = el().key("bulk-forward").child(
        Button::new("Forward")
            .variant(ButtonVariant::Ghost)
            .disabled(count == 0)
            .on_press(move |s: &mut AppUiState| {
                if forward_ids.is_empty() {
                    return;
                }
                crate::ui::menus::open_forward_dialog(
                    s,
                    forward_chat.clone(),
                    forward_ids.clone(),
                );
            })
            .build(&t.kit),
    );
    let star_chat = chat_id.clone();
    let star = el().key("bulk-star").child(
        Button::new(if should_star { "Star" } else { "Unstar" })
            .variant(ButtonVariant::Ghost)
            .disabled(count == 0)
            .on_press(move |s: &mut AppUiState| {
                s.toggle_selected_stars(&star_chat);
            })
            .build(&t.kit),
    );
    let delete_chat = chat_id.clone();
    let delete_mine = el().key("bulk-delete-me").child(
        Button::new("Delete for me")
            .variant(ButtonVariant::Ghost)
            .disabled(count == 0)
            .on_press(move |s: &mut AppUiState| {
                s.delete_selected_for_me(&delete_chat);
            })
            .build(&t.kit),
    );
    let mut bar = row()
        .key("bulk-actions")
        .w_full()
        .min_h(64.0)
        .fill(t.header)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.separator)
        .px(16.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(
            text(format!("{count} selected"))
                .key("bulk-count")
                .font(typo::HEADING)
                .color(t.text),
        )
        .child(el().grow(1.0))
        .child(forward)
        .child(star)
        .child(delete_mine);
    if can_delete_everyone {
        let delete_all_chat = chat_id.clone();
        bar = bar.child(
            el().key("bulk-delete-everyone").child(
                Button::new("Delete for everyone")
                    .variant(ButtonVariant::Danger)
                    .on_press(move |s: &mut AppUiState| {
                        s.request_delete_selected_for_everyone(&delete_all_chat);
                    })
                    .build(&t.kit),
            ),
        );
    }
    bar.child(
        IconButton::new(&glyphs::CLOSE)
            .variant(IconButtonVariant::GhostMuted)
            .label("Cancel selection")
            .help("Cancel")
            .on_press(|s: &mut AppUiState| s.cancel_message_selection())
            .build(&t.kit)
            .key("bulk-cancel"),
    )
}

fn album_row_version(
    s: &AppUiState,
    msgs: &[&MessageItem],
    ctx: &RowContext<'_>,
    new_day: bool,
    continued: bool,
) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    0xA1B0u16.hash(&mut h);
    msgs.len().hash(&mut h);
    new_day.hash(&mut h);
    continued.hash(&mut h);
    if new_day {
        (ctx.now / 3600).hash(&mut h);
    }
    for msg in msgs {
        message_row_version(s, msg, ctx, false, false).hash(&mut h);
    }
    h.finish()
}

fn album_message_row(
    s: &AppUiState,
    first: &MessageItem,
    msgs: &[&MessageItem],
    ctx: &RowContext<'_>,
    new_day: bool,
    continued: bool,
) -> El {
    let t = ctx.theme;
    let key = message_key(&first.id);
    let inner = album_row_content(s, first, msgs, ctx, continued);
    if new_day {
        col()
            .key(key)
            .w_full()
            .child(date_divider(t, first.timestamp, ctx.now))
            .child(inner)
    } else {
        inner.key(key)
    }
}

fn album_row_content(
    s: &AppUiState,
    first: &MessageItem,
    msgs: &[&MessageItem],
    ctx: &RowContext<'_>,
    continued: bool,
) -> El {
    let t = ctx.theme;
    let mut stack = col().max_w(ctx.bubble_max_w).min_w(0.0).shrink();
    stack = if first.outgoing {
        stack.items_end()
    } else {
        stack.self_start()
    };
    let fill = if first.outgoing {
        t.bubble_outgoing
    } else {
        t.bubble_incoming
    };
    let chat_id = first.chat_id.clone();
    let message_id = first.id.clone();
    let mut card = col()
        .key(format!("album/{}", first.id))
        .max_w(ctx.bubble_max_w)
        .min_w(0.0)
        .shrink()
        .corners([9.0; 4])
        .fill(fill)
        .px(4.0)
        .pt(4.0)
        .pb(4.0)
        .gap(3.0)
        .shadow(
            1.0,
            1.5,
            Color::BLACK.alpha(if t.dark { 0.25 } else { 0.10 }),
        )
        .on_secondary_press(move |s: &mut AppUiState, at: PointerPress, _tx| {
            s.context_menu = Some(ContextMenuState {
                target: ContextMenuTarget::Message {
                    chat_id: chat_id.clone(),
                    message_id: message_id.clone(),
                },
                at,
            });
        });
    if ctx.is_group && !first.outgoing && !continued {
        card = card.child(
            text(phone_display(&first.sender_name))
                .key(format!("sender/{}", first.id))
                .font(SENDER)
                .color(identity_color(t, first.sender_id.as_str()))
                .truncate(),
        );
    }
    if first.forwarded {
        card = card.child(
            row()
                .key(format!("forwarded/{}", first.id))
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
    let album_max = (ctx.bubble_max_w - 22.0).clamp(160.0, 340.0);
    let tile = ((album_max - 2.0) / 2.0).clamp(72.0, 150.0);
    let mut grid = col().gap(2.0);
    for chunk in msgs.chunks(2) {
        let mut line = row().gap(2.0);
        for msg in chunk {
            line = line.child(crate::ui::media::album_tile(msg, s, t, ctx.scale, tile));
        }
        grid = grid.child(line);
    }
    let last = msgs.last().copied().unwrap_or(first);
    card = card.child(grid).child(footer(s, t, last).self_end());
    stack = stack.child(card);
    let mut line = row()
        .w_full()
        .px(ctx.pane_px)
        .pt(if continued { 2.0 } else { 8.0 })
        .gap(6.0)
        .center_y()
        .hover_group();
    if first.outgoing {
        line = line.justify_end().child(stack);
    } else {
        line = line.child(stack);
    }
    line
}

fn hover_actions(t: &WhatsAppTheme, msg: &MessageItem) -> El {
    let chat_react = msg.chat_id.clone();
    let id_react = msg.id.clone();
    let quote = QuotedMessage::from_message(
        msg,
        if msg.outgoing {
            "You"
        } else {
            msg.sender_name.as_str()
        },
    );
    let chat_more = msg.chat_id.clone();
    let id_more = msg.id.clone();

    let btn = |key: String, glyph: &'static Icon, label: &'static str| {
        el().key(key)
            .size(24.0, 24.0)
            .radius(12.0)
            .center()
            .role("button")
            .label(label)
            .help(label)
            .cursor(rune::Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .preserve_focus_on_press(true)
            .child(icon(glyph, 15.0).color(t.text_secondary))
    };

    row()
        .key(format!("hover-actions/{}", msg.id))
        .h(28.0)
        .px(2.0)
        .gap(0.0)
        .center_y()
        .radius(14.0)
        .fill(t.bubble_incoming)
        .border(1.0, t.bubble_border)
        .shadow(
            1.0,
            6.0,
            Color::BLACK.alpha(if t.dark { 0.30 } else { 0.08 }),
        )
        .child(
            btn(format!("hover-react/{}", msg.id), &EMOJI_ICON, "React").on_press(
                move |s: &mut AppUiState| {
                    s.open_reaction_picker(chat_react.clone(), id_react.clone());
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
            btn(format!("hover-more/{}", msg.id), &MORE_ICON, "More actions").on_press(
                move |s: &mut AppUiState, tx: &mut Tx| {
                    let at = tx
                        .press_point()
                        .map_or(PointerPress { x: 200.0, y: 200.0 }, |pt| PointerPress {
                            x: pt.window_x,
                            y: pt.window_y,
                        });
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

const TAIL_W: f32 = 8.0;

static TAIL_IN: Icon = Icon {
    name: "wa-tail-in",
    view: 8.0,
    body: r#"<path d="M0 0H8V8Z" fill="currentColor"/>"#,
};

static TAIL_OUT: Icon = Icon {
    name: "wa-tail-out",
    view: 8.0,
    body: r#"<path d="M8 0H0V8Z" fill="currentColor"/>"#,
};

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
    let tailed = !continued && !sticker;
    let corners = match (tailed, msg.outgoing) {
        (true, true) => [9.0, 0.0, 9.0, 9.0],
        (true, false) => [0.0, 9.0, 9.0, 9.0],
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
    if tailed {
        let (glyph, x) = if msg.outgoing {
            (&TAIL_OUT, None)
        } else {
            (&TAIL_IN, Some(-TAIL_W))
        };
        let tail = icon(glyph, TAIL_W).color(fill).a11y_hidden();
        b = b.child(match x {
            Some(x) => tail.absolute(x, 0.0),
            None => tail.pin(None, Some(0.0), Some(-TAIL_W), None),
        });
    }
    if s.highlighted_message.as_ref() == Some(&msg.id) {
        b = b.outline(2.0, 2.0, t.accent);
    } else if s.highlight_fading.as_ref() == Some(&msg.id) {
        b = b.outline(2.0, 2.0, t.accent.alpha(0.0));
    }
    if show_sender {
        b = b.child(
            text(phone_display(&msg.sender_name))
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
        b = b.child(quote_card(s, t, &msg.chat_id, &msg.id, quote, ctx.scale));
    }

    let footer = footer(s, t, msg);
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
    if msg.view_once {
        return b
            .child(crate::ui::media::rich_media_body_scaled(
                msg,
                s,
                t,
                ctx.scale,
                ctx.media_max_w,
            ))
            .child(footer.self_end());
    }
    match &msg.kind {
        MessageKind::Text(body)
            if msg.link_preview.is_none()
                && body.chars().count() <= 40
                && !body.contains('\n') =>
        {
            b.child(
                row()
                    .min_w(0.0)
                    .gap(10.0)
                    .items_end()
                    .child(formatted_body(t, body, &mention_labels(s, msg)).shrink().min_w(0.0))
                    .child(footer.mb(-1.0)),
            )
        }
        MessageKind::Text(body) => {
            let mut content = col()
                .min_w(0.0)
                .gap(4.0)
                .child(formatted_body(t, body, &mention_labels(s, msg)).min_w(0.0));
            if let Some(preview) = msg.link_preview.as_ref() {
                content = content.child(link_preview_card(
                    s,
                    t,
                    msg,
                    preview,
                    ctx.scale,
                    (ctx.bubble_max_w - 18.0).clamp(180.0, 320.0),
                ));
            }
            b.child(content).child(footer.self_end())
        }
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

fn link_domain(url: &str) -> String {
    let without = url
        .split_once("://")
        .map_or(url, |(_, rest)| rest);
    let host = without
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(without);
    let host = host.strip_prefix("www.").unwrap_or(host);
    if host.is_empty() {
        url.to_owned()
    } else {
        host.to_owned()
    }
}

fn link_preview_card(
    s: &AppUiState,
    t: &WhatsAppTheme,
    msg: &MessageItem,
    preview: &LinkPreview,
    scale: f32,
    width: f32,
) -> El {
    let target = preview
        .canonical_url
        .as_deref()
        .filter(|url| !url.is_empty())
        .unwrap_or(preview.url.as_str())
        .to_owned();
    let domain = link_domain(&target);
    let thumbnail = preview
        .thumbnail_path
        .as_ref()
        .filter(|path| path.is_file())
        .and_then(|path| crate::ui::media::load_image_scaled(s, path, 64.0, scale))
        .filter(|image| image.size().is_some());
    let title = preview
        .title
        .clone()
        .filter(|title| !title.trim().is_empty());
    let description = preview
        .description
        .clone()
        .filter(|description| !description.trim().is_empty());
    let mut info = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(domain)
                .font(META)
                .color(t.text_secondary)
                .truncate(),
        );
    if let Some(title) = title {
        info = info.child(
            text(title)
                .font(typo::UI_STRONG)
                .color(t.text)
                .max_lines(2)
                .wrap_anywhere(),
        );
    }
    if let Some(description) = description {
        info = info.child(
            text(description)
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .max_lines(2)
                .wrap_anywhere(),
        );
    }
    let mut card = row()
        .key(format!("link-preview/{}", msg.id))
        .w(width)
        .gap(10.0)
        .center_y()
        .padding(8.0)
        .radius(8.0)
        .fill(t.text.alpha(if t.dark { 0.06 } else { 0.04 }))
        .border(1.0, t.bubble_border)
        .role("link")
        .label(format!("Open link {target}"))
        .cursor(rune::Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(move |_s: &mut AppUiState| open_link(&target));
    if let Some(image) = thumbnail {
        card = card.child(
            el().size(64.0, 64.0)
                .radius(6.0)
                .clip_rounded(6.0)
                .child(
                    el().absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .pixels_fit(image.pixels(), SurfaceFit::Fill),
                ),
        );
    }
    card.child(info)
}

fn quote_card(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    msg_id: &MessageId,
    quote: &QuotedMessage,
    scale: f32,
) -> El {
    let bar_color = identity_color(t, &quote.sender_name);
    let chat = chat_id.clone();
    let target = quote.message_id.clone();
    let thumbnail = quote
        .thumbnail_path
        .as_deref()
        .filter(|path| path.is_file())
        .and_then(|path| crate::ui::media::load_image_scaled(s, path, 36.0, scale))
        .filter(|image| image.size().is_some());
    let mut card = row()
        .key(format!("quote/{msg_id}"))
        .w_full()
        .min_w(0.0)
        .corners([6.0; 4])
        .clip_rounded(6.0)
        .fill(t.text.alpha(0.06))
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut AppUiState, tx: &mut Tx| jump_to_message(s, tx, &chat, &target))
        .child(el().w(4.0).fill(bar_color))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .px(8.0)
                .py(5.0)
                .gap(1.0)
                .child(
                    text(phone_display(&quote.sender_name))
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
        );
    if let Some(image) = thumbnail {
        card = card.child(
            el().key(format!("quote-thumb/{msg_id}"))
                .size(36.0, 36.0)
                .radius(6.0)
                .clip_rounded(6.0)
                .mr(4.0)
                .center()
                .child(
                    el().absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .pixels_fit(image.pixels(), rune::SurfaceFit::Fill),
                ),
        );
    }
    card
}

pub fn jump_to_message(s: &mut AppUiState, tx: &mut Tx, chat: &ChatId, message_id: &MessageId) {
    s.highlighted_message = Some(message_id.clone());
    s.pending_around = None;
    let loaded = s
        .messages
        .get(chat)
        .is_some_and(|list| list.iter().any(|m| &m.id == message_id));
    if loaded {
        let target = s
            .messages
            .get(chat)
            .and_then(|list| {
                let index = list.iter().position(|m| &m.id == message_id)?;
                let row = group_timeline_rows(list).into_iter().find(|row| match row {
                    TimelineRowModel::Single(i) => *i == index,
                    TimelineRowModel::Album(indices) => indices.contains(&index),
                })?;
                let first = match row {
                    TimelineRowModel::Single(i) => i,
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

fn footer(s: &AppUiState, t: &WhatsAppTheme, msg: &MessageItem) -> El {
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
    if msg.kept {
        f = f.child(
            text("kept")
                .font(META.italic())
                .color(t.bubble_meta),
        );
    }
    let count = s.comment_count(&msg.chat_id, &msg.id);
    let announcement = s.is_announcement_chat(&msg.chat_id);
    if !msg.deleted
        && !matches!(msg.kind, MessageKind::System(_))
        && (announcement || count > 0)
    {
        let label = match count {
            0 => "Comment".to_owned(),
            1 => "1 comment".to_owned(),
            count => format!("{count} comments"),
        };
        let chat = msg.chat_id.clone();
        let id = msg.id.clone();
        f = f.child(
            row()
                .key(format!("comments-open/{}", msg.id))
                .h(15.0)
                .px(5.0)
                .gap(3.0)
                .center_y()
                .radius(7.5)
                .fill(t.bubble_meta.alpha(0.12))
                .hover(t.row_selected)
                .press(t.tok.press)
                .role("button")
                .label(format!("{label} on this post"))
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut AppUiState| {
                    s.open_comments(chat.clone(), id.clone());
                })
                .child(icon(&REPLY_ICON, 10.0).color(t.link))
                .child(
                    text(label)
                        .font(typo::META_STRONG)
                        .color(t.link),
                ),
        );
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
                .child(text("Retry").font(typo::META_STRONG).color(t.danger))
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
        .key(format!("reactions/{}", msg.id))
        .gap(4.0)
        .mt(-4.0)
        .px(8.0)
        .flex_wrap()
        .max_w(bubble_max_w);
    for (emoji, count, mine) in agg {
        let chat = msg.chat_id.clone();
        let message_id = msg.id.clone();
        let filter = emoji.clone();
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
            .label(format!("{emoji} reactions, {count}"))
            .help("See who reacted")
            .cursor(rune::Cursor::Pointer)
            .child(text(emoji.clone()).font(TextStyle::new(13.0, 400.0)))
            .on_press(move |s: &mut AppUiState| {
                s.open_reaction_details(
                    chat.clone(),
                    message_id.clone(),
                    Some(filter.clone()),
                );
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
    use super::*;
    use crate::domain::{Reaction, UserId};

    fn photo(id: &str, sender: &str, timestamp: i64) -> MessageItem {
        MessageItem {
            id: MessageId::new(id),
            chat_id: ChatId::new("chat@s.whatsapp.net"),
            sender_id: UserId::new(sender),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp,
            kind: MessageKind::Image {
                media: MediaMeta::default(),
                caption: None,
            },
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Read,
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
            mentions: Vec::new(),
            view_once: false,
            view_once_opened: false,
            kept: false,
            ephemeral_expiration: 0,
            link_preview: None,
        }
    }

    #[test]
    fn groups_consecutive_plain_photos_into_albums() {
        let messages = vec![
            photo("a", "ana", 100),
            photo("b", "ana", 110),
            photo("c", "ana", 170),
            photo("d", "ana", 230),
            photo("e", "bob", 240),
        ];
        let rows = group_timeline_rows(&messages);
        assert_eq!(
            rows,
            vec![
                TimelineRowModel::Album(vec![0, 1, 2, 3]),
                TimelineRowModel::Single(4),
            ]
        );
        assert_eq!(rows, group_timeline_rows(&messages));
        let pair = vec![photo("x", "ana", 100), photo("y", "ana", 160)];
        assert_eq!(
            group_timeline_rows(&pair),
            vec![TimelineRowModel::Album(vec![0, 1])]
        );
    }

    #[test]
    fn album_grouping_requires_plain_images_from_same_sender_within_a_minute() {
        let mut messages = vec![photo("a", "ana", 100), photo("b", "ana", 160)];
        assert_eq!(
            group_timeline_rows(&messages),
            vec![TimelineRowModel::Album(vec![0, 1])]
        );
        messages[1].timestamp = 161;
        assert_eq!(
            group_timeline_rows(&messages),
            vec![TimelineRowModel::Single(0), TimelineRowModel::Single(1)]
        );

        let mut messages = vec![photo("a", "ana", 100), photo("b", "ana", 110)];
        messages[1].sender_id = UserId::new("bob");
        assert_eq!(
            group_timeline_rows(&messages),
            vec![TimelineRowModel::Single(0), TimelineRowModel::Single(1)]
        );

        let mut messages = vec![photo("a", "ana", 100), photo("b", "ana", 110)];
        messages[1].outgoing = true;
        assert_eq!(
            group_timeline_rows(&messages),
            vec![TimelineRowModel::Single(0), TimelineRowModel::Single(1)]
        );

        let mut messages = vec![photo("a", "ana", 100), photo("b", "ana", 110)];
        messages[1].kind = MessageKind::Image {
            media: MediaMeta::default(),
            caption: Some("look".into()),
        };
        assert_eq!(
            group_timeline_rows(&messages),
            vec![TimelineRowModel::Single(0), TimelineRowModel::Single(1)]
        );

        let mut messages = vec![photo("a", "ana", 100), photo("b", "ana", 110)];
        let mut reply = photo("origin", "ana", 90);
        reply.kind = MessageKind::Text("hi".into());
        messages[1].reply_to = Some(QuotedMessage::from_message(&reply, "Ana"));
        assert_eq!(
            group_timeline_rows(&messages),
            vec![TimelineRowModel::Single(0), TimelineRowModel::Single(1)]
        );

        let mut messages = vec![photo("a", "ana", 100), photo("b", "ana", 110)];
        messages[1].reactions.push(Reaction {
            emoji: "👍".into(),
            sender_id: UserId::new("bob"),
            sender_name: Some("Bob".into()),
        });
        assert_eq!(
            group_timeline_rows(&messages),
            vec![TimelineRowModel::Single(0), TimelineRowModel::Single(1)]
        );

        let mut messages = vec![photo("a", "ana", 100), photo("b", "ana", 110)];
        messages[1].edited = true;
        assert_eq!(
            group_timeline_rows(&messages),
            vec![TimelineRowModel::Single(0), TimelineRowModel::Single(1)]
        );

        let mut messages = vec![photo("a", "ana", 100), photo("b", "ana", 110)];
        messages[0].deleted = true;
        assert_eq!(
            group_timeline_rows(&messages),
            vec![TimelineRowModel::Single(0), TimelineRowModel::Single(1)]
        );
    }

    #[test]
    fn album_grouping_splits_around_non_album_messages() {
        let mut middle = photo("c", "ana", 120);
        middle.kind = MessageKind::Image {
            media: MediaMeta::default(),
            caption: Some("caption".into()),
        };
        let mut text = photo("t", "ana", 140);
        text.kind = MessageKind::Text("hello".into());
        let messages = vec![
            photo("a", "ana", 100),
            photo("b", "ana", 110),
            middle,
            photo("d", "ana", 150),
            photo("e", "ana", 160),
            text,
            photo("f", "ana", 170),
        ];
        assert_eq!(
            group_timeline_rows(&messages),
            vec![
                TimelineRowModel::Album(vec![0, 1]),
                TimelineRowModel::Single(2),
                TimelineRowModel::Album(vec![3, 4]),
                TimelineRowModel::Single(5),
                TimelineRowModel::Single(6),
            ]
        );
    }

    #[test]
    fn waveform_resamples() {
        assert_eq!(waveform_bars(&[0, 100, 50, 50], 2, "x"), vec![1.0, 0.5]);
        assert_eq!(waveform_bars(&[], 5, "x").len(), 5);
        assert_eq!(waveform_bars(&[100], 3, "x").len(), 3);
    }
}
