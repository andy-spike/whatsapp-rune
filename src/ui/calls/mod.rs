use std::path::PathBuf;

use rune::{Color, Cursor, Cx, El, Icon, ScrollSpec, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, ScrollBar};

use crate::bridge::UiCommand;
use crate::domain::{CallDirection, CallOutcome, CallRecord, ChatId, UserId};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{format_date_divider, format_time, now_ts, phone_display};
use crate::ui::state::{AppUiState, CallEvent, CallFilter};
use crate::ui::typo;
use crate::ui::widgets::{initials_of, photo_avatar};

mod detail;
mod helpers;
mod overlays;
mod sidebar;

use helpers::*;

pub(crate) use helpers::format_call_notification;
pub use detail::call_detail_view;
pub use overlays::incoming_call_overlay;
pub use sidebar::calls_sidebar_view;

static CALLS_ICON: Icon = Icon {
    name: "wa-calls-empty",
    view: 24.0,
    body: r#"<path d="M6.6 3.6 9.4 3c.5-.1 1 .2 1.2.7l1.3 3.3c.2.5.1 1-.3 1.3L9.9 9.5a14.2 14.2 0 0 0 4.6 4.6l1.2-1.7c.3-.4.8-.5 1.3-.3l3.3 1.3c.5.2.8.7.7 1.2l-.6 2.8c-.1.6-.7 1-1.3 1C11 18.9 5.1 13 3.6 4.9c-.1-.6.3-1.2.9-1.3Z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/>"#,
};

static VOICE_ICON: Icon = Icon {
    name: "wa-calls-voice",
    view: 16.0,
    body: r#"<path d="M4.4 2.4 6.3 2c.3 0 .6.1.8.4l.8 2.1c.1.3.1.6-.2.8l-1 1a9.2 9.2 0 0 0 3 3l1-1c.2-.3.5-.3.8-.2l2.1.8c.3.2.5.5.4.8l-.4 1.9c0 .4-.4.7-.8.7-5.9 0-10.4-4.5-10.4-10.4 0-.4.3-.8.7-.8Z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>"#,
};

static VIDEO_ICON: Icon = Icon {
    name: "wa-calls-video",
    view: 16.0,
    body: r#"<rect x="2" y="4" width="8.5" height="8" rx="1.6" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M10.5 7.2 14 5.2v5.6l-3.5-2Z" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"/>"#,
};

pub fn format_call_duration(secs: u32) -> String {
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;
    if hours > 0 {
        if minutes > 0 {
            format!("{hours}h {minutes}m")
        } else {
            format!("{hours}h")
        }
    } else if minutes > 0 {
        if seconds > 0 {
            format!("{minutes}m {seconds}s")
        } else {
            format!("{minutes}m")
        }
    } else {
        format!("{seconds}s")
    }
}
