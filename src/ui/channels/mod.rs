use rune::{Color, Cursor, Cx, El, FileDialogOptions, Icon, Key, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, Dialog, IconButton, IconButtonVariant, ScrollBar, TextInput, glyphs,
};

use crate::bridge::UiCommand;
use crate::domain::{
    ChannelFollower, ChannelPollOption, ChannelPost,
    ChannelPostKind, ChannelRole, ChannelSummary, ChatId, UserId,
};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{format_date_divider, format_time, now_ts};
use crate::ui::state::{
    AppUiState, ChannelAdminsDialogState, ChannelEditPostDialogState, ChannelEditorDialogState,
    ChannelEditorTarget, ChannelFollowersDialogState, ChannelJoinDialogState, ChannelJoinPhase,
    ChannelMediaDialogState, ChannelPollDialogState, ChannelTransferDialogState, LoadState,
};
use crate::ui::typo;
use crate::ui::widgets::{Toggle, formatted_body, initials_of, photo_avatar, setting_row};

mod actions;
mod admin_dialogs;
mod feed;
mod helpers;
mod overlays;
mod post;
mod sidebar;

use actions::*;
use helpers::*;
use post::*;

pub use actions::{
    close_channel_admins, close_channel_editor, close_channel_followers, close_channel_media_dialog,
    close_channel_poll_dialog, close_delete_channel, close_demote_channel_admin,
    close_edit_channel_post, close_join_channel_dialog, close_leave_channel,
    close_transfer_channel_ownership, open_channel_admins, open_channel_followers,
    open_channel_media_dialog, open_channel_poll_dialog, open_create_channel_dialog,
    open_edit_channel_dialog, open_edit_channel_post, open_join_channel_dialog,
    open_transfer_channel_ownership, request_demote_channel_admin,
};
pub use feed::channel_feed_view;
pub use overlays::{close_channel_info, overlays};
pub use sidebar::channels_sidebar_view;

static CHANNELS_ICON: Icon = Icon {
    name: "wa-channels-pane",
    view: 24.0,
    body: r#"<path d="M4 10.2v3.6c0 .6.4 1 1 1h2.2l2.8 3.6c.4.5 1.2.2 1.2-.4v-3.2l8.2 3.4c.6.3 1.6-.2 1.6-.9V6.7c0-.7-1-1.2-1.6-.9L10.2 9.2H5c-.6 0-1 .4-1 1Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/>"#,
};

static VERIFIED_ICON: Icon = Icon {
    name: "wa-channel-verified",
    view: 24.0,
    body: r#"<path d="M12 2.5l2.2 1.7 2.8-.1 1 2.6 2.4 1.5-.8 2.7.8 2.7-2.4 1.5-1 2.6-2.8-.1L12 21.5l-2.2-1.8-2.8.1-1-2.6-2.4-1.5.8-2.7-.8-2.7 2.4-1.5 1-2.6 2.8.1Z" fill="currentColor"/><path d="M8.5 12l2.3 2.3 4.7-4.9" fill="none" stroke="white" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static REFRESH_ICON: Icon = Icon {
    name: "wa-channel-refresh",
    view: 16.0,
    body: r#"<path d="M13 8a5 5 0 1 1-1.46-3.54M13 2.5V5h-2.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
