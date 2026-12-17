use rune::{Cursor, El, ScrollSpec, TextStyle, col, el, icon, row, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, IconButton, IconButtonVariant, ScrollBar, Spinner,
    TextInput, glyphs,
};

use crate::bridge::UiCommand;
use crate::domain::{
    ChatId, ContactInfo, GroupInfo, GroupParticipant, MUTED_FOREVER, MediaStatus, MessageItem,
    MessageKind, UserId,
};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{format_date_divider, format_file_size, now_ts, phone_display};
use crate::ui::group_admin;
use crate::ui::menus::{set_archived, set_muted, set_pinned};
use crate::ui::state::{AppUiState, LightboxState};
use crate::ui::typo;
use crate::ui::widgets::{
    Toggle, initials_of, open_external, photo_avatar, previewable_avatar, setting_row,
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
    if !s.info_drawer_open {
        return None;
    }
    let chat_id = s.active_chat.as_ref()?;
    let is_group = s.is_active_chat_group();
    let group = s.group_info.get(chat_id);
    let contact = s.contacts.get(&UserId::new(chat_id.as_str()));

    let mut body = col()
        .key("info-body")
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

    if let Some(media) = shared_media(t, s.active_messages(), width) {
        body = body.child(media);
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
                    .on_press_tx(|s: &mut AppUiState, tx| {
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
    s.info_drawer_open = false;
    s.contact_editing = false;
    s.contact_name_input = rune::TextEdit::default();
    s.group_subject_editing = false;
    s.group_subject_input = rune::TextEdit::default();
    s.group_description_editing = false;
    s.group_description_input = rune::TextEdit::default();
    s.participant_menu = None;
    s.confirm_leave_group = None;
    s.add_participants_dialog = None;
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

fn profile(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    is_group: bool,
    group: Option<&GroupInfo>,
    contact: Option<&ContactInfo>,
) -> El {
    let summary = s.active_chat_summary();
    let title = summary
        .map(|c| c.title.clone())
        .filter(|t| !t.is_empty())
        .or_else(|| group.map(|g| g.subject.clone()))
        .or_else(|| contact.map(ContactInfo::display_name))
        .map_or_else(|| chat_id.to_string(), |title| phone_display(&title));
    let initials = summary
        .map(|c| c.initials.clone())
        .filter(|i| !i.is_empty())
        .unwrap_or_else(|| initials_of(&title));

    let avatar_path = summary
        .and_then(|c| c.avatar_path.as_deref())
        .or_else(|| contact.and_then(|c| c.avatar_path.as_deref()));
    let avatar = previewable_avatar(
        photo_avatar(s, t, chat_id.as_str(), &initials, avatar_path, 96.0, 2.0).key("info-avatar"),
        chat_id,
        avatar_path,
        &title,
    );
    let card = section(t, "info-profile")
        .items_center()
        .py(24.0)
        .child(avatar)
        .child(el().h(4.0))
        .child(
            text(title)
                .key("info-title")
                .font(TITLE)
                .color(t.text)
                .wrap_anywhere()
                .w_full()
                .align(rune::Align::Center),
        );
    if is_group {
        append_group_meta(card, t, group)
    } else {
        append_contact_meta(card, t, chat_id, contact)
    }
}

fn append_group_meta(mut card: El, t: &WhatsAppTheme, group: Option<&GroupInfo>) -> El {
    let subtitle = match group {
        Some(g) => format!(
            "Group · {} participant{}",
            g.participants.len(),
            if g.participants.len() == 1 { "" } else { "s" }
        ),
        None => "Group".into(),
    };
    card = card.child(
        text(subtitle)
            .key("info-subtitle")
            .font(BODY)
            .color(t.text_secondary),
    );
    if let Some(created) = group.and_then(|g| g.created_at) {
        card = card.child(
            text(format!(
                "Created {}",
                format_date_divider(created, now_ts())
            ))
            .key("info-created")
            .font(META)
            .color(t.text_secondary),
        );
    }
    card
}

fn append_contact_meta(
    mut card: El,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    contact: Option<&ContactInfo>,
) -> El {
    if let Some(phone) = phone_label(chat_id, contact) {
        card = card.child(
            text(phone)
                .key("info-phone")
                .font(BODY)
                .color(t.text_secondary)
                .selectable(true)
                .selection_color(t.selection),
        );
    }
    if let Some(push) = contact.and_then(|c| c.push_name.clone())
        && contact
            .and_then(|c| c.name.as_ref())
            .is_some_and(|n| n != &push)
    {
        card = card.child(
            text(format!("~{push}"))
                .key("info-push-name")
                .font(META)
                .color(t.text_secondary)
                .max_w(280.0)
                .truncate(),
        );
    }
    card
}

fn quick_actions(s: &AppUiState, t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    let summary = s.active_chat_summary();
    let muted = summary.is_some_and(|c| c.is_muted(now_ts()));
    let pinned = summary.is_some_and(|c| c.pinned);
    let archived = summary.is_some_and(|c| c.archived);

    let (a, b, c) = (chat_id.clone(), chat_id.clone(), chat_id.clone());
    section(t, "info-actions")
        .gap(14.0)
        .child(setting_row(
            t,
            "info-mute",
            "Mute notifications",
            None,
            Toggle::new(muted).on_toggle(move |s: &mut AppUiState| {
                set_muted(s, &a, if muted { None } else { Some(MUTED_FOREVER) })
            }),
        ))
        .child(setting_row(
            t,
            "info-pin",
            "Pin chat",
            None,
            Toggle::new(pinned).on_toggle(move |s: &mut AppUiState| set_pinned(s, &b, !pinned)),
        ))
        .child(setting_row(
            t,
            "info-archive",
            "Archive chat",
            None,
            Toggle::new(archived)
                .on_toggle(move |s: &mut AppUiState| set_archived(s, &c, !archived)),
        ))
}

const EPHEMERAL_OPTIONS: [(&str, &str, u32); 4] = [
    ("Off", "info-ephemeral-off", 0),
    ("24 hours", "info-ephemeral-24h", 86_400),
    ("7 days", "info-ephemeral-7d", 604_800),
    ("90 days", "info-ephemeral-90d", 7_776_000),
];

fn disappearing(s: &AppUiState, t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    let current = s
        .active_chat_summary()
        .map_or(0, |summary| summary.ephemeral_expiration);
    let mut options = row().w_full().gap(6.0).flex_wrap();
    for (label, key, secs) in EPHEMERAL_OPTIONS {
        let selected = current == secs;
        let chat = chat_id.clone();
        let ink = if selected { t.accent } else { t.text_secondary };
        let button = el()
            .key(key)
            .h(28.0)
            .px(10.0)
            .center_y()
            .radius(14.0)
            .fill(if selected {
                t.accent.alpha(0.14)
            } else {
                t.text.alpha(0.05)
            })
            .role("radio")
            .label(label)
            .a11y_selected(selected)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .child(text(label).font(LABEL).color(ink))
            .on_press(move |s: &mut AppUiState| {
                if let Some(summary) = s.chat_mut(&chat) {
                    summary.ephemeral_expiration = secs;
                }
                s.dispatch(UiCommand::SetDisappearingTimer {
                    chat: chat.clone(),
                    duration_secs: secs,
                });
            });
        options = options.child(button);
    }
    section(t, "info-disappearing")
        .gap(10.0)
        .child(
            text("Disappearing messages")
                .font(BODY)
                .color(t.text),
        )
        .child(
            text("New messages disappear after the selected time")
                .font(META)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        )
        .child(options)
}

fn action_row(
    t: &WhatsAppTheme,
    key: &str,
    glyph: &'static rune::Icon,
    label: &str,
    danger: bool,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    let ink = if danger { t.danger } else { t.text_secondary };
    row()
        .key(key)
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(Cursor::Pointer)
        .w_full()
        .py(8.0)
        .px(6.0)
        .gap(12.0)
        .center_y()
        .radius(8.0)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(on_press)
        .child(icon(glyph, 18.0).color(ink))
        .child(
            text(label.to_owned())
                .font(BODY)
                .color(if danger { t.danger } else { t.text })
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
}

fn chat_actions(t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    let starred_chat = chat_id.clone();
    let clear_chat = chat_id.clone();
    section(t, "info-chat-actions")
        .gap(2.0)
        .child(action_row(
            t,
            "info-starred",
            &glyphs::STAR_FILLED,
            "Starred messages",
            false,
            move |s| {
                crate::ui::starred::open_starred(s, Some(starred_chat.clone()));
            },
        ))
        .child(action_row(
            t,
            "info-clear-chat",
            &glyphs::CIRCLE_X,
            "Clear chat",
            true,
            move |s| {
                s.request_clear_chat(clear_chat.clone());
            },
        ))
}

fn current_contact_name(
    s: &AppUiState,
    chat_id: &ChatId,
    contact: Option<&ContactInfo>,
) -> String {
    contact
        .and_then(|c| c.name.clone())
        .or_else(|| contact.and_then(|c| c.push_name.clone()))
        .or_else(|| s.active_chat_summary().map(|c| c.title.clone()))
        .unwrap_or_else(|| chat_id.to_string())
}

fn save_contact_name(s: &mut AppUiState, chat_id: &ChatId) {
    let full_name = s.contact_name_input.text.trim().to_owned();
    if full_name.is_empty() {
        s.push_toast("Enter a contact name", true);
        return;
    }
    let first_name = crate::domain::first_name(&full_name).to_owned();
    s.contact_editing = false;
    s.contact_name_input = rune::TextEdit::default();
    s.dispatch(UiCommand::SaveContact {
        user: UserId::new(chat_id.0.clone()),
        full_name,
        first_name,
    });
}

fn contact_actions(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    contact: Option<&ContactInfo>,
) -> El {
    let mut card = section(t, "info-contact-actions").gap(4.0);
    if s.contact_editing {
        let submit_chat = chat_id.clone();
        let input = TextInput::new(&s.contact_name_input)
            .placeholder("Contact name")
            .label("Contact name")
            .plain()
            .text_style(typo::BODY)
            .width(None)
            .on_edit(|s: &mut AppUiState| &mut s.contact_name_input)
            .on_submit(move |s: &mut AppUiState, _tx| save_contact_name(s, &submit_chat))
            .build(&t.kit)
            .key("info-contact-name");
        let buttons = row()
            .w_full()
            .gap(8.0)
            .child(el().grow(1.0))
            .child(
                el().key("info-contact-cancel").child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppUiState| {
                            s.contact_editing = false;
                            s.contact_name_input = rune::TextEdit::default();
                        })
                        .build(&t.kit),
                ),
            )
            .child(
                el().key("info-contact-save").child(
                    Button::new("Save")
                        .variant(ButtonVariant::Submit)
                        .disabled(s.contact_name_input.text.trim().is_empty())
                        .on_press({
                            let save_chat = chat_id.clone();
                            move |s: &mut AppUiState| {
                                save_contact_name(s, &save_chat);
                            }
                        })
                        .build(&t.kit),
                ),
            );
        card = card.child(input).child(buttons);
        return card;
    }

    let current = current_contact_name(s, chat_id, contact);
    card = card.child(action_row(
        t,
        "info-contact-edit",
        &crate::ui::format::EDIT_ICON,
        "Edit contact name",
        false,
        move |s| {
            s.contact_editing = true;
            s.contact_name_input = rune::TextEdit::new(current.clone());
            s.contact_name_input.focused = true;
        },
    ));
    if chat_id.as_str().ends_with("@s.whatsapp.net") {
        let remove_user = UserId::new(chat_id.0.clone());
        card = card.child(action_row(
            t,
            "info-remove-contact",
            &crate::ui::media::TRASH_ICON,
            "Remove contact",
            true,
            move |s| {
                s.contact_editing = false;
                s.contact_name_input = rune::TextEdit::default();
                s.dispatch(UiCommand::RemoveContact {
                    user: remove_user.clone(),
                });
            },
        ));
    }
    card
}

fn ready_path(msg: &MessageItem) -> Option<std::path::PathBuf> {
    let media = msg.kind.media()?;
    match media.status {
        MediaStatus::Ready => media.local_path.clone(),
        _ => None,
    }
}

fn shared_media(t: &WhatsAppTheme, messages: &[MessageItem], width: f32) -> Option<El> {
    let visual: Vec<&MessageItem> = messages
        .iter()
        .rev()
        .filter(|m| {
            !m.deleted
                && matches!(
                    m.kind,
                    MessageKind::Image { .. } | MessageKind::Video { .. }
                )
        })
        .collect();
    let docs: Vec<&MessageItem> = messages
        .iter()
        .rev()
        .filter(|m| !m.deleted && matches!(m.kind, MessageKind::Document { .. }))
        .collect();
    let total = visual.len() + docs.len();
    if total == 0 {
        return None;
    }

    let mut card = section(t, "info-media").child(
        row()
            .w_full()
            .center_y()
            .child(
                text("Media and docs")
                    .font(LABEL)
                    .color(t.text_secondary)
                    .grow(1.0),
            )
            .child(
                text(total.to_string())
                    .key("info-media-count")
                    .font(LABEL)
                    .color(t.text_secondary),
            ),
    );

    if !visual.is_empty() {
        let gap = 6.0;
        let tile = ((width - 1.0 - 2.0 * SECTION_PX - 2.0 * gap) / 3.0).floor();
        let mut grid = col().w_full().gap(gap);
        for chunk in visual
            .iter()
            .take(MEDIA_TILES)
            .collect::<Vec<_>>()
            .chunks(3)
        {
            let mut line = row().gap(gap);
            for msg in chunk {
                line = line.child(media_tile(t, msg, tile));
            }
            grid = grid.child(line);
        }
        card = card.child(grid);
    }

    for msg in docs.iter().take(DOC_ROWS) {
        card = card.child(doc_row(t, msg));
    }
    Some(card)
}

fn media_tile(t: &WhatsAppTheme, msg: &MessageItem, size: f32) -> El {
    let video = matches!(msg.kind, MessageKind::Video { .. });
    let glyph = if video {
        &glyphs::TRIANGLE_RIGHT
    } else {
        &glyphs::FILE_IMAGE
    };
    let mut tile = el()
        .key(format!("info-media-{}", msg.id))
        .size(size, size)
        .radius(6.0)
        .center()
        .fill(t.text.alpha(0.07))
        .child(icon(glyph, 22.0).color(t.text_secondary.alpha(0.7)));
    if let Some(path) = ready_path(msg) {
        let caption = match &msg.kind {
            MessageKind::Image { caption, .. } | MessageKind::Video { caption, .. } => {
                caption.clone()
            }
            _ => None,
        };
        let base = LightboxState::for_message(msg, path.clone(), caption);
        tile = tile
            .role("button")
            .label(if video { "Play video" } else { "View photo" })
            .cursor(Cursor::Pointer)
            .hover(t.text.alpha(0.12))
            .on_press(move |s: &mut AppUiState| {
                if video {
                    open_external(s, &path);
                } else {
                    let mut state = base.clone();
                    if let Some(size) = crate::ui::media::displayed_dimensions(&state.path) {
                        state.natural = Some(size);
                    }
                    s.open_lightbox(state);
                }
            });
    } else {
        tile = tile.label(if video { "Video" } else { "Photo" });
    }
    tile
}

fn doc_row(t: &WhatsAppTheme, msg: &MessageItem) -> El {
    let (file_name, size) = match &msg.kind {
        MessageKind::Document {
            file_name, media, ..
        } => (file_name.clone(), media.size_bytes),
        _ => (String::new(), None),
    };
    let mut line = row()
        .key(format!("info-doc-{}", msg.id))
        .w_full()
        .py(6.0)
        .px(6.0)
        .gap(10.0)
        .radius(6.0)
        .center_y()
        .child(icon(&glyphs::FILE, 18.0).color(t.text_secondary))
        .child(
            text(file_name.clone())
                .font(BODY)
                .color(t.text)
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    if let Some(bytes) = size {
        line = line.child(
            text(format_file_size(bytes))
                .font(META)
                .color(t.text_secondary),
        );
    }
    if let Some(path) = ready_path(msg) {
        line = line
            .role("button")
            .label(format!("Open {file_name}"))
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .on_press(move |s: &mut AppUiState| open_external(s, &path));
    }
    line
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Owner,
    Admin,
    Member,
}

pub fn participant_role(group: &GroupInfo, p: &GroupParticipant) -> Role {
    if p.is_super_admin || group.owner.as_ref() == Some(&p.id) {
        Role::Owner
    } else if p.is_admin {
        Role::Admin
    } else {
        Role::Member
    }
}

fn participant_name(s: &AppUiState, p: &GroupParticipant) -> String {
    let name = p
        .name
        .clone()
        .filter(|n| !n.is_empty())
        .or_else(|| s.contacts.get(&p.id).map(ContactInfo::display_name))
        .unwrap_or_else(|| {
            let user = p.id.as_str().split('@').next().unwrap_or_default();
            if !user.is_empty() && user.bytes().all(|b| b.is_ascii_digit()) {
                format!("+{user}")
            } else {
                p.id.to_string()
            }
        });
    phone_display(&name)
}

pub fn sorted_participants<'a>(
    s: &AppUiState,
    group: &'a GroupInfo,
) -> Vec<(&'a GroupParticipant, Role, String)> {
    let mut list: Vec<_> = group
        .participants
        .iter()
        .map(|p| (p, participant_role(group, p), participant_name(s, p)))
        .collect();
    list.sort_by(|a, b| {
        a.1.cmp(&b.1)
            .then_with(|| a.2.starts_with('+').cmp(&b.2.starts_with('+')))
            .then_with(|| a.2.to_lowercase().cmp(&b.2.to_lowercase()))
    });
    list
}

fn participants(s: &AppUiState, t: &WhatsAppTheme, group: Option<&GroupInfo>) -> El {
    let k = &t.kit;
    let Some(group) = group else {
        return section(t, "group-info-loading").child(
            row()
                .w_full()
                .gap(10.0)
                .py(6.0)
                .center_y()
                .child(Spinner::new().size(16.0).build(k))
                .child(
                    text("Loading group info...")
                        .font(BODY)
                        .color(t.text_secondary),
                ),
        );
    };

    let n = group.participants.len();
    let mut header = row()
        .key("group-participants-header")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(format!("{n} participant{}", if n == 1 { "" } else { "s" }))
                .font(LABEL)
                .color(t.text_secondary)
                .grow(1.0),
        );
    if group_admin::can_add_participants(s, group) {
        let chat_id = group.id.clone();
        header = header.child(
            Button::new("Add participant")
                .variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut AppUiState| {
                    group_admin::open_add_participants(s, chat_id.clone());
                })
                .build(k)
                .key("group-add-participant"),
        );
    }
    let mut card = section(t, "info-participants").child(header);
    if group.admins_only {
        card = card.child(
            text("Only admins can send messages")
                .key("group-admins-only")
                .font(META)
                .color(t.text_secondary),
        );
    }
    for (p, role, name) in sorted_participants(s, group) {
        let initials = initials_of(&name);
        let avatar_path = s.contacts.get(&p.id).and_then(|c| c.avatar_path.as_deref());
        let chat_id = group.id.clone();
        let target = p.id.clone();
        let mut line = row()
            .key(format!("participant-{}", p.id))
            .role("button")
            .label(format!("Participant actions for {name}"))
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .w_full()
            .py(6.0)
            .px(6.0)
            .gap(12.0)
            .center_y()
            .radius(8.0)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState| {
                s.participant_menu = Some((chat_id.clone(), target.clone()));
            })
            .child(photo_avatar(
                s,
                t,
                p.id.as_str(),
                &initials,
                avatar_path,
                36.0,
                2.0,
            ))
            .child(
                text(name)
                    .font(BODY)
                    .color(t.text)
                    .truncate()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0),
            );
        let badge = match role {
            Role::Owner => Some(("Owner", BadgeVariant::Subtle)),
            Role::Admin => Some(("Admin", BadgeVariant::Subtle)),
            Role::Member => None,
        };
        if let Some((label, variant)) = badge {
            line = line.child(
                el().key(format!("badge-{}", p.id))
                    .child(Badge::new(label).variant(variant).build(k)),
            );
        }
        card = card.child(line);
    }
    card
}
