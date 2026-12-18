use std::collections::HashSet;

use rune::{
    Cursor, El, FileDialogOptions, Icon, Key, ScrollSpec, TextEdit, Tx, col, el, icon, row, text,
};
use rune_kit::{
    Button, ButtonVariant, Dialog, Placement, Popover, ScrollBar, TextArea, TextInput, glyphs,
};

use crate::bridge::UiCommand;
use crate::domain::{
    ChatId, ContactInfo, GroupInfo, GroupJoinRequest, GroupParticipant, GroupParticipantAction,
    UserId,
};
use crate::theme::WhatsAppTheme;
use crate::ui::contacts::filtered_contacts;
use crate::ui::format::{format_date_divider, now_ts, phone_display};
use crate::ui::info_drawer::close_info_drawer;
use crate::ui::state::{
    AddParticipantsDialogState, AppUiState, CreateGroupDialogState, EditEvent, JoinGroupDialogState,
};
use crate::ui::typo;
use crate::ui::widgets::{Toggle, initials_of, photo_avatar, setting_row};

mod actions;
mod edit;
mod helpers;
mod overlays;
mod sections;
mod widgets;

use actions::*;
use helpers::*;
use widgets::*;

pub use actions::{
    open_create_group,
    close_create_group,
    open_join_group_dialog,
    close_join_group,
    open_add_participants,
    close_add_participants,
    close_leave_group,
};
pub use edit::{
    edit_section,
    settings_section,
};
pub use helpers::{
    is_own_participant,
    is_group_admin,
    can_edit_group_info,
    can_add_participants,
    contact_is_member,
    selectable_contacts,
    apply_participant_action,
};
pub use overlays::{
    overlays,
    close_remove_participant,
};
pub use sections::{
    invite_section,
    join_requests_section,
    leave_group_section,
};

static GROUP_ICON: Icon = Icon {
    name: "wa-group-admin",
    view: 24.0,
    body: r#"<circle cx="9" cy="9" r="3" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M3.5 19c0-3 2.5-5 5.5-5s5.5 2 5.5 5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/><path d="M15.5 7.2a2.8 2.8 0 0 1 0 5.6M17 14.3c2 .7 3.5 2.4 3.5 4.7" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
};

static LINK_ICON: Icon = Icon {
    name: "wa-link-admin",
    view: 24.0,
    body: r#"<path d="M10 14a4 4 0 0 0 5.7 0l3-3A4 4 0 0 0 13 5.3l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3A4 4 0 0 0 11 18.7l1-1" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#,
};

pub fn group_icon() -> &'static Icon {
    &GROUP_ICON
}

pub fn link_icon() -> &'static Icon {
    &LINK_ICON
}
