use rune::tok::TextStyle;
use rune::{Cx, El, Icon, col, el, icon, row, text};
use rune_kit::{Loader, Progress, glyphs};

use crate::domain::{ConnectionState, MessageId};
use crate::theme::WhatsAppTheme;
use crate::ui::composer::composer_view;
use crate::ui::root::{NAV_RAIL_WIDTH, drawer_width, is_drawer_inline, sidebar_width};
use crate::ui::state::AppUiState;
use crate::ui::typo;

mod album;
mod bubbles;
mod bulk_actions;
pub(crate) mod cards;
mod footer;
pub(crate) use footer::FooterTone;
mod header;
mod reactions;
mod rows;
mod search;
mod sender;
mod shell;
mod timeline;

pub use crate::ui::widgets::identity_color;
pub use bubbles::formatted_preview;
pub use header::{ephemeral_label, header_subtitle, toggle_info_drawer};
pub use reactions::aggregate_reactions;
pub use rows::{TimelineRowModel, group_timeline_rows, own_user_id};
pub use search::{close_chat_search, open_chat_search, step_chat_search};
pub use timeline::jump_to_message;

use bulk_actions::bulk_action_bar;
use header::{header, pinned_banner};
use search::chat_search_bar;
use timeline::timeline;

pub const TIMELINE_KEY: &str = "chat/timeline";
pub const SEARCH_FOCUS_KEY: &str = "sidebar-search";
pub const CHAT_SEARCH_INPUT_KEY: &str = "chat/search-input";

const BUBBLE_MAX_W: f32 = 560.0;
const PANE_PX: f32 = 24.0;
const HOVER_BAR_ROOM: f32 = 84.0;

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

pub(super) const TITLE: TextStyle = typo::HEADING;
pub(super) const SUBTITLE: TextStyle = typo::CAPTION;
pub(super) const META: TextStyle = typo::META;
pub(super) const SENDER: TextStyle = typo::CAPTION_STRONG;
pub(super) const PILL: TextStyle = typo::LABEL;

pub fn argb_color(argb: u32) -> rune::Color {
    rune::Color {
        r: ((argb >> 16) & 0xFF) as f32 / 255.0,
        g: ((argb >> 8) & 0xFF) as f32 / 255.0,
        b: (argb & 0xFF) as f32 / 255.0,
        a: ((argb >> 24) & 0xFF) as f32 / 255.0,
    }
}

pub fn message_key(id: &MessageId) -> String {
    format!("msg/{id}")
}

pub fn chat_pane_view(
    s: &AppUiState,
    t: &WhatsAppTheme,
    cx: &mut Cx<AppUiState>,
    layer: &mut Vec<El>,
) -> El {
    let Some(chat_id) = s.chat.active_chat.id_cloned() else {
        return empty_state(s, t);
    };
    if s.active_chat_summary().is_some_and(|c| c.locked) && !s.locked_chats_accessible() {
        return empty_state(s, t);
    }
    let scale = cx.env().scale;
    let (win_w, _) = cx.window_size();
    let drawer_take =
        if s.chat.info_drawer.is_open() && is_drawer_inline(s.settings.sidebar_width, win_w) {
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
        20.0
    } else {
        PANE_PX
    };
    let is_group = s.is_active_chat_group();
    let avatar_gutter = if is_group {
        bubbles::GROUP_AVATAR_SLOT_W + 6.0
    } else {
        0.0
    };
    let bubble_max_w = (chat_w - pane_px * 2.0 - HOVER_BAR_ROOM - avatar_gutter).clamp(180.0, BUBBLE_MAX_W);
    let media_max_w = (bubble_max_w - 22.0).clamp(160.0, 340.0);

    let summary = s.active_chat_summary();
    let pane_bg = s
        .chat_themes
        .get(&chat_id)
        .and_then(|theme| theme.background_argb(t.dark))
        .map(argb_color)
        .unwrap_or(t.chat_bg);
    let mut pane = col()
        .key("chat-pane")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .grow(1.0)
        .shrink()
        .fill(pane_bg)
        .child(header(s, t, &chat_id, summary, scale));
    if let Some(banner) = pinned_banner(s, t, &chat_id, summary) {
        pane = pane.child(banner);
    }
    if s.search.chat_search.is_open() {
        pane = pane.child(chat_search_bar(s, t));
    }
    let bottom = if s.selection_active_for(&chat_id) {
        bulk_action_bar(s, t, &chat_id)
    } else {
        composer_view(s, t, cx, layer)
    };
    pane.child(
        timeline(s, t, &chat_id, scale, pane_px, bubble_max_w, media_max_w)
            .key("chat/timeline-host"),
    )
    .child(bottom)
}

fn empty_state(s: &AppUiState, t: &WhatsAppTheme) -> El {
    if s.chat_list.chats.is_empty()
        && matches!(
            s.session.connection,
            ConnectionState::Connecting | ConnectionState::Syncing { .. }
        )
    {
        return syncing_empty_state(&s.session.connection, t);
    }
    let badge = el()
        .size(88.0, 88.0)
        .radius(44.0)
        .center()
        .fill(t.accent.alpha(0.12))
        .child(icon(&crate::ui::format::SEND_ICON, 40.0).color(t.accent_ink));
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
    let mut pane = col()
        .key("chat-empty")
        .w_full()
        .h_full()
        .grow(1.0)
        .shrink()
        .fill(t.chat_bg)
        .border_sides([0.0, 0.0, 3.0, 0.0], t.accent)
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
                .align(rune::Align::Center)
                .wrap(),
        )
        .child(hint);
    if let ConnectionState::Syncing { progress } = &s.session.connection {
        pane = pane.child(background_sync_status(*progress, t));
    }
    pane.child(col().grow(1.0)).child(lock)
}

fn syncing_empty_state(connection: &ConnectionState, t: &WhatsAppTheme) -> El {
    let connecting = matches!(connection, ConnectionState::Connecting);
    let heading = if connecting {
        "Connecting to WhatsApp"
    } else {
        "Syncing your messages"
    };
    let subtitle = if connecting {
        "Establishing an encrypted session with your phone."
    } else {
        "Downloading your recent chats and messages. Keep WhatsApp connected on your phone — chats will appear automatically."
    };
    let progress = match connection {
        ConnectionState::Syncing { progress } => *progress,
        _ => None,
    };
    let stage_label = match connection {
        ConnectionState::Connecting => "Connecting…",
        ConnectionState::Syncing { progress: None } => "Waiting for chat history…",
        ConnectionState::Syncing { progress: Some(_) } => "Downloading chats",
        _ => "Waiting for chat history…",
    };
    let badge = el()
        .size(84.0, 84.0)
        .radius(42.0)
        .center()
        .fill(t.accent.alpha(0.12))
        .child(
            el().a11y_hidden().child(
                Loader::new()
                    .size(32.0)
                    .color(t.accent_ink)
                    .essential(true)
                    .build(&t.kit),
            ),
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
        .key("chat-syncing")
        .w_full()
        .h_full()
        .grow(1.0)
        .shrink()
        .fill(t.chat_bg)
        .border_sides([0.0, 0.0, 3.0, 0.0], t.accent)
        .center()
        .gap(14.0)
        .padding(32.0)
        .child(col().grow(1.0))
        .child(badge)
        .child(text(heading).font(typo::DISPLAY).color(t.text))
        .child(
            text(subtitle)
                .font(typo::UI)
                .color(t.text_secondary)
                .max_w(420.0)
                .wrap()
                .align(rune::Align::Center),
        )
        .child(
            el().key("chat-sync-progress")
                .w_full()
                .max_w(320.0)
                .pt(6.0)
                .child(
                    Progress::new(progress)
                        .label(stage_label)
                        .show_value()
                        .height(6.0)
                        .color(t.accent)
                        .track_color(t.separator)
                        .essential(true)
                        .build(&t.kit),
                ),
        )
        .child(col().grow(1.0))
        .child(lock)
}

fn background_sync_status(progress: Option<f32>, t: &WhatsAppTheme) -> El {
    let label = match progress {
        Some(progress) => format!(
            "Syncing older messages · {:.0}%",
            progress.clamp(0.0, 1.0) * 100.0
        ),
        None => "Syncing older messages in the background…".to_owned(),
    };
    row()
        .key("chat-bg-sync-status")
        .center_y()
        .gap(8.0)
        .px(12.0)
        .py(6.0)
        .radius(999.0)
        .fill(t.tok.card)
        .border(1.0, t.separator)
        .role("status")
        .label(label.clone())
        .child(
            el().a11y_hidden().child(
                Loader::new()
                    .size(13.0)
                    .color(t.accent)
                    .essential(true)
                    .build(&t.kit),
            ),
        )
        .child(text(label).font(SUBTITLE).color(t.text_secondary))
}
