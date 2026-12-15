use std::borrow::Cow;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use rune::{
    Color, Cx, El, GrowthSpec, Icon, PointerPress, ScrollSpec, TextEdit, col, el, icon,
    memo, oklch, row, text,
};
use rune_kit::{IconButton, IconButtonVariant, Progress, ScrollBar, TextInput, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{ChatFilter, ChatKind, ChatSummary, ConnectionState, ReceiptState};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{TICK_DOUBLE, TICK_SINGLE, format_chat_timestamp, now_ts};
use crate::ui::state::{AppUiState, ContextMenuState, ContextMenuTarget};
use crate::ui::typo;
use crate::ui::widgets::{chat_avatar, row_surface};

pub const ROW_HEIGHT: f32 = 72.0;
const AVATAR: f32 = 46.0;

pub(crate) static PIN: Icon = Icon {
    name: "wa-pin",
    view: 16.0,
    body: r#"<path d="M9.5 2.5L13.5 6.5M10.5 3.5L6.5 7L4 7.5L8.5 12L9 9.5L12.5 5.5M6.25 9.75L2.5 13.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub(crate) static MUTED: Icon = Icon {
    name: "wa-muted",
    view: 16.0,
    body: r#"<path d="M2 2L14 14M6.5 3.2C7 3.07 7.5 3 8 3C10.2 3 12 4.8 12 7V9.5M4.3 4.9C4.1 5.55 4 6.25 4 7V10L2.5 11.5H11.5M6.5 13.5H9.5" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub(crate) static GEAR: Icon = Icon {
    name: "wa-gear",
    view: 16.0,
    body: r#"<path d="M8 10.25C9.24 10.25 10.25 9.24 10.25 8C10.25 6.76 9.24 5.75 8 5.75C6.76 5.75 5.75 6.76 5.75 8C5.75 9.24 6.76 10.25 8 10.25Z" stroke="currentColor"/><path d="M6.9 1.75H9.1L9.45 3.55L10.9 4.4L12.65 3.8L13.75 5.7L12.35 6.9V9.1L13.75 10.3L12.65 12.2L10.9 11.6L9.45 12.45L9.1 14.25H6.9L6.55 12.45L5.1 11.6L3.35 12.2L2.25 10.3L3.65 9.1V6.9L2.25 5.7L3.35 3.8L5.1 4.4L6.55 3.55L6.9 1.75Z" stroke="currentColor" stroke-linejoin="round"/>"#,
};
pub(crate) static JUMP: Icon = Icon {
    name: "wa-jump",
    view: 16.0,
    body: r#"<path d="M8 2.5C11.04 2.5 13.5 4.69 13.5 7.4C13.5 10.1 11.04 12.3 8 12.3C7.3 12.3 6.64 12.19 6.03 11.98L3 13.5L3.6 10.83C2.92 9.85 2.5 8.67 2.5 7.4C2.5 4.69 4.96 2.5 8 2.5Z" stroke="currentColor" stroke-linejoin="round"/><path d="M5.5 7.4H10.25M8.5 5.65L10.25 7.4L8.5 9.15" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

const FILTERS: [(ChatFilter, &str, &str); 4] = [
    (ChatFilter::All, "All", "filter-all"),
    (ChatFilter::Unread, "Unread", "filter-unread"),
    (ChatFilter::Groups, "Groups", "filter-groups"),
    (ChatFilter::Archived, "Archived", "filter-archived"),
];

pub fn sidebar_view(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
    let scale = cx.env().scale;
    let body = if s.search_active {
        crate::ui::search::search_results_list(s, t)
    } else {
        chat_list(s, t, scale)
    };

    let mut sidebar = col()
        .key("sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.sidebar)
        .child(header(s, t));
    if let ConnectionState::Syncing { progress } = &s.connection {
        sidebar = sidebar.child(
            el().key("sync-progress")
                .w_full()
                .px(16.0)
                .pb(6.0)
                .child(Progress::new(*progress).label("Syncing chats").build(&t.kit)),
        );
    }
    sidebar
        .child(search_bar(s, t))
        .child(filter_pills(s, t))
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(body)
}

fn header(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    let switcher = IconButton::new(&JUMP)
        .variant(IconButtonVariant::GhostMuted)
        .label("Jump to chat")
        .help("Jump to chat")
        .shortcut("mod+k")
        .on_press_tx(|s: &mut AppUiState, tx| {
            tx.instant();
            open_quick_switcher(s);
        })
        .build(k);
    let settings = IconButton::new(&GEAR)
        .variant(IconButtonVariant::GhostMuted)
        .label("Settings")
        .help("Settings")
        .pressed(s.settings_open)
        .on_press_tx(|s: &mut AppUiState, tx| {
            tx.instant();
            s.settings_open = !s.settings_open;
        })
        .build(k);

    row()
        .key("sidebar-header")
        .w_full()
        .h(60.0)
        .pl(18.0)
        .pr(10.0)
        .gap(10.0)
        .center_y()
        .child(
            text("WhatsApp")
                .font(typo::TITLE)
                .color(t.text),
        )
        .child(connection_pill(&s.connection, t))
        .child(el().grow(1.0))
        .child(el().key("open-switcher").child(switcher))
        .child(el().key("open-settings").child(settings))
}

pub(crate) fn open_quick_switcher(s: &mut AppUiState) {
    s.quick_switcher_open = true;
    s.quick_switcher_index = 0;
    s.quick_switcher_input = TextEdit::default();
    s.quick_switcher_input.focused = true;
}

pub(crate) fn connection_label(state: &ConnectionState, t: &WhatsAppTheme) -> (String, Color) {
    match state {
        ConnectionState::Unlinked => ("Not linked".into(), t.text_secondary),
        ConnectionState::Linking => ("Linking".into(), t.warning),
        ConnectionState::Connecting => ("Connecting".into(), t.warning),
        ConnectionState::Syncing { progress: Some(p) } => {
            (format!("Syncing {:.0}%", p.clamp(0.0, 1.0) * 100.0), t.accent)
        }
        ConnectionState::Syncing { progress: None } => ("Syncing".into(), t.accent),
        ConnectionState::Connected => ("Online".into(), t.accent),
        ConnectionState::Disconnected { .. } => ("Offline".into(), t.danger),
    }
}

fn connection_pill(state: &ConnectionState, t: &WhatsAppTheme) -> El {
    let (label, dot) = connection_label(state, t);
    let disconnected = matches!(state, ConnectionState::Disconnected { .. });
    let shown = if disconnected {
        "Offline · Retry".to_owned()
    } else {
        label.clone()
    };
    let mut pill = row()
        .key("connection-pill")
        .role(if disconnected { "button" } else { "status" })
        .label(format!("Connection: {label}"))
        .h(22.0)
        .px(9.0)
        .gap(6.0)
        .center_y()
        .radius(11.0)
        .fill(t.row_selected)
        .child(el().size(7.0, 7.0).radius(3.5).fill(dot))
        .child(text(shown).font(typo::META_STRONG).color(t.text_secondary));
    if let ConnectionState::Disconnected { reason } = state {
        pill = pill
            .focusable(true)
            .press_on_return()
            .cursor(rune::Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(|s: &mut AppUiState| s.dispatch(UiCommand::Connect));
        if !reason.is_empty() {
            pill = pill.help(format!("{reason} (Click to reconnect)"));
        } else {
            pill = pill.help("Click to reconnect");
        }
    }
    pill
}

fn search_bar(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let input = TextInput::new(&s.search_input)
        .placeholder("Search or start a new chat")
        .label("Search chats and messages")
        .leading_icon(&glyphs::SEARCH)
        .clear_button()
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.search_input)
        .on_change(|s: &mut AppUiState, _tx| run_search(s))
        .on_submit(|s: &mut AppUiState, tx| {
            tx.instant();
            submit_search(s);
        })
        .on_action(|s: &mut AppUiState, _tx| clear_search(s))
        .on_key(|s: &mut AppUiState, key, tx| match key.key {
            rune::Key::Escape if !s.search_input.text.is_empty() => {
                clear_search(s);
                true
            }
            rune::Key::Escape => {
                s.search_input.focused = false;
                s.pending_focus_composer = s.active_chat.is_some();
                true
            }
            rune::Key::Down if s.search_active => {
                tx.instant();
                crate::ui::search::search_cursor_move(s, 1, tx);
                true
            }
            rune::Key::Up if s.search_active => {
                tx.instant();
                crate::ui::search::search_cursor_move(s, -1, tx);
                true
            }
            _ => false,
        })
        .build(&t.kit);
    el().key("sidebar-search").w_full().px(12.0).pb(8.0).child(input)
}

fn run_search(s: &mut AppUiState) {
    s.search_cursor = 0;
    let query = s.search_input.text.clone();
    s.trigger_search(query, None);
}

fn submit_search(s: &mut AppUiState) {
    let query = s.search_input.text.trim().to_owned();
    if query.is_empty() {
        return;
    }
    if !crate::ui::search::search_open_cursor(s) {
        run_search(s);
    }
}

pub(crate) fn clear_search(s: &mut AppUiState) {
    s.search_cursor = 0;
    let focused = s.search_input.focused;
    s.search_input = TextEdit::default();
    s.search_input.focused = focused;
    s.trigger_search(String::new(), None);
}

pub fn set_filter(s: &mut AppUiState, filter: ChatFilter) {
    if s.filter == filter {
        return;
    }
    s.filter = filter;
    s.dispatch(UiCommand::LoadChats { filter });
}

fn filter_pills(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let unread_chats = s
        .chats
        .iter()
        .filter(|c| ChatFilter::Unread.matches(c))
        .count();
    let mut strip = row()
        .key("filter-pills")
        .role("tablist")
        .label("Chat filters")
        .w_full()
        .px(12.0)
        .pb(10.0)
        .gap(6.0);
    for (filter, label, key) in FILTERS {
        let selected = s.filter == filter;
        let label = match filter {
            ChatFilter::Unread if unread_chats > 0 => format!("{label} {unread_chats}"),
            _ => label.to_owned(),
        };
        let (fill, ink) = if selected {
            (pill_selected_fill(t), pill_selected_ink(t))
        } else {
            (t.row_selected, t.text_secondary)
        };
        strip = strip.child(
            row()
                .key(key)
                .role("tab")
                .label(label.clone())
                .focusable(true)
                .h(28.0)
                .px(12.0)
                .center_y()
                .radius(14.0)
                .fill(fill)
                .hover(if selected { fill } else { t.tok.hover })
                .press(t.tok.press)
                .press_on_down()
                .on_press(move |s: &mut AppUiState| set_filter(s, filter))
                .child(text(label).font(typo::LABEL).color(ink)),
        );
    }
    strip
}

fn pill_selected_fill(t: &WhatsAppTheme) -> Color {
    if t.dark {
        oklch(0.33, 0.07, 160.0)
    } else {
        oklch(0.91, 0.06, 152.0)
    }
}

fn pill_selected_ink(t: &WhatsAppTheme) -> Color {
    if t.dark {
        oklch(0.86, 0.12, 156.0)
    } else {
        oklch(0.38, 0.10, 158.0)
    }
}

pub fn visible_chat_indices(s: &AppUiState) -> Vec<usize> {
    let mut order: Vec<usize> = (0..s.chats.len())
        .filter(|&i| {
            let chat = &s.chats[i];
            s.filter.matches(chat)
                || (s.filter == ChatFilter::Unread
                    && !chat.archived
                    && s.active_chat.as_ref() == Some(&chat.id))
        })
        .collect();
    if !order.is_sorted_by(|&a, &b| s.chats[a].sort_key() <= s.chats[b].sort_key()) {
        order.sort_by(|&a, &b| s.chats[a].sort_key().cmp(&s.chats[b].sort_key()));
    }
    order
}

fn chat_list(s: &AppUiState, t: &WhatsAppTheme, scale: f32) -> El {
    let order = visible_chat_indices(s);
    if order.is_empty() {
        return empty_state(s, t);
    }

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    s.chats_version.hash(&mut hasher);
    (s.filter as u8).hash(&mut hasher);
    if s.filter == ChatFilter::Unread {
        s.active_chat.hash(&mut hasher);
    }
    let version = hasher.finish();

    let count = order.len();
    let order = Rc::new(order);
    let theme: &'static WhatsAppTheme = WhatsAppTheme::cached(t.dark);
    let key_order = Rc::clone(&order);
    let now = now_ts();

    col()
        .key("chat-scroll")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(
            col()
                .key("chat-rows")
                .w_full()
                .py(4.0)
                .growth(GrowthSpec::default())
                .virtual_rows_version(version)
                .virtual_rows(
                    count,
                    ROW_HEIGHT,
                    move |s: &AppUiState, i| -> Cow<'_, str> {
                        match key_order.get(i).and_then(|&idx| s.chats.get(idx)) {
                            Some(chat) => Cow::Owned(chat_row_key(chat)),
                            None => Cow::Owned(format!("chat-missing-{i}")),
                        }
                    },
                    move |s: &AppUiState, i| match order.get(i).and_then(|&idx| s.chats.get(idx)) {
                        Some(chat) => {
                            let row_key = chat_row_key(chat);
                            let row_version = chat_row_version(s, chat, theme, scale, now);
                            memo(row_key, row_version, || chat_row(s, chat, theme, scale, now))
                        }
                        None => el().h(ROW_HEIGHT),
                    },
                ),
        )
        .scroll_bar(&t.kit)
}

fn chat_row_version(
    s: &AppUiState,
    chat: &ChatSummary,
    t: &WhatsAppTheme,
    scale: f32,
    now: i64,
) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    chat.id.hash(&mut h);
    chat.title.hash(&mut h);
    chat.initials.hash(&mut h);
    chat.avatar_path.hash(&mut h);
    chat.last_message_preview.hash(&mut h);
    chat.last_message_ts.hash(&mut h);
    chat.last_message_outgoing.hash(&mut h);
    chat.last_receipt.hash(&mut h);
    chat.unread_count.hash(&mut h);
    chat.pinned.hash(&mut h);
    chat.is_muted(now).hash(&mut h);
    chat.typing_users.hash(&mut h);
    let is_active = s.active_chat.as_ref() == Some(&chat.id);
    is_active.hash(&mut h);
    if is_active && s.editing_message.is_none() {
        s.composer_draft.text.hash(&mut h);
    } else {
        s.drafts.get(&chat.id).hash(&mut h);
    }
    t.dark.hash(&mut h);
    scale.to_bits().hash(&mut h);
    s.image_cache.is_some().hash(&mut h);
    (now / 60).hash(&mut h);
    h.finish()
}

pub(crate) fn chat_row_key(chat: &ChatSummary) -> String {
    format!("chat-{}", chat.id)
}

fn empty_state(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let (title, detail) = match (&s.connection, s.filter) {
        (ConnectionState::Syncing { .. } | ConnectionState::Connecting, ChatFilter::All) => (
            "Loading your chats",
            "Messages appear here as your phone syncs.",
        ),
        (_, ChatFilter::All) => ("No chats yet", "Start a conversation from your phone."),
        (_, ChatFilter::Unread) => ("You're all caught up", "No unread chats."),
        (_, ChatFilter::Groups) => ("No groups", "Groups you join will show up here."),
        (_, ChatFilter::Archived) => ("No archived chats", "Archive a chat to keep it out of the way."),
    };
    col()
        .key("chat-list-empty")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(32.0)
        .gap(6.0)
        .center()
        .child(text(title).font(typo::HEADING).color(t.text))
        .child(
            text(detail)
                .font(typo::UI)
                .color(t.text_secondary)
                .wrap()
                .align(rune::Align::Center),
        )
}

fn chat_row(s: &AppUiState, chat: &ChatSummary, t: &WhatsAppTheme, scale: f32, now: i64) -> El {
    let selected = s.active_chat.as_ref() == Some(&chat.id);
    let unread = chat.unread_count > 0;
    let muted = chat.is_muted(now);

    let time_color = if unread && !muted { t.accent } else { t.text_secondary };
    let top = row()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .child(
            text(chat.title.clone())
                .font(if unread { typo::ROW_TITLE_UNREAD } else { typo::ROW_TITLE })
                .color(t.text)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate(),
        )
        .child(
            text(short_timestamp(chat.last_message_ts, now))
                .font(if unread { typo::META_STRONG } else { typo::META })
                .color(time_color),
        );

    let draft = if selected {
        (s.editing_message.is_none() && !s.composer_draft.text.trim().is_empty())
            .then_some(s.composer_draft.text.as_str())
    } else {
        s.drafts
            .get(&chat.id)
            .map(String::as_str)
            .filter(|d| !d.trim().is_empty())
    };

    let mut bottom = row().w_full().min_w(0.0).gap(4.0).center_y();
    if let Some(typing) = typing_label(chat) {
        bottom = bottom.child(
            text(typing)
                .font(typo::UI_STRONG)
                .color(t.accent)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate(),
        );
    } else if let Some(draft_text) = draft {
        bottom = bottom
            .child(text("Draft:").font(typo::UI_STRONG).color(t.accent))
            .child(
                text(draft_text.trim().replace('\n', " "))
                    .font(typo::UI)
                    .color(t.text_secondary)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            );
    } else {
        if chat.last_message_outgoing
            && let Some(receipt) = chat.last_receipt
        {
            bottom = bottom.child(receipt_mark(receipt, t, 15.0));
        }
        bottom = bottom.child(
            text(chat.last_message_preview.clone())
                .font(typo::UI)
                .color(t.text_secondary)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate(),
        );
    }
    if muted {
        bottom = bottom.child(
            icon(&MUTED, 15.0)
                .color(t.text_secondary)
                .help("Muted"),
        );
    }
    if chat.pinned {
        bottom = bottom.child(icon(&PIN, 15.0).color(t.text_secondary).help("Pinned"));
    }
    if unread {
        bottom = bottom.child(unread_badge(chat.unread_count, muted, t));
    }

    let (fill, hover) = row_surface(t, selected);
    let id = chat.id.clone();
    let menu_id = chat.id.clone();
    row()
        .key(chat_row_key(chat))
        .role("button")
        .label(chat.title.clone())
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .preserve_focus_on_press(true)
        .w_full()
        .h(ROW_HEIGHT)
        .px(10.0)
        .center_y()
        .child(
            row()
                .w_full()
                .h(ROW_HEIGHT - 6.0)
                .px(8.0)
                .gap(12.0)
                .center_y()
                .radius(10.0)
                .fill(fill)
                .hover(hover)
                .press(t.tok.press)
                .child(chat_avatar(s, chat, t, AVATAR, scale))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(3.0)
                        .child(top)
                        .child(bottom),
                ),
        )
        .on_press_tx(move |s: &mut AppUiState, tx| {
            tx.instant();
            s.select_chat(id.clone());
        })
        .on_secondary_press(move |s: &mut AppUiState, at: PointerPress, _tx| {
            s.context_menu = Some(ContextMenuState {
                target: ContextMenuTarget::Chat(menu_id.clone()),
                at,
            });
        })
}

pub fn typing_label(chat: &ChatSummary) -> Option<String> {
    match chat.typing_users.as_slice() {
        [] => None,
        [_] if chat.kind == ChatKind::Direct => Some("typing…".into()),
        [one] => Some(format!("{one} is typing…")),
        [a, b] => Some(format!("{a} and {b} are typing…")),
        many => Some(format!("{} people are typing…", many.len())),
    }
}

pub(crate) fn receipt_mark(receipt: ReceiptState, t: &WhatsAppTheme, size: f32) -> El {
    match receipt {
        ReceiptState::Pending => icon(&glyphs::CLOCK, size - 2.0)
            .color(t.text_secondary)
            .help("Sending"),
        ReceiptState::Sent => icon(&TICK_SINGLE, size).color(t.text_secondary).help("Sent"),
        ReceiptState::Delivered => icon(&TICK_DOUBLE, size)
            .color(t.text_secondary)
            .help("Delivered"),
        ReceiptState::Read => icon(&TICK_DOUBLE, size).color(t.read_tick).help("Read"),
        ReceiptState::Failed => icon(&glyphs::WARNING, size - 2.0)
            .color(t.danger)
            .help("Not sent"),
    }
}

pub(crate) fn unread_badge(count: u32, muted: bool, t: &WhatsAppTheme) -> El {
    let label = if count > 999 { "999+".to_owned() } else { count.to_string() };
    let (fill, ink) = if muted {
        (t.text_secondary, t.sidebar)
    } else {
        (t.accent, t.on_accent)
    };
    row()
        .key("unread")
        .role("status")
        .label(format!("{count} unread"))
        .h(20.0)
        .min_w(20.0)
        .px(6.0)
        .radius(10.0)
        .center()
        .fill(fill)
        .child(text(label).font(typo::BADGE).color(ink))
}

pub fn short_timestamp(ts: i64, now: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    format_chat_timestamp(ts, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::ChatId;
    use rune::{Env, Runtime};

    pub(crate) fn chat(id: &str, title: &str, ts: i64) -> ChatSummary {
        ChatSummary {
            id: ChatId::new(id),
            kind: ChatKind::Direct,
            title: title.into(),
            avatar_path: None,
            initials: title.chars().take(1).collect(),
            last_message_preview: format!("Last message from {title}"),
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

    fn view(s: &AppUiState, cx: &mut Cx<AppUiState>) -> El {
        let t = WhatsAppTheme::new(cx.system_dark());
        sidebar_view(s, &t, cx)
    }

    fn runtime(s: AppUiState) -> Runtime<AppUiState> {
        let mut rt = Runtime::new(s, view, (360.0, 720.0), Env::new(true, 2.0));
        rt.frame(0.0);
        rt
    }

    fn state_with_chats() -> AppUiState {
        let mut s = AppUiState {
            connection: ConnectionState::Connected,
            ..AppUiState::default()
        };
        let mut alice = chat("alice@s.whatsapp.net", "Alice", 1_700_000_300);
        alice.unread_count = 3;
        let mut team = chat("team@g.us", "Team", 1_700_000_200);
        team.kind = ChatKind::Group;
        team.typing_users = vec!["Bob".into()];
        let mut old = chat("old@s.whatsapp.net", "Old friend", 1_700_000_100);
        old.archived = true;
        s.chats = vec![alice, team, old];
        s
    }

    #[test]
    fn clearing_search_keeps_the_field_focused() {
        let mut s = AppUiState {
            search_input: TextEdit::new("ada"),
            search_active: true,
            ..AppUiState::default()
        };
        s.search_input.focused = true;
        clear_search(&mut s);
        assert!(s.search_input.text.is_empty());
        assert!(s.search_input.focused);
        assert!(!s.search_active);
    }

    #[test]
    fn filter_pill_dispatches_load_chats() {
        let mut rt = runtime(state_with_chats());
        rt.click("filter-unread");
        assert_eq!(rt.state.filter, ChatFilter::Unread);
        assert_eq!(
            rt.state.dispatched_commands,
            vec![UiCommand::LoadChats {
                filter: ChatFilter::Unread
            }]
        );
        assert!(rt.find("chat-alice@s.whatsapp.net").is_some());
        assert!(rt.find("chat-team@g.us").is_none());

        rt.click("filter-archived");
        assert_eq!(rt.state.filter, ChatFilter::Archived);
        assert!(rt.find("chat-old@s.whatsapp.net").is_some());
        assert!(rt.find("chat-alice@s.whatsapp.net").is_none());
    }

    #[test]
    fn clicking_a_row_selects_the_chat_and_loads_history() {
        let mut rt = runtime(state_with_chats());
        rt.click("chat-alice@s.whatsapp.net");
        let alice = ChatId::new("alice@s.whatsapp.net");
        assert_eq!(rt.state.active_chat, Some(alice.clone()));
        assert_eq!(rt.state.chats[0].unread_count, 0);
        let cmds = &rt.state.dispatched_commands;
        assert!(cmds.contains(&UiCommand::MarkRead { chat: alice.clone() }));
        assert!(cmds.contains(&UiCommand::OpenChat { chat: alice.clone() }));
        assert!(cmds.contains(&UiCommand::LoadMessages {
            chat: alice,
            before: None,
            limit: crate::ui::state::DEFAULT_MESSAGE_PAGE_SIZE,
        }));
    }

    #[test]
    fn right_click_opens_the_chat_context_menu() {
        let mut rt = runtime(state_with_chats());
        let (x, y) = rt.find("chat-team@g.us").expect("team row");
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(1.0 / 60.0);
        let menu = rt.state.context_menu.as_ref().expect("context menu open");
        assert_eq!(menu.target, ContextMenuTarget::Chat(ChatId::new("team@g.us")));
    }

    #[test]
    fn virtualizes_a_thousand_chats() {
        let mut s = state_with_chats();
        s.chats = (0..1_000)
            .map(|i| chat(&format!("c{i}@s.whatsapp.net"), &format!("Chat {i}"), 1_700_000_000 - i))
            .collect();
        let rt = runtime(s);
        assert!(rt.find("chat-c0@s.whatsapp.net").is_some());
        assert!(rt.find("chat-c999@s.whatsapp.net").is_none(), "far rows stay unbuilt");
    }

    #[test]
    fn settings_and_switcher_buttons_toggle_state() {
        let mut rt = runtime(state_with_chats());
        rt.click("open-settings");
        assert!(rt.state.settings_open);
        rt.click("open-switcher");
        assert!(rt.state.quick_switcher_open);
    }

    #[test]
    fn empty_filter_shows_empty_state() {
        let mut s = state_with_chats();
        s.chats.retain(|c| !c.archived);
        s.filter = ChatFilter::Archived;
        let rt = runtime(s);
        assert!(rt.find("chat-list-empty").is_some());
    }

    #[test]
    fn typing_labels_read_naturally() {
        let mut c = chat("a@s.whatsapp.net", "A", 1);
        assert_eq!(typing_label(&c), None);
        c.typing_users = vec!["A".into()];
        assert_eq!(typing_label(&c).as_deref(), Some("typing…"));
        c.kind = ChatKind::Group;
        assert_eq!(typing_label(&c).as_deref(), Some("A is typing…"));
        c.typing_users.push("B".into());
        assert_eq!(typing_label(&c).as_deref(), Some("A and B are typing…"));
        c.typing_users.push("C".into());
        assert_eq!(typing_label(&c).as_deref(), Some("3 people are typing…"));
    }

    #[test]
    fn timestamps_shorten_by_age() {
        let now = 1_700_000_000;
        assert_eq!(short_timestamp(0, now), "");
        assert_eq!(short_timestamp(now, now).len(), 5);
        assert!(!short_timestamp(now - 400 * 86_400, now).is_empty());
    }
}
