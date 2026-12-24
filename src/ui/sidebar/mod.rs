use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use rune::{
    Color, Cx, El, GrowthSpec, Icon, PointerPress, ScrollSpec, Tx, col, el, icon, memo, oklch, row,
    text,
};
use rune_kit::{
    Button, ButtonVariant, IconButton, IconButtonVariant, Loader, Progress, ScrollBar, Skeleton,
    TextInput, glyphs,
};

use crate::bridge::UiCommand;
use crate::domain::{
    ChatFilter, ChatKind, ChatSummary, ConnectionState, MediaPreview, ReceiptState,
};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{
    ARCHIVE_ICON, BACK_ICON, DOCUMENT_ICON, IMAGE_ICON, MUSIC_ICON, STICKER_ICON, VIDEO_ICON,
};
use crate::ui::format::{TICK_DOUBLE, TICK_SINGLE, format_chat_timestamp, now_ts, phone_display};
use crate::ui::labels::{
    label_color, open_manage_labels, open_passcode_dialog, unlock_locked_chats,
};
use crate::ui::state::{
    AppUiState, ContextMenuState, ContextMenuTarget, DialogEvent, SearchEvent, SettingsEvent,
};
use crate::ui::typo;
use crate::ui::widgets::{chat_avatar, format_chat_preview, row_surface};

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
pub(crate) static NEW_CHAT: Icon = Icon {
    name: "wa-new-chat",
    view: 16.0,
    body: r#"<path d="M8.5 2.5H4.5C3.4 2.5 2.5 3.4 2.5 4.5V11.5C2.5 12.6 3.4 13.5 4.5 13.5H11.5C12.6 13.5 13.5 12.6 13.5 11.5V7.5M12.2 2.8C12.7 2.3 13.5 2.3 14 2.8C14.5 3.3 14.5 4.1 14 4.6L8.2 10.4L6 11L6.6 8.8L12.2 2.8Z" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub(crate) static LABELS: Icon = Icon {
    name: "wa-labels",
    view: 16.0,
    body: r#"<path d="M2.5 4.5H13.5M2.5 8H13.5M2.5 11.5H9.5" stroke="currentColor" stroke-linecap="round"/>"#,
};
pub(crate) static LOCK: Icon = Icon {
    name: "wa-lock",
    view: 16.0,
    body: r#"<rect x="3.5" y="7" width="9" height="6.5" rx="1.5" stroke="currentColor"/><path d="M5.5 7V5.5C5.5 4.12 6.62 3 8 3C9.38 3 10.5 4.12 10.5 5.5V7" stroke="currentColor" stroke-linecap="round"/>"#,
};

const FILTERS: [(ChatFilter, &str, &str); 4] = [
    (ChatFilter::All, "All", "filter-all"),
    (ChatFilter::Unread, "Unread", "filter-unread"),
    (ChatFilter::Favorites, "Favorites", "filter-favorites"),
    (ChatFilter::Groups, "Groups", "filter-groups"),
];

pub fn sidebar_view(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
    let scale = cx.env().scale;
    let (win_w, _) = cx.window_size();
    let compact_pill = crate::ui::root::sidebar_width(s.settings.sidebar_width, win_w) < 330.0;
    let body = if s.search.is_active() {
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
        .child(header(s, t, compact_pill));
    if let Some(notice) = update_notice(s, t) {
        sidebar = sidebar.child(notice);
    }
    if let ConnectionState::Syncing { progress } = &s.session.connection
        && !s.chat_list.chats.is_empty()
    {
        sidebar = sidebar.child(
            el().key("sync-progress")
                .w_full()
                .px(16.0)
                .pt(2.0)
                .pb(8.0)
                .child(
                    Progress::new(*progress)
                        .label("Syncing messages")
                        .show_value()
                        .height(4.0)
                        .color(t.accent)
                        .track_color(t.separator)
                        .essential(true)
                        .build(&t.kit),
                ),
        );
    }
    if s.chat_list.filter == ChatFilter::Archived && !s.search.is_active() {
        return sidebar
            .child(archived_header(t))
            .child(el().w_full().h(1.0).fill(t.separator))
            .child(body);
    }
    if s.chat_list.filter == ChatFilter::Locked && !s.search.is_active() {
        if !s.locked_chats_accessible() {
            return sidebar.child(locked_gate(s, t));
        }
        return sidebar
            .child(locked_header(s, t))
            .child(el().w_full().h(1.0).fill(t.separator))
            .child(body);
    }
    let search_mode =
        !s.search.search_input.text.trim().is_empty() || s.search.search_filter.is_set();
    sidebar
        .child(search_bar(s, t))
        .child(if search_mode {
            crate::ui::search::search_filter_chips(s, t)
        } else {
            filter_pills(s, t)
        })
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(body)
}

fn header(s: &AppUiState, t: &WhatsAppTheme, compact_pill: bool) -> El {
    let version = {
        let mut h = DefaultHasher::new();
        match &s.session.connection {
            ConnectionState::Unlinked => 0u8.hash(&mut h),
            ConnectionState::Linking => 1u8.hash(&mut h),
            ConnectionState::Connecting => 2u8.hash(&mut h),
            ConnectionState::Syncing { progress } => {
                3u8.hash(&mut h);
                progress.map(f32::to_bits).hash(&mut h);
            }
            ConnectionState::Connected => 4u8.hash(&mut h),
            ConnectionState::Disconnected { reason } => {
                5u8.hash(&mut h);
                reason.hash(&mut h);
            }
        }
        compact_pill.hash(&mut h);
        s.contacts.new_chat_phase.is_open().hash(&mut h);
        s.starred.is_all().hash(&mut h);
        s.settings_ui.is_open().hash(&mut h);
        t.dark.hash(&mut h);
        t.increase_contrast.hash(&mut h);
        h.finish()
    };
    rune::memo("sidebar-header", version, || {
        let k = &t.kit;
        let switcher = IconButton::new(&JUMP)
            .variant(IconButtonVariant::GhostMuted)
            .label("Jump to chat")
            .help("Jump to chat")
            .shortcut("mod+k")
            .on_press(|s: &mut AppUiState, tx: &mut Tx| {
                tx.instant();
                open_quick_switcher(s);
            })
            .build(k);
        let new_chat = IconButton::new(&NEW_CHAT)
            .variant(IconButtonVariant::GhostMuted)
            .label("New chat")
            .help("New chat")
            .shortcut("mod+n")
            .pressed(s.contacts.new_chat_phase.is_open())
            .on_press(|s: &mut AppUiState, tx: &mut Tx| {
                tx.instant();
                crate::ui::contacts::open_new_chat(s);
            })
            .build(k);
        let starred = IconButton::new(&glyphs::STAR)
            .variant(IconButtonVariant::GhostMuted)
            .label("Starred messages")
            .help("Starred messages")
            .pressed(s.starred.is_all())
            .on_press(|s: &mut AppUiState, tx: &mut Tx| {
                tx.instant();
                if s.starred.is_all() {
                    crate::ui::starred::close_starred(s);
                } else {
                    crate::ui::starred::open_starred(s, None);
                }
            })
            .build(k);
        let settings = IconButton::new(&GEAR)
            .variant(IconButtonVariant::GhostMuted)
            .label("Settings")
            .help("Settings")
            .pressed(s.settings_ui.is_open())
            .on_press(|s: &mut AppUiState, tx: &mut Tx| {
                tx.instant();
                if !s.settings_ui.is_open() {
                    crate::ui::root::close_transient_popovers(s);
                }
                let _ = s.settings_step(SettingsEvent::ToggleOpen);
            })
            .build(k);

        row()
            .key("sidebar-header")
            .w_full()
            .h(56.0)
            .pl(16.0)
            .pr(8.0)
            .gap(6.0)
            .center_y()
            .child(text("WhatsApp").font(typo::TITLE).color(t.text))
            .child(connection_pill(&s.session.connection, t, compact_pill))
            .child(el().grow(1.0))
            .child(el().key("open-switcher").child(switcher))
            .child(el().key("open-new-chat").child(new_chat))
            .child(el().key("open-starred").child(starred))
            .child(el().key("open-settings").child(settings))
    })
}

pub(crate) fn open_quick_switcher(s: &mut AppUiState) {
    crate::ui::root::close_transient_popovers(s);
    s.open_quick_switcher();
}

pub(crate) fn connection_label(state: &ConnectionState, t: &WhatsAppTheme) -> (String, Color) {
    match state {
        ConnectionState::Unlinked => ("Not linked".into(), t.text_secondary),
        ConnectionState::Linking => ("Linking".into(), t.warning),
        ConnectionState::Connecting => ("Connecting".into(), t.warning),
        ConnectionState::Syncing { progress: Some(p) } => (
            format!("Syncing {:.0}%", p.clamp(0.0, 1.0) * 100.0),
            t.accent,
        ),
        ConnectionState::Syncing { progress: None } => ("Syncing".into(), t.accent),
        ConnectionState::Connected => ("Online".into(), t.accent),
        ConnectionState::Disconnected { .. } => ("Offline".into(), t.danger),
    }
}

fn connection_pill(state: &ConnectionState, t: &WhatsAppTheme, compact: bool) -> El {
    let (label, dot) = connection_label(state, t);
    let disconnected = matches!(state, ConnectionState::Disconnected { .. });
    let active = matches!(
        state,
        ConnectionState::Connecting | ConnectionState::Syncing { .. }
    );
    let shown = if disconnected {
        "Offline · Retry".to_owned()
    } else {
        label.clone()
    };
    if matches!(state, ConnectionState::Connected) {
        return el()
            .key("connection-pill")
            .role("status")
            .label(format!("Connection: {label}"))
            .help(label)
            .size(16.0, 16.0)
            .center()
            .child(
                el().size(8.0, 8.0)
                    .radius(4.0)
                    .fill(dot)
                    .border(2.0, dot.alpha(0.25)),
            );
    }
    if compact && active {
        return el()
            .key("connection-pill")
            .role("status")
            .label(format!("Connection: {label}"))
            .help(label)
            .size(22.0, 22.0)
            .radius(11.0)
            .center()
            .fill(dot.alpha(if t.dark { 0.16 } else { 0.12 }))
            .child(
                el().a11y_hidden().child(
                    Loader::new()
                        .size(11.0)
                        .color(dot)
                        .essential(true)
                        .build(&t.kit),
                ),
            );
    }
    let mut pill = row()
        .key("connection-pill")
        .role(if disconnected { "button" } else { "status" })
        .label(format!("Connection: {label}"))
        .h(22.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(11.0)
        .fill(dot.alpha(if t.dark { 0.16 } else { 0.12 }));
    pill = if active {
        pill.child(
            el().a11y_hidden().child(
                Loader::new()
                    .size(11.0)
                    .color(dot)
                    .essential(true)
                    .build(&t.kit),
            ),
        )
    } else {
        pill.child(el().size(6.0, 6.0).radius(3.0).fill(dot))
    };
    pill = pill.child(text(shown).font(typo::META_STRONG).color(t.text));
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

mod filters;
mod list;
mod locked;
mod update_notice;

use filters::{filter_pills, search_bar};
use list::chat_list;
use update_notice::update_notice;
use locked::{archived_entry, archived_header, locked_entry, locked_gate, locked_header};

pub(crate) use filters::clear_search;
pub use filters::set_filter;
pub(crate) use list::chat_row_key;
pub(crate) use list::unread_badge;
pub use list::{
    short_timestamp, typing_label, visible_chat_indices, visible_chat_indices_rc,
};
