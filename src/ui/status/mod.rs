use std::path::Path;

use rune::{
    Color, Cursor, Cx, El, FileDialogOptions, Icon, Key, KeyEvent, ScrollSpec, SurfaceFit,
    TextEdit, TextStyle, Tx, col, el, icon, row, text,
};
use rune_kit::{
    Button, ButtonVariant, Dialog, IconButton, IconButtonVariant, ScrollBar, Spinner, TextInput,
    glyphs,
};

use crate::bridge::UiCommand;
use crate::domain::{
    MediaMeta, MediaStatus, MessageId, StatusAuthorGroup, StatusContent, StatusItem, UserId,
};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{IMAGE_ICON, PAUSE_ICON, PLAY_ICON, VIDEO_ICON, format_duration, now_ts};
use crate::domain::{StatusAudience, StatusAudienceChoice, StatusAudienceMode};
use crate::ui::state::{
    AppUiState, DisclosureEvent, StatusAudienceSyncState, StatusPostDialogState, StatusPostTab,
    StatusViewerEvent, StatusViewerPlayback, StatusViewerState,
};
use crate::ui::typo;
use crate::ui::widgets::{initials_of, open_external, photo_avatar};

mod actions;
mod archive;
mod body;
mod post_dialog;
mod sidebar;
mod viewer;
mod viewers;

use actions::*;
use body::*;
use viewer::*;

pub use actions::{
    close_post_status, close_viewer, open_own_status, open_own_status_viewers, open_post_status, open_status_viewer,
    retry_status_media, submit_post_status, submit_status_reply, toggle_viewer_pause,
    viewer_key_nav, viewer_next, viewer_prev,
};
pub use post_dialog::post_status_dialog;
pub use sidebar::status_sidebar_view;
pub use viewer::{status_center_view, status_viewer_overlay};
pub use archive::archived_status_overlay;
pub use viewers::status_viewers_overlay;

static REFRESH_ICON: Icon = Icon {
    name: "wa-status-refresh",
    view: 24.0,
    body: r#"<path d="M20 11a8 8 0 1 0-2.3 6.3M20 4v7h-7" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static ADD_ICON: Icon = Icon {
    name: "wa-status-add",
    view: 24.0,
    body: r#"<path d="M12 5v14M5 12h14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
};

static STATUS_GLYPH: Icon = Icon {
    name: "wa-status-glyph",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="8.5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-dasharray="4.4 2.6"/><circle cx="12" cy="12" r="3" fill="none" stroke="currentColor" stroke-width="1.8"/>"#,
};

pub const STATUS_COLORS: [u32; 8] = [
    0xFF1E6E4F, 0xFF0B7A75, 0xFF1D4E89, 0xFF3F3D9E, 0xFF6A1B9A, 0xFFAD1457, 0xFFC0392B, 0xFF6D4C41,
];

pub const STATUS_FONTS: [(i32, &str); 5] = [
    (0, "Classic"),
    (6, "Bold"),
    (2, "Script"),
    (8, "Elegant"),
    (10, "Mono"),
];

const STATUS_REACTIONS: [&str; 6] = ["❤️", "😂", "😮", "😢", "🙏", "👏"];

pub fn argb_color(argb: u32) -> Color {
    let a = ((argb >> 24) & 0xFF) as f32 / 255.0;
    let r = ((argb >> 16) & 0xFF) as f32 / 255.0;
    let g = ((argb >> 8) & 0xFF) as f32 / 255.0;
    let b = (argb & 0xFF) as f32 / 255.0;
    Color::p3a(r, g, b, if a <= 0.0 { 1.0 } else { a })
}

fn status_text_style(font: i32) -> TextStyle {
    match font {
        6 => TextStyle::new(24.0, 700.0),
        2 => TextStyle::new(26.0, 500.0).italic(),
        8 => TextStyle::new(23.0, 500.0),
        10 => TextStyle::new(20.0, 600.0),
        _ => TextStyle::new(24.0, 500.0),
    }
}

fn relative_time(ts: i64, now: i64) -> String {
    let diff = now.saturating_sub(ts).max(0);
    if diff < 60 {
        "just now".to_owned()
    } else if diff < 3_600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{}h ago", diff / 3_600)
    } else {
        format!("{}d ago", diff / 86_400)
    }
}

fn updates_label(count: usize) -> String {
    if count == 1 {
        "1 update".to_owned()
    } else {
        format!("{count} updates")
    }
}
