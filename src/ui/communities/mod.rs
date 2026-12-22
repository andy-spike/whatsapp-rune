use rune::{Cursor, Cx, El, Icon, ScrollSpec, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, ScrollBar, Spinner, TextArea, TextInput, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{ChatId, ChatKind, CommunitySubgroup, CommunitySummary, GroupParticipant};
use crate::theme::WhatsAppTheme;
use crate::ui::contacts::filtered_contacts;
use crate::ui::format::{format_time, phone_display};
use crate::ui::group_admin;
use crate::ui::state::{AppUiState, DestructiveAction};
use crate::ui::typo;
use crate::ui::widgets::{Toggle, initials_of, photo_avatar, setting_row};

mod comments;
mod detail;
mod helpers;
mod members;
mod overlays;
mod sidebar;

use comments::*;
use helpers::*;

pub use detail::community_detail_view;
pub use overlays::{close_topmost_overlay, overlays};
pub use sidebar::communities_sidebar_view;

static COMMUNITY_ICON: Icon = Icon {
    name: "wa-community",
    view: 24.0,
    body: r#"<circle cx="9" cy="8" r="3" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M3.5 19c0-3 2.5-5.2 5.5-5.2s5.5 2.2 5.5 5.2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><circle cx="17" cy="9" r="2.3" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M16 14.2c2.4.4 4.2 2.1 4.2 4.4" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#,
};

static MEGAPHONE_ICON: Icon = Icon {
    name: "wa-community-announcements",
    view: 24.0,
    body: r#"<path d="M4 10.2v3.6c0 .6.4 1 1 1h2.2l2.8 3.6c.4.5 1.2.2 1.2-.4v-3.2l8.2 3.4c.6.3 1.6-.2 1.6-.9V6.7c0-.7-1-1.2-1.6-.9L10.2 9.2H5c-.6 0-1 .4-1 1Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/>"#,
};
