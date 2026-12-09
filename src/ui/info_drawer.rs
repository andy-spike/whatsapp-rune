//! Right-side Contact & Group Info drawer (owned by Wave 2C).
//!
//! Profile header, about / description, quick toggles (mute, pin, archive), shared media
//! scanned from the loaded timeline, and the group's participants (admins first).

use std::path::Path;

use rune::{Cursor, El, ScrollSpec, TextStyle, col, el, icon, row, text};
use rune_kit::{Badge, BadgeVariant, IconButton, IconButtonVariant, Spinner, Switch, glyphs};

use crate::domain::{
    ChatId, ChatKind, ContactInfo, GroupInfo, GroupParticipant, MUTED_FOREVER, MediaStatus,
    MessageItem, MessageKind, UserId,
};
use crate::theme::WhatsAppTheme;
use crate::ui::chat::identity_color;
use crate::ui::format::{format_date_divider, format_file_size, now_ts};
use crate::ui::menus::{set_archived, set_muted, set_pinned};
use crate::ui::settings::setting_row;
use crate::ui::state::{AppUiState, LightboxState};

pub const DRAWER_WIDTH: f32 = 320.0;
const SECTION_PX: f32 = 20.0;
const MEDIA_TILES: usize = 6;
const DOC_ROWS: usize = 3;

const TITLE: TextStyle = TextStyle::new(19.0, 600.0);
const HEADING: TextStyle = TextStyle::new(15.0, 600.0);
const BODY: TextStyle = TextStyle::new(13.5, 400.0);
const LABEL: TextStyle = TextStyle::new(12.5, 500.0);
const META: TextStyle = TextStyle::new(12.0, 400.0);

pub fn info_drawer_view(s: &AppUiState, t: &WhatsAppTheme) -> Option<El> {
    if !s.info_drawer_open {
        return None;
    }
    let chat_id = s.active_chat.as_ref()?;
    let summary = s.active_chat_summary();
    let is_group = summary.map_or(chat_id.as_str().ends_with("@g.us"), |c| {
        c.kind == ChatKind::Group
    });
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

    let about = if is_group {
        group.and_then(|g| g.description.clone())
    } else {
        contact.and_then(|c| c.about.clone())
    };
    if let Some(about) = about.filter(|a| !a.trim().is_empty()) {
        body = body.child(
            section(t, "info-about")
                .child(
                    text(if is_group { "Description" } else { "About" })
                        .font(LABEL)
                        .color(t.text_secondary),
                )
                .child(text(about).font(BODY).color(t.text).wrap().w_full()),
        );
    }

    if let Some(media) = shared_media(t, s.active_messages()) {
        body = body.child(media);
    }
    body = body.child(quick_actions(s, t, chat_id));
    if is_group {
        body = body.child(participants(s, t, group));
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
                    .on_press(close)
                    .build(&t.kit),
            ),
        )
        .child(text(title).font(HEADING).color(t.text));

    Some(
        row()
            .key("info-drawer")
            .role("complementary")
            .label(title)
            .w(DRAWER_WIDTH)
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
                    .child(body),
            ),
    )
}

fn close(s: &mut AppUiState) {
    s.info_drawer_open = false;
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

fn avatar(t: &WhatsAppTheme, id: &str, initials: &str, size: f32) -> El {
    let tint = identity_color(t, id);
    el().size(size, size)
        .radius(size / 2.0)
        .center()
        .fill(tint.alpha(0.22))
        .a11y_hidden()
        .child(
            text(initials.to_owned())
                .font(TextStyle::new(size * 0.38, 600.0))
                .color(tint),
        )
}

fn initials_of(title: &str) -> String {
    title
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

/// `+15551234567` from the contact, or from a phone-number JID.
pub fn phone_label(chat_id: &ChatId, contact: Option<&ContactInfo>) -> Option<String> {
    if let Some(phone) = contact.and_then(|c| c.phone.clone()) {
        return Some(format!("+{phone}"));
    }
    let (user, server) = chat_id.as_str().split_once('@')?;
    (server == "s.whatsapp.net" && !user.is_empty() && user.bytes().all(|b| b.is_ascii_digit()))
        .then(|| format!("+{user}"))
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
        .unwrap_or_else(|| chat_id.to_string());
    let initials = summary
        .map(|c| c.initials.clone())
        .filter(|i| !i.is_empty())
        .unwrap_or_else(|| initials_of(&title));

    let mut card = section(t, "info-profile")
        .items_center()
        .py(24.0)
        .child(avatar(t, chat_id.as_str(), &initials, 96.0))
        .child(el().h(4.0))
        .child(
            text(title)
                .key("info-title")
                .font(TITLE)
                .color(t.text)
                .wrap()
                .align(rune::Align::Center),
        );
    if is_group {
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
    } else {
        if let Some(phone) = phone_label(chat_id, contact) {
            card = card.child(
                text(phone)
                    .key("info-phone")
                    .font(BODY)
                    .color(t.text_secondary)
                    .selectable(true),
            );
        }
        if let Some(push) = contact.and_then(|c| c.push_name.clone())
            && contact
                .and_then(|c| c.name.as_ref())
                .is_some_and(|n| n != &push)
        {
            card = card.child(text(format!("~{push}")).font(META).color(t.text_secondary));
        }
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
            Switch::new(muted).on_toggle(move |s: &mut AppUiState| {
                set_muted(s, &a, if muted { None } else { Some(MUTED_FOREVER) })
            }),
        ))
        .child(setting_row(
            t,
            "info-pin",
            "Pin chat",
            None,
            Switch::new(pinned).on_toggle(move |s: &mut AppUiState| set_pinned(s, &b, !pinned)),
        ))
        .child(setting_row(
            t,
            "info-archive",
            "Archive chat",
            None,
            Switch::new(archived)
                .on_toggle(move |s: &mut AppUiState| set_archived(s, &c, !archived)),
        ))
}

// ---------------------------------------------------------------------------------------------
// Shared media
// ---------------------------------------------------------------------------------------------

fn open_path(path: &Path) {
    #[cfg(not(test))]
    let _ = open::that_detached(path);
    #[cfg(test)]
    let _ = path;
}

fn ready_path(msg: &MessageItem) -> Option<std::path::PathBuf> {
    let media = msg.kind.media()?;
    match media.status {
        MediaStatus::Ready => media.local_path.clone(),
        _ => None,
    }
}

fn shared_media(t: &WhatsAppTheme, messages: &[MessageItem]) -> Option<El> {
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
        let tile = ((DRAWER_WIDTH - 1.0 - 2.0 * SECTION_PX - 2.0 * gap) / 3.0).floor();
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
        let (chat_id, message_id) = (msg.chat_id.clone(), msg.id.clone());
        tile = tile
            .role("button")
            .label(if video { "Play video" } else { "View photo" })
            .cursor(Cursor::Pointer)
            .hover(t.text.alpha(0.12))
            .on_press(move |s: &mut AppUiState| {
                if video {
                    open_path(&path);
                } else {
                    s.lightbox = Some(LightboxState {
                        chat_id: chat_id.clone(),
                        message_id: message_id.clone(),
                        path: path.clone(),
                        caption: caption.clone(),
                    });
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
            .on_press(move |_s: &mut AppUiState| open_path(&path));
    }
    line
}

// ---------------------------------------------------------------------------------------------
// Participants
// ---------------------------------------------------------------------------------------------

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
    p.name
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
        })
}

/// Owner first, then admins, then everyone else; by name within each.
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
    let mut card = section(t, "info-participants").child(
        text(format!("{n} participant{}", if n == 1 { "" } else { "s" }))
            .font(LABEL)
            .color(t.text_secondary),
    );
    if group.admins_only {
        card = card.child(
            text("Only admins can send messages")
                .font(META)
                .color(t.text_secondary),
        );
    }
    for (p, role, name) in sorted_participants(s, group) {
        let initials = initials_of(&name);
        let mut line = row()
            .key(format!("participant-{}", p.id))
            .w_full()
            .py(6.0)
            .gap(12.0)
            .center_y()
            .child(avatar(t, p.id.as_str(), &initials, 36.0))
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
            Role::Owner => Some(("Owner", BadgeVariant::Success)),
            Role::Admin => Some(("Admin", BadgeVariant::Accent)),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::UiCommand;
    use crate::domain::{ChatSummary, MediaMeta, ReceiptState};
    use rune::{Cx, Env, Runtime};

    const DIRECT: &str = "15551234567@s.whatsapp.net";
    const GROUP: &str = "team@g.us";

    fn chat(id: &str, title: &str, kind: ChatKind) -> ChatSummary {
        ChatSummary {
            id: ChatId::new(id),
            kind,
            title: title.into(),
            avatar_path: None,
            initials: initials_of(title),
            last_message_preview: String::new(),
            last_message_ts: 1,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
        }
    }

    fn media_msg(id: &str, chat: &str, kind: MessageKind) -> MessageItem {
        MessageItem {
            id: crate::domain::MessageId::new(id),
            chat_id: ChatId::new(chat),
            sender_id: UserId::new(chat),
            sender_name: "Alice".into(),
            outgoing: false,
            timestamp: 1,
            kind,
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Read,
            edited: false,
            deleted: false,
            starred: false,
        }
    }

    fn direct_state() -> AppUiState {
        let mut s = AppUiState {
            chats: vec![chat(DIRECT, "Alice Smith", ChatKind::Direct)],
            active_chat: Some(ChatId::new(DIRECT)),
            info_drawer_open: true,
            ..AppUiState::default()
        };
        s.contacts.insert(
            UserId::new(DIRECT),
            ContactInfo {
                id: UserId::new(DIRECT),
                name: Some("Alice Smith".into()),
                push_name: None,
                phone: Some("15551234567".into()),
                about: Some("Busy building things".into()),
                avatar_path: None,
            },
        );
        let ready = MediaMeta {
            status: MediaStatus::Ready,
            local_path: Some("/tmp/photo.jpg".into()),
            ..MediaMeta::default()
        };
        s.messages.insert(
            ChatId::new(DIRECT),
            vec![
                media_msg(
                    "p1",
                    DIRECT,
                    MessageKind::Image {
                        media: ready,
                        caption: Some("Sunset".into()),
                    },
                ),
                media_msg(
                    "d1",
                    DIRECT,
                    MessageKind::Document {
                        media: MediaMeta {
                            size_bytes: Some(2_048),
                            ..MediaMeta::default()
                        },
                        file_name: "report.pdf".into(),
                        caption: None,
                    },
                ),
                media_msg("t1", DIRECT, MessageKind::Text("hi".into())),
            ],
        );
        s
    }

    fn group_state(with_info: bool) -> AppUiState {
        let mut s = AppUiState {
            chats: vec![chat(GROUP, "Team", ChatKind::Group)],
            active_chat: Some(ChatId::new(GROUP)),
            info_drawer_open: true,
            ..AppUiState::default()
        };
        if with_info {
            let p = |id: &str, name: &str, admin: bool, sup: bool| GroupParticipant {
                id: UserId::new(id),
                name: Some(name.into()),
                is_admin: admin,
                is_super_admin: sup,
            };
            s.group_info.insert(
                ChatId::new(GROUP),
                GroupInfo {
                    id: ChatId::new(GROUP),
                    subject: "Team".into(),
                    description: Some("Weekly planning".into()),
                    owner: Some(UserId::new("owner@s.whatsapp.net")),
                    created_at: Some(1_600_000_000),
                    participants: vec![
                        p("zed@s.whatsapp.net", "Zed", false, false),
                        p("amy@s.whatsapp.net", "Amy", false, false),
                        p("bob@s.whatsapp.net", "Bob", true, false),
                        p("owner@s.whatsapp.net", "Olga", true, true),
                    ],
                    admins_only: false,
                },
            );
        }
        s
    }

    fn view(s: &AppUiState, _cx: &mut Cx<AppUiState>) -> El {
        let t = WhatsAppTheme::new(true);
        row()
            .w_full()
            .h_full()
            .child(el().grow(1.0))
            .children(info_drawer_view(s, &t))
    }

    fn runtime(s: AppUiState) -> Runtime<AppUiState> {
        let mut rt = Runtime::new(s, view, (1000.0, 1600.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt
    }

    fn has_key(rt: &Runtime<AppUiState>, key: &str) -> bool {
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(key) && !e.exiting)
    }

    fn texts(rt: &Runtime<AppUiState>) -> Vec<String> {
        rt.elements().into_iter().filter_map(|e| e.text).collect()
    }

    fn click(rt: &mut Runtime<AppUiState>, key: &str) {
        rt.click(key);
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn hidden_when_closed_or_without_chat() {
        let mut s = direct_state();
        let t = WhatsAppTheme::new(false);
        s.info_drawer_open = false;
        assert!(info_drawer_view(&s, &t).is_none());
        s.info_drawer_open = true;
        s.active_chat = None;
        assert!(info_drawer_view(&s, &t).is_none());
    }

    #[test]
    fn renders_direct_contact_info_and_media() {
        let mut rt = runtime(direct_state());
        let all = texts(&rt);
        for expected in [
            "Contact info",
            "Alice Smith",
            "+15551234567",
            "About",
            "Busy building things",
            "report.pdf",
        ] {
            assert!(
                all.iter().any(|t| t == expected),
                "missing {expected:?}: {all:?}"
            );
        }
        assert!(has_key(&rt, "info-media-p1"));
        assert!(!has_key(&rt, "info-participants"));

        click(&mut rt, "info-media-p1");
        let lb = rt.state.lightbox.as_ref().expect("lightbox opened");
        assert_eq!(lb.caption.as_deref(), Some("Sunset"));
    }

    #[test]
    fn renders_group_participants_with_admins_first() {
        let rt = runtime(group_state(true));
        let all = texts(&rt);
        assert!(all.iter().any(|t| t == "Group info"));
        assert!(all.iter().any(|t| t == "Group · 4 participants"));
        assert!(all.iter().any(|t| t == "Weekly planning"));
        assert!(has_key(&rt, "badge-owner@s.whatsapp.net"));
        assert!(has_key(&rt, "badge-bob@s.whatsapp.net"));
        assert!(!has_key(&rt, "badge-amy@s.whatsapp.net"));
        assert!(all.iter().any(|t| t == "Owner"));
        assert!(all.iter().any(|t| t == "Admin"));

        let y = |key: &str| rt.find(&format!("participant-{key}")).expect(key).1;
        assert!(y("owner@s.whatsapp.net") < y("bob@s.whatsapp.net"));
        assert!(y("bob@s.whatsapp.net") < y("amy@s.whatsapp.net"));
        assert!(y("amy@s.whatsapp.net") < y("zed@s.whatsapp.net"));
    }

    #[test]
    fn group_without_info_shows_loading() {
        let rt = runtime(group_state(false));
        assert!(has_key(&rt, "group-info-loading"));
        assert!(texts(&rt).iter().any(|t| t == "Loading group info..."));
    }

    #[test]
    fn toggles_dispatch_commands() {
        let mut rt = runtime(direct_state());
        let id = ChatId::new(DIRECT);
        click(&mut rt, "info-mute/control");
        click(&mut rt, "info-pin/control");
        assert_eq!(
            rt.state.dispatched_commands,
            vec![
                UiCommand::SetMuted {
                    chat: id.clone(),
                    until: Some(MUTED_FOREVER)
                },
                UiCommand::SetPinned {
                    chat: id.clone(),
                    pinned: true
                },
            ]
        );
        assert!(rt.state.chats[0].pinned);
        click(&mut rt, "info-mute/control");
        assert_eq!(
            rt.state.dispatched_commands.last(),
            Some(&UiCommand::SetMuted {
                chat: id.clone(),
                until: None
            })
        );
        click(&mut rt, "info-archive/control");
        assert_eq!(
            rt.state.dispatched_commands.last(),
            Some(&UiCommand::SetArchived {
                chat: id,
                archived: true
            })
        );
    }

    #[test]
    fn close_button_hides_drawer() {
        let mut rt = runtime(direct_state());
        click(&mut rt, "info-close");
        assert!(!rt.state.info_drawer_open);
        assert!(!has_key(&rt, "info-drawer"));
    }

    #[test]
    fn phone_label_falls_back_to_jid() {
        assert_eq!(
            phone_label(&ChatId::new("4915112345@s.whatsapp.net"), None).as_deref(),
            Some("+4915112345")
        );
        assert_eq!(phone_label(&ChatId::new("abc@lid"), None), None);
    }
}
