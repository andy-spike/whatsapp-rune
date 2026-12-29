use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use rune::{Cursor, El, ScrollSpec, TextStyle, Tx, col, el, icon, row, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, Dialog, IconButton, IconButtonVariant, ScrollBar,
    Spinner, TextInput, glyphs,
};

use crate::bridge::UiCommand;
use crate::domain::{
    ChatId, ContactInfo, GroupInfo, GroupParticipant, MUTED_FOREVER, MediaMeta, MediaStatus,
    MessageItem, MessageKind, UserId,
};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{
    format_date_divider, format_file_size, format_jid_phone, now_ts, phone_display,
};
use crate::ui::gallery;
use crate::ui::group_admin;
use crate::ui::labels::open_chat_labels;
use crate::ui::menus::{set_archived, set_favorite, set_locked, set_muted, set_pinned};
use crate::ui::sidebar::LABELS;
use crate::ui::state::{AppUiState, EditEvent, InfoDrawerEvent, LightboxState};
use crate::ui::typo;
use crate::ui::widgets::{
    Toggle, initials_of, open_external, photo_avatar, previewable_avatar, setting_row,
};

mod actions;
mod business;
mod media;
mod overlays;
mod participants;
mod profile;
mod scheduled;
mod theme;

use actions::*;
use media::*;
use participants::*;
use profile::*;
use scheduled::scheduled_section;
use theme::chat_theme;

pub use overlays::overlays;
pub use participants::{Role, participant_role, sorted_participants};

pub const DRAWER_WIDTH: f32 = 320.0;

pub fn drawer_commit_motion(tx: &mut rune::Tx, _opening: bool) {
    tx.instant();
}

pub(super) fn version_of(build: impl FnOnce(&mut DefaultHasher)) -> u64 {
    let mut hasher = DefaultHasher::new();
    build(&mut hasher);
    hasher.finish()
}

pub(super) fn hash_theme(t: &WhatsAppTheme, h: &mut DefaultHasher) {
    t.dark.hash(h);
    t.increase_contrast.hash(h);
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
    if !s.chat.info_drawer.is_open() || !s.active_chat_accessible() {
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
        .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
        .child(profile(s, t, chat_id, is_group, group, contact));

    if is_group {
        if let Some(group) = group {
            body = body.child(group_admin::edit_section(s, t, chat_id, group));
            if let Some(reports) = group_admin::reports_section(s, t, chat_id, group) {
                body = body.child(reports);
            }
            if let Some(label_section) = group_admin::member_label_section(s, t, chat_id, group) {
                body = body.child(label_section);
            }
            if let Some(settings) = group_admin::settings_section(s, t, chat_id, group) {
                body = body.child(settings);
            }
            let admin = group_admin::is_group_admin(s, group);
            let invite_link = s
                .groups
                .group_invite_links
                .get(chat_id)
                .or(group.invite_link.as_ref());
            if admin || invite_link.is_some() {
                let invite_version = version_of(|h| {
                    hash_theme(t, h);
                    chat_id.hash(h);
                    admin.hash(h);
                    invite_link.map(String::as_str).hash(h);
                });
                let invite_el = rune::memo("group-invite", invite_version, || {
                    group_admin::invite_section(s, t, chat_id, group).unwrap_or_else(el)
                });
                body = body.child(invite_el);
            }
            if admin {
                let requests_version = version_of(|h| {
                    hash_theme(t, h);
                    chat_id.hash(h);
                    admin.hash(h);
                    (now_ts() / 60).hash(h);
                    if let Some(requests) = s.groups.group_join_requests.get(chat_id) {
                        true.hash(h);
                        requests.len().hash(h);
                        for request in requests {
                            request.user_id.hash(h);
                            request.name.hash(h);
                            request.requested_at.hash(h);
                            if let Some(contact) = s.contacts.items.get(&request.user_id) {
                                contact.name.hash(h);
                                contact.push_name.hash(h);
                                contact.phone.hash(h);
                                contact.avatar_path.hash(h);
                                if let Some(path) = contact.avatar_path.as_ref() {
                                    crate::ui::widgets::path_is_file_cached(path).hash(h);
                                }
                            }
                        }
                    } else {
                        false.hash(h);
                    }
                });
                let requests_el = rune::memo("group-join-requests", requests_version, || {
                    group_admin::join_requests_section(s, t, chat_id, group).unwrap_or_else(el)
                });
                body = body.child(requests_el);
            }
        }
    } else if let Some(about) = contact
        .and_then(|c| c.about.clone())
        .filter(|a| !a.trim().is_empty())
    {
        let about_version = version_of(|h| {
            hash_theme(t, h);
            chat_id.hash(h);
            about.hash(h);
        });
        let about_el = rune::memo("info-about", about_version, || {
            section(t, "info-about")
                .child(text("About").font(LABEL).color(t.text_secondary))
                .child(
                    text(about)
                        .font(BODY)
                        .color(t.text)
                        .wrap_anywhere()
                        .selectable(true)
                        .selection_color(t.selection)
                        .w_full(),
                )
        });
        body = body.child(about_el);
    }

    if !is_group && let Some(business) = business::business_profile(s, t, chat_id) {
        body = body.child(business);
    }

    if let Some(media) = shared_media(s, t, chat_id, width) {
        body = body.child(media);
    }
    if !is_group && let Some(groups) = common_groups(s, t, chat_id) {
        body = body.child(groups);
    }
    body = body.child(quick_actions(s, t, chat_id));
    body = body.child(chat_theme(s, t, chat_id));
    body = body.child(disappearing(s, t, chat_id));
    body = body.child(chat_actions(t, chat_id));
    body = body.child(scheduled_section(s, t, chat_id));
    if !is_group {
        body = body.child(contact_actions(s, t, chat_id, contact));
    }
    if is_group {
        body = body.child(participants(s, t, group));
        let leave_version = version_of(|h| {
            hash_theme(t, h);
            chat_id.hash(h);
        });
        let leave_el = rune::memo("group-danger", leave_version, || {
            group_admin::leave_group_section(t, chat_id)
        });
        body = body.child(leave_el);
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
    participants::reset_expanded_groups();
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
