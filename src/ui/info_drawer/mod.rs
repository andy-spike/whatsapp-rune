use rune::{Cursor, El, ScrollSpec, TextStyle, Tx, col, el, icon, row, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, Dialog, IconButton, IconButtonVariant, ScrollBar,
    Spinner, TextInput, glyphs,
};

use crate::bridge::UiCommand;
use crate::domain::{
    ChatId, ContactInfo, GroupInfo, GroupParticipant, MUTED_FOREVER, MediaStatus, MessageItem,
    MessageKind, UserId,
};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{format_date_divider, format_file_size, now_ts, phone_display};
use crate::ui::gallery;
use crate::ui::group_admin;
use crate::ui::labels::open_chat_labels;
use crate::ui::menus::{set_archived, set_favorite, set_locked, set_muted, set_pinned};
use crate::ui::sidebar::LABELS;
use crate::ui::state::{
    AppUiState, EditEvent, InfoDrawerEvent, LightboxState,
};
use crate::ui::typo;
use crate::ui::widgets::{
    Toggle, initials_of, open_external, photo_avatar, previewable_avatar, setting_row,
};

mod actions;
mod media;
mod overlays;
mod participants;
mod profile;

use actions::*;
use media::*;
use participants::*;
use profile::*;

pub use overlays::{
    overlays,
};
pub use participants::{
    Role,
    participant_role,
    sorted_participants,
};

pub const DRAWER_WIDTH: f32 = 320.0;

pub fn drawer_commit_motion(tx: &mut rune::Tx, _opening: bool) {
    tx.instant();
}
const SECTION_PX: f32 = 20.0;
const MEDIA_TILES: usize = 6;
const DOC_ROWS: usize = 3;

const TITLE: TextStyle = typo::TITLE;
const HEADING: TextStyle = typo::HEADING;
const BODY: TextStyle = typo::BODY;
const LABEL: TextStyle = typo::SECTION;
const META: TextStyle = typo::CAPTION;

pub fn info_drawer_view(s: &AppUiState, t: &WhatsAppTheme, width: f32) -> Option<El> {
    if !s.chat.info_drawer.is_open() {
        return None;
    }
    let chat_id = s.chat.active_chat.as_ref()?;
    let is_group = s.is_active_chat_group();
    let group = s.groups.group_info.get(chat_id);
    let contact = s.contacts.items.get(&UserId::new(chat_id.as_str()));

    let mut body = col()
        .key(format!("info-body/{chat_id}"))
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(8.0)
        .pb(16.0)
        .scroll(ScrollSpec::default())
        .child(profile(s, t, chat_id, is_group, group, contact));

    if is_group {
        if let Some(group) = group {
            body = body.child(group_admin::edit_section(s, t, chat_id, group));
            if let Some(settings) = group_admin::settings_section(s, t, chat_id, group) {
                body = body.child(settings);
            }
            if let Some(invite) = group_admin::invite_section(s, t, chat_id, group) {
                body = body.child(invite);
            }
            if let Some(requests) = group_admin::join_requests_section(s, t, chat_id, group) {
                body = body.child(requests);
            }
        }
    } else if let Some(about) = contact.and_then(|c| c.about.clone()).filter(|a| !a.trim().is_empty())
    {
        body = body.child(
            section(t, "info-about")
                .child(
                    text("About")
                        .font(LABEL)
                        .color(t.text_secondary),
                )
                .child(
                    text(about)
                        .font(BODY)
                        .color(t.text)
                        .wrap_anywhere()
                        .selectable(true)
                        .selection_color(t.selection)
                        .w_full(),
                ),
        );
    }

    if let Some(media) = shared_media(s, t, chat_id, width) {
        body = body.child(media);
    }
    if !is_group
        && let Some(groups) = common_groups(s, t, chat_id)
    {
        body = body.child(groups);
    }
    body = body.child(quick_actions(s, t, chat_id));
    body = body.child(disappearing(s, t, chat_id));
    body = body.child(chat_actions(t, chat_id));
    if !is_group {
        body = body.child(contact_actions(s, t, chat_id, contact));
    }
    if is_group {
        body = body.child(participants(s, t, group));
        body = body.child(group_admin::leave_group_section(t, chat_id));
    }

    let title = if is_group {
        "Group info"
    } else {
        "Contact info"
    };
    let header = row()
        .key("info-header")
        .w_full()
        .h(60.0)
        .px(12.0)
        .gap(10.0)
        .center_y()
        .fill(t.header)
        .child(
            el().key("info-close").child(
                IconButton::new(&glyphs::CLOSE)
                    .variant(IconButtonVariant::GhostMuted)
                    .label("Close info")
                    .help("Close")
                    .on_press(|s: &mut AppUiState, tx: &mut Tx| {
                        drawer_commit_motion(tx, false);
                        close(s);
                    })
                    .build(&t.kit),
            ),
        )
        .child(text(title).font(HEADING).color(t.text));

    Some(
        row()
            .key("info-drawer")
            .role("complementary")
            .label(title)
            .w(width)
            .h_full()
            .min_h(0.0)
            .fill(t.chat_bg)
            .on_escape(|s: &mut AppUiState, _tx| close(s))
            .child(el().w(1.0).h_full().fill(t.separator))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .h_full()
                    .min_h(0.0)
                    .child(header)
                    .child(el().w_full().h(1.0).fill(t.separator))
                    .child(body.scroll_bar(&t.kit)),
            ),
    )
}

pub fn close_info_drawer(s: &mut AppUiState) {
    let _ = s.info_drawer_step(InfoDrawerEvent::Close);
    let _ = s.contacts.contact_editing.step(EditEvent::Stop);
    s.contacts.contact_name_input = rune::TextEdit::default();
    let _ = s.groups.group_subject_editing.step(EditEvent::Stop);
    s.groups.group_subject_input = rune::TextEdit::default();
    let _ = s.groups.group_description_editing.step(EditEvent::Stop);
    s.groups.group_description_input = rune::TextEdit::default();
    s.groups.participant_menu.close();
    s.groups.confirm_remove_participant.close();
    s.groups.confirm_leave_group.close();
    s.groups.add_participants_dialog.close();
}

fn close(s: &mut AppUiState) {
    close_info_drawer(s);
}

fn section(t: &WhatsAppTheme, key: &str) -> El {
    col()
        .key(key)
        .w_full()
        .px(SECTION_PX)
        .py(14.0)
        .gap(8.0)
        .fill(t.sidebar)
}

pub fn phone_label(chat_id: &ChatId, contact: Option<&ContactInfo>) -> Option<String> {
    if let Some(phone) = contact.and_then(|c| c.phone.clone()) {
        return Some(phone_display(&format!("+{phone}")));
    }
    let (user, server) = chat_id.as_str().split_once('@')?;
    (server == "s.whatsapp.net" && !user.is_empty() && user.bytes().all(|b| b.is_ascii_digit()))
        .then(|| phone_display(&format!("+{user}")))
}
