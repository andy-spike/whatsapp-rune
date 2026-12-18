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
use crate::ui::format::{
    IMAGE_ICON, PAUSE_ICON, PLAY_ICON, VIDEO_ICON, format_duration, now_ts,
};
use crate::ui::state::{
    AppUiState, DisclosureEvent, StatusPostDialogState, StatusPostTab, StatusViewerPlayback,
    StatusViewerState,
};
use crate::ui::typo;
use crate::ui::widgets::{initials_of, open_external, photo_avatar};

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

pub fn open_post_status(s: &mut AppUiState) {
    let mut input = TextEdit::new("");
    input.focused = true;
    s.status.status_post_dialog.open(StatusPostDialogState {
        tab: StatusPostTab::Text,
        text_input: input,
        background_argb: STATUS_COLORS[0],
        font: 0,
        media_path: None,
        caption_input: TextEdit::default(),
    });
}

pub fn close_post_status(s: &mut AppUiState) {
    s.status.status_post_dialog.close();
}

pub fn submit_post_status(s: &mut AppUiState) {
    let Some(dialog) = s.status.status_post_dialog.take() else {
        return;
    };
    match dialog.tab {
        StatusPostTab::Text => {
            let text = dialog.text_input.text.trim().to_owned();
            if text.is_empty() {
                s.status.status_post_dialog.open(dialog);
                s.push_toast("Write something for your status", true);
                return;
            }
            s.dispatch(UiCommand::PostTextStatus {
                text,
                background_argb: dialog.background_argb,
                font: dialog.font,
            });
        }
        StatusPostTab::Media => {
            let Some(path) = dialog.media_path.clone() else {
                s.status.status_post_dialog.open(dialog);
                s.push_toast("Choose a photo or video", true);
                return;
            };
            let caption = dialog.caption_input.text.trim();
            let caption = (!caption.is_empty()).then(|| caption.to_owned());
            s.dispatch(UiCommand::PostMediaStatus { path, caption });
        }
    }
}

pub fn open_status_viewer(s: &mut AppUiState, author: UserId) {
    let Some(group) = s.status.statuses.iter().find(|group| group.author == author) else {
        return;
    };
    if group.items.is_empty() {
        return;
    }
    let item_index = group
        .items
        .iter()
        .position(|item| !item.viewed)
        .unwrap_or(0);
    s.status.status_viewer.open(StatusViewerState {
        author,
        item_index,
        playback: StatusViewerPlayback::Playing,
        reply_input: TextEdit::default(),
    });
    s.reset_status_viewer_timing();
    mark_current_viewed(s);
    s.ensure_status_media_download();
}

pub fn open_own_status(s: &mut AppUiState) {
    if let Some(author) = s.status.statuses
        .iter()
        .find(|group| group.is_own)
        .map(|group| group.author.clone())
    {
        open_status_viewer(s, author);
    } else {
        open_post_status(s);
    }
}

pub fn close_viewer(s: &mut AppUiState) {
    s.status.status_viewer.close();
    s.reset_status_viewer_timing();
}

pub fn viewer_key_nav(s: &mut AppUiState, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    let mods = ev.mods;
    if mods.cmd || mods.ctrl || mods.alt {
        return false;
    }
    match ev.key {
        Key::Left => {
            viewer_prev(s);
            true
        }
        Key::Right => {
            viewer_next(s);
            true
        }
        Key::Escape => {
            close_viewer(s);
            true
        }
        _ => false,
    }
}

fn mark_current_viewed(s: &mut AppUiState) {
    let Some((author, index, id, outgoing, viewed)) =
        s.status.status_viewer.as_ref().and_then(|viewer| {
            let group = s.status.statuses.iter().find(|group| group.author == viewer.author)?;
            let item = group.items.get(viewer.item_index)?;
            Some((
                viewer.author.clone(),
                viewer.item_index,
                item.id.clone(),
                item.outgoing,
                item.viewed,
            ))
        })
    else {
        return;
    };
    if viewed {
        return;
    }
    if let Some(group) = s.status.statuses.iter_mut().find(|group| group.author == author) {
        if let Some(item) = group.items.get_mut(index) {
            item.viewed = true;
        }
        if !group.is_own {
            group.unviewed_count = group.items.iter().filter(|item| !item.viewed).count();
        }
    }
    if !outgoing {
        s.dispatch(UiCommand::MarkStatusViewed { id, author });
    }
}

pub fn viewer_next(s: &mut AppUiState) {
    let Some((author, index)) = s.status.status_viewer
        .as_ref()
        .map(|viewer| (viewer.author.clone(), viewer.item_index))
    else {
        return;
    };
    let Some(position) = s.status.statuses.iter().position(|group| group.author == author) else {
        close_viewer(s);
        return;
    };
    if index + 1 < s.status.statuses[position].items.len() {
        if let Some(viewer) = s.status.status_viewer.state_mut() {
            viewer.item_index = index + 1;
            viewer.reply_input = TextEdit::default();
        }
        s.reset_status_viewer_timing();
        mark_current_viewed(s);
        s.ensure_status_media_download();
        return;
    }
    if let Some(next) = s.status.statuses.get(position + 1) {
        let next_author = next.author.clone();
        let next_index = next
            .items
            .iter()
            .position(|item| !item.viewed)
            .unwrap_or(0);
        if let Some(viewer) = s.status.status_viewer.state_mut() {
            viewer.author = next_author;
            viewer.item_index = next_index;
            viewer.reply_input = TextEdit::default();
        }
        s.reset_status_viewer_timing();
        mark_current_viewed(s);
        s.ensure_status_media_download();
    } else {
        close_viewer(s);
    }
}

pub fn viewer_prev(s: &mut AppUiState) {
    let Some((author, index)) = s.status.status_viewer
        .as_ref()
        .map(|viewer| (viewer.author.clone(), viewer.item_index))
    else {
        return;
    };
    if index > 0 {
        if let Some(viewer) = s.status.status_viewer.state_mut() {
            viewer.item_index = index - 1;
            viewer.reply_input = TextEdit::default();
        }
        s.reset_status_viewer_timing();
        mark_current_viewed(s);
        s.ensure_status_media_download();
        return;
    }
    let Some(position) = s.status.statuses.iter().position(|group| group.author == author) else {
        close_viewer(s);
        return;
    };
    if position > 0 {
        let previous = &s.status.statuses[position - 1];
        if let Some(last) = previous.items.len().checked_sub(1) {
            let previous_author = previous.author.clone();
            if let Some(viewer) = s.status.status_viewer.state_mut() {
                viewer.author = previous_author;
                viewer.item_index = last;
                viewer.reply_input = TextEdit::default();
            }
            s.reset_status_viewer_timing();
            mark_current_viewed(s);
            s.ensure_status_media_download();
        }
    }
}

pub fn toggle_viewer_pause(s: &mut AppUiState) {
    if let Some(viewer) = s.status.status_viewer.state_mut() {
        viewer.playback = viewer.playback.toggle();
        s.status.status_viewer_last_tick.clear();
    }
}

fn current_target(s: &AppUiState) -> Option<(UserId, MessageId)> {
    s.current_status()
        .map(|(group, item)| (group.author.clone(), item.id.clone()))
}

pub fn submit_status_reply(s: &mut AppUiState) {
    let Some((author, id)) = current_target(s) else {
        return;
    };
    let Some(viewer) = s.status.status_viewer.as_ref() else {
        return;
    };
    let text = viewer.reply_input.text.trim().to_owned();
    if text.is_empty() {
        s.push_toast("Write a reply first", true);
        return;
    }
    s.dispatch(UiCommand::ReplyToStatus { id, author, text });
    if let Some(viewer) = s.status.status_viewer.state_mut() {
        viewer.reply_input = TextEdit::default();
    }
}

fn react_to_current(s: &mut AppUiState, emoji: &str) {
    let Some((author, id)) = current_target(s) else {
        return;
    };
    s.dispatch(UiCommand::ReactToStatus {
        id,
        author,
        emoji: emoji.to_owned(),
    });
}

fn toggle_current_muted(s: &mut AppUiState) {
    let Some((author, muted)) = s
        .current_status()
        .map(|(group, _)| (group.author.clone(), group.muted))
    else {
        return;
    };
    s.dispatch(UiCommand::SetStatusMuted {
        user: author.clone(),
        muted: !muted,
    });
    if let Some(group) = s.status.statuses.iter_mut().find(|group| group.author == author) {
        group.muted = !muted;
    }
}

fn delete_current_status(s: &mut AppUiState) {
    let Some((group, item)) = s.current_status() else {
        return;
    };
    if !group.is_own && !item.outgoing {
        return;
    }
    let id = item.id.clone();
    s.dispatch(UiCommand::DeleteOwnStatus { id });
}

pub fn retry_status_media(s: &mut AppUiState, id: MessageId) {
    if let Some(item) = s.status.statuses
        .iter_mut()
        .flat_map(|group| group.items.iter_mut())
        .find(|item| item.id == id)
        && let Some(media) = item.content.media_mut()
    {
        media.status = MediaStatus::Downloading(0.0);
    }
    s.dispatch(UiCommand::DownloadStatusMedia { id });
}

fn glass_button(
    key: impl rune::IntoMemoKey,
    label: impl Into<String>,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    let label = label.into();
    el().key(key)
        .px(10.0)
        .py(6.0)
        .radius(8.0)
        .fill(Color::WHITE.alpha(0.14))
        .role("button")
        .label(label.clone())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(Color::WHITE.alpha(0.22))
        .press(Color::WHITE.alpha(0.3))
        .on_press(on_press)
        .child(text(label).font(typo::CAPTION_STRONG).color(Color::WHITE))
}

fn glass_icon_button(
    key: impl rune::IntoMemoKey,
    glyph: &'static Icon,
    label: impl Into<String>,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    el().key(key)
        .size(32.0, 32.0)
        .radius(16.0)
        .center()
        .fill(Color::WHITE.alpha(0.14))
        .role("button")
        .label(label.into())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(Color::WHITE.alpha(0.22))
        .press(Color::WHITE.alpha(0.3))
        .on_press(on_press)
        .child(icon(glyph, 17.0).color(Color::WHITE))
}

#[allow(clippy::too_many_arguments)]
fn status_ring_avatar(
    s: &AppUiState,
    t: &WhatsAppTheme,
    author: &str,
    name: &str,
    avatar_path: Option<&Path>,
    unviewed: bool,
    muted: bool,
    scale: f32,
) -> El {
    let avatar = photo_avatar(
        s,
        t,
        author,
        &initials_of(name),
        avatar_path,
        40.0,
        scale,
    );
    let ring = if unviewed && !muted {
        t.accent
    } else if muted {
        t.text_secondary.alpha(0.28)
    } else {
        t.text_secondary.alpha(0.45)
    };
    let ring_el = el()
        .size(54.0, 54.0)
        .radius(27.0)
        .center()
        .border(2.5, ring);
    let ring_el = if unviewed && !muted {
        ring_el.border_dash(4.4, 2.4)
    } else {
        ring_el
    };
    ring_el.child(
        el().size(46.0, 46.0)
            .radius(23.0)
            .center()
            .fill(t.sidebar)
            .child(avatar),
    )
}

fn own_identity(s: &AppUiState) -> (String, String, Option<std::path::PathBuf>) {
    let id = s.session.own_user_id
        .as_ref()
        .map(|user| user.0.clone())
        .unwrap_or_else(|| "own-status".to_owned());
    let name = s.profile.own_profile
        .as_ref()
        .map(|profile| profile.push_name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .or_else(|| {
            s.session.own_user_id
                .as_ref()
                .and_then(|user| s.contacts.items.get(user))
                .map(|contact| contact.display_name())
        })
        .unwrap_or_else(|| "You".to_owned());
    let avatar = s.profile.own_profile
        .as_ref()
        .and_then(|profile| profile.avatar_path.clone())
        .or_else(|| {
            s.session.own_user_id
                .as_ref()
                .and_then(|user| s.contacts.items.get(user))
                .and_then(|contact| contact.avatar_path.clone())
        });
    (id, name, avatar)
}

fn own_status_row(
    s: &AppUiState,
    t: &WhatsAppTheme,
    own: Option<&StatusAuthorGroup>,
    scale: f32,
    now: i64,
) -> El {
    let (id, fallback_name, fallback_avatar) = own_identity(s);
    let name = own
        .map(|group| group.author_name.clone())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(fallback_name);
    let avatar = own
        .and_then(|group| group.avatar_path.clone())
        .or(fallback_avatar);
    let detail = match own {
        Some(group) => format!(
            "{} · {}",
            updates_label(group.items.len()),
            relative_time(group.latest_timestamp, now)
        ),
        None => "Tap to add a status update".to_owned(),
    };
    let row_el = row()
        .key("status-own")
        .w_full()
        .px(10.0)
        .py(7.0)
        .gap(12.0)
        .center_y()
        .radius(12.0)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .role("button")
        .label(format!("My status. {detail}"))
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(Cursor::Pointer)
        .on_press(open_own_status)
        .child(status_ring_avatar(
            s,
            t,
            &id,
            &name,
            avatar.as_deref(),
            own.is_some(),
            false,
            scale,
        ))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text("My status")
                        .font(typo::ROW_TITLE)
                        .color(t.text)
                        .truncate(),
                )
                .child(
                    text(detail)
                        .font(typo::CAPTION)
                        .color(t.text_secondary)
                        .truncate(),
                ),
        );
    if own.is_some() {
        row_el.child(
            el().size(34.0, 34.0)
                .radius(17.0)
                .center()
                .fill(t.accent)
                .role("button")
                .label("Add to my status")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut AppUiState| open_post_status(s))
                .child(icon(&ADD_ICON, 18.0).color(t.on_accent)),
        )
    } else {
        row_el
    }
}

fn section_header(label: &str, key: &str, t: &WhatsAppTheme) -> El {
    el().key(key)
        .w_full()
        .px(12.0)
        .pt(10.0)
        .pb(4.0)
        .child(text(label.to_owned()).font(typo::SECTION).color(t.text_secondary))
}

fn author_row(
    s: &AppUiState,
    t: &WhatsAppTheme,
    group: &StatusAuthorGroup,
    scale: f32,
    now: i64,
    muted_section: bool,
) -> El {
    let unviewed = group.unviewed_count > 0 && !group.muted;
    let detail = if muted_section {
        format!("Muted · {}", updates_label(group.items.len()))
    } else {
        format!(
            "{} · {}",
            updates_label(group.items.len()),
            relative_time(group.latest_timestamp, now)
        )
    };
    let author = group.author.clone();
    let mut main = row()
        .key(format!("status-row-{}", group.author))
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .px(10.0)
        .py(7.0)
        .gap(12.0)
        .center_y()
        .radius(12.0)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .role("button")
        .label(format!("{} status, {detail}", group.author_name))
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut AppUiState| open_status_viewer(s, author.clone()))
        .child(status_ring_avatar(
            s,
            t,
            group.author.as_str(),
            &group.author_name,
            group.avatar_path.as_deref(),
            unviewed,
            group.muted,
            scale,
        ))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(group.author_name.clone())
                        .font(if unviewed {
                            typo::ROW_TITLE_UNREAD
                        } else {
                            typo::ROW_TITLE
                        })
                        .color(t.text)
                        .truncate(),
                )
                .child(
                    text(detail)
                        .font(typo::CAPTION)
                        .color(if unviewed { t.accent } else { t.text_secondary })
                        .truncate(),
                ),
        );
    if unviewed {
        main = main.child(
            el().h(20.0)
                .min_w(20.0)
                .px(6.0)
                .radius(10.0)
                .center()
                .fill(t.accent)
                .child(
                    text(group.unviewed_count.to_string())
                        .font(typo::META_STRONG)
                        .color(t.on_accent),
                ),
        );
    }
    if muted_section {
        let unmute_user = group.author.clone();
        row()
            .key(format!("status-muted-row-{}", group.author))
            .w_full()
            .gap(4.0)
            .center_y()
            .child(el().grow(1.0).shrink().min_w(0.0).child(main))
            .child(
                Button::new("Unmute")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppUiState| {
                        s.dispatch(UiCommand::SetStatusMuted {
                            user: unmute_user.clone(),
                            muted: false,
                        });
                    })
                    .build(&t.kit)
                    .key(format!("status-unmute-{}", group.author)),
            )
    } else {
        main
    }
}

pub fn status_sidebar_view(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
    let scale = cx.env().scale;
    let now = now_ts();
    let k = &t.kit;
    let new_button = Button::new("+ New status")
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut AppUiState| open_post_status(s))
        .build(k)
        .key("status-new");
    let refresh = IconButton::new(&REFRESH_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label("Refresh statuses")
        .help("Refresh statuses")
        .on_press(|s: &mut AppUiState| s.dispatch(UiCommand::LoadStatuses))
        .build(k)
        .key("status-refresh");
    let header = row()
        .key("status-header")
        .w_full()
        .h(56.0)
        .pl(16.0)
        .pr(8.0)
        .gap(4.0)
        .center_y()
        .child(text("Status").font(typo::TITLE).color(t.text))
        .child(el().grow(1.0))
        .child(new_button)
        .child(refresh);

    let mut list = col().key("status-list").w_full().gap(1.0).py(4.0);
    let own = s.status.statuses.iter().find(|group| group.is_own);
    list = list.child(own_status_row(s, t, own, scale, now));

    let recent: Vec<&StatusAuthorGroup> = s.status.statuses
        .iter()
        .filter(|group| !group.is_own && !group.muted && group.unviewed_count > 0)
        .collect();
    if !recent.is_empty() {
        list = list.child(section_header("Recent", "status-section-recent", t));
        for group in recent {
            list = list.child(author_row(s, t, group, scale, now, false));
        }
    }
    let viewed: Vec<&StatusAuthorGroup> = s.status.statuses
        .iter()
        .filter(|group| !group.is_own && !group.muted && group.unviewed_count == 0)
        .collect();
    if !viewed.is_empty() {
        list = list.child(section_header("Viewed", "status-section-viewed", t));
        for group in viewed {
            list = list.child(author_row(s, t, group, scale, now, false));
        }
    }
    let muted: Vec<&StatusAuthorGroup> = s.status.statuses
        .iter()
        .filter(|group| !group.is_own && group.muted)
        .collect();
    if !muted.is_empty() {
        let mut toggle = row()
            .key("status-muted-toggle")
            .w_full()
            .px(12.0)
            .pt(10.0)
            .pb(4.0)
            .gap(6.0)
            .center_y()
            .role("button")
            .label("Muted statuses")
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(|s: &mut AppUiState| {
                let _ = s.status.muted_expanded.step(DisclosureEvent::Toggle);
            })
            .child(
                icon(
                    if s.status.muted_expanded.is_expanded() {
                        &glyphs::CHEVRON_DOWN
                    } else {
                        &glyphs::CHEVRON_RIGHT
                    },
                    12.0,
                )
                .color(t.text_secondary),
            )
            .child(
                text("Muted")
                    .font(typo::SECTION)
                    .color(t.text_secondary),
            )
            .child(
                text(muted.len().to_string())
                    .font(typo::META)
                    .color(t.text_secondary),
            );
        if s.status.muted_expanded.is_expanded() {
            for group in muted {
                list = list.child(author_row(s, t, group, scale, now, true));
            }
        } else {
            toggle = toggle.child(el().grow(1.0));
        }
        list = list.child(toggle);
    }
    if !s.status.load.is_loaded() && s.status.statuses.is_empty() {
        list = list.child(
            col()
                .key("status-loading")
                .w_full()
                .py(36.0)
                .gap(6.0)
                .center()
                .child(Spinner::new().size(20.0).build(k))
                .child(
                    text("Loading statuses…")
                        .font(typo::UI)
                        .color(t.text_secondary),
                ),
        );
    } else if s.status.statuses.is_empty() {
        list = list.child(
            col()
                .key("status-sidebar-empty")
                .w_full()
                .px(16.0)
                .py(30.0)
                .gap(6.0)
                .center()
                .child(
                    text("No status updates")
                        .font(typo::UI_STRONG)
                        .color(t.text),
                )
                .child(
                    text("Status updates from your contacts appear here for 24 hours.")
                        .font(typo::CAPTION)
                        .color(t.text_secondary)
                        .align(rune::Align::Center)
                        .wrap(),
                ),
        );
    }

    col()
        .key("status-sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.sidebar)
        .child(header)
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(
            col()
                .key("status-list-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list)
                .scroll_bar(k),
        )
}

pub fn status_center_view(_s: &AppUiState, t: &WhatsAppTheme) -> El {
    col()
        .key("status-center")
        .w_full()
        .h_full()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .min_h(0.0)
        .fill(t.chat_bg)
        .center()
        .gap(14.0)
        .padding(32.0)
        .child(
            el().size(88.0, 88.0)
                .radius(44.0)
                .center()
                .fill(t.accent.alpha(0.12))
                .child(icon(&STATUS_GLYPH, 40.0).color(t.accent)),
        )
        .child(
            text("Status updates")
                .font(typo::DISPLAY)
                .color(t.text),
        )
        .child(
            text("Click on a contact to view their status updates")
                .font(typo::UI)
                .color(t.text_secondary)
                .align(rune::Align::Center)
                .wrap()
                .max_w(420.0),
        )
        .child(
            Button::new("Post a text or photo status")
                .variant(ButtonVariant::Submit)
                .on_press(|s: &mut AppUiState| open_post_status(s))
                .build(&t.kit)
                .key("status-center-post"),
        )
}

fn status_body(
    s: &AppUiState,
    t: &WhatsAppTheme,
    item: &StatusItem,
    body_w: f32,
    body_h: f32,
    scale: f32,
) -> El {
    match &item.content {
        StatusContent::Text {
            text: body,
            background_argb,
            font,
        } => col()
            .key("status-text-body")
            .w_full()
            .h(body_h)
            .radius(18.0)
            .clip_rounded(18.0)
            .fill(argb_color(*background_argb))
            .center()
            .padding(28.0)
            .child(
                text(body.clone())
                    .font(status_text_style(*font))
                    .color(Color::WHITE)
                    .align(rune::Align::Center)
                    .wrap_anywhere()
                    .max_w((body_w - 64.0).max(180.0)),
            ),
        StatusContent::Image { media, .. } => {
            status_image_body(s, t, &item.id, media, body_w, body_h, scale)
        }
        StatusContent::Video {
            media,
            duration_secs,
            ..
        } => status_video_body(
            s,
            t,
            &item.id,
            media,
            *duration_secs,
            body_w,
            body_h,
            scale,
        ),
    }
}

fn ready_media_path(s: &AppUiState, media: &MediaMeta) -> Option<std::path::PathBuf> {
    if media.status != MediaStatus::Ready {
        return None;
    }
    let path = media.local_path.as_ref()?;
    (s.runtime.image_cache.is_some() || s.runtime.bridge.is_none() || path.is_file()).then(|| path.clone())
}

fn status_image_body(
    s: &AppUiState,
    t: &WhatsAppTheme,
    id: &MessageId,
    media: &MediaMeta,
    body_w: f32,
    body_h: f32,
    scale: f32,
) -> El {
    let mut frame = el()
        .key("status-image")
        .w_full()
        .h(body_h)
        .radius(18.0)
        .clip_rounded(18.0)
        .fill(Color::BLACK.alpha(0.35))
        .center();
    let ready = ready_media_path(s, media);
    let image = ready
        .as_ref()
        .and_then(|path| crate::ui::media::load_image_scaled(s, path, body_w, scale))
        .filter(|image| image.error().is_none());
    if let Some(image) = image {
        frame = frame.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(image.pixels(), SurfaceFit::Fill),
        );
    } else if ready.is_none() {
        let retry_id = id.clone();
        let status = media.status.clone();
        frame = match status {
            MediaStatus::Failed(_) => frame
                .gap(10.0)
                .child(icon(&IMAGE_ICON, 38.0).color(Color::WHITE.alpha(0.6)))
                .child(
                    text("Couldn't load this photo")
                        .font(typo::UI)
                        .color(Color::WHITE.alpha(0.8)),
                )
                .child(glass_button("status-download", "Retry download", move |s| {
                    retry_status_media(s, retry_id.clone());
                })),
            _ => frame
                .gap(10.0)
                .child(Spinner::new().size(22.0).color(Color::WHITE).build(&t.kit))
                .child(
                    text("Downloading photo…")
                        .font(typo::UI)
                        .color(Color::WHITE.alpha(0.8)),
                )
                .child(glass_button("status-download", "Download photo", move |s| {
                    retry_status_media(s, retry_id.clone());
                })),
        };
    } else {
        frame = frame.child(icon(&IMAGE_ICON, 38.0).color(Color::WHITE.alpha(0.6)));
    }
    frame
}

#[allow(clippy::too_many_arguments)]
fn status_video_body(
    s: &AppUiState,
    _t: &WhatsAppTheme,
    id: &MessageId,
    media: &MediaMeta,
    duration_secs: Option<u32>,
    body_w: f32,
    body_h: f32,
    scale: f32,
) -> El {
    let mut frame = el()
        .key("status-video")
        .w_full()
        .h(body_h)
        .radius(18.0)
        .clip_rounded(18.0)
        .fill(Color::BLACK.alpha(0.55))
        .center();
    let poster = media
        .thumbnail_path
        .as_ref()
        .or(media.local_path.as_ref())
        .and_then(|path| {
            if media.thumbnail_path.as_ref() == Some(path) || path.is_file() || s.runtime.image_cache.is_some() {
                crate::ui::media::load_image_scaled(s, path, body_w, scale)
            } else {
                None
            }
        })
        .filter(|image| image.error().is_none());
    if let Some(image) = poster {
        frame = frame.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(image.pixels(), SurfaceFit::Fill),
        );
    } else {
        frame = frame.child(icon(&VIDEO_ICON, 42.0).color(Color::WHITE.alpha(0.55)));
    }
    frame = frame.child(
        el().size(54.0, 54.0)
            .radius(27.0)
            .center()
            .fill(Color::BLACK.alpha(0.45))
            .child(icon(&PLAY_ICON, 24.0).color(Color::WHITE)),
    );
    if let Some(secs) = duration_secs.filter(|secs| *secs > 0) {
        frame = frame.child(
            el().key("status-video-duration")
                .pin(None, None, Some(10.0), Some(10.0))
                .px(8.0)
                .py(3.0)
                .radius(6.0)
                .fill(Color::BLACK.alpha(0.55))
                .child(
                    text(format_duration(secs))
                        .font(typo::META_STRONG)
                        .color(Color::WHITE),
                ),
        );
    }
    let ready = ready_media_path(s, media);
    if let Some(path) = ready {
        frame = frame.child(
            el().pin(None, Some(10.0), Some(10.0), None).child(glass_button(
                "status-open-external",
                "Open externally",
                move |s: &mut AppUiState| open_external(s, &path),
            )),
        );
    } else if matches!(media.status, MediaStatus::Failed(_)) {
        let retry_id = id.clone();
        frame = frame.child(
            el().pin(None, None, Some(10.0), None).child(glass_button(
                "status-download",
                "Retry download",
                move |s: &mut AppUiState| retry_status_media(s, retry_id.clone()),
            )),
        );
    } else {
        let retry_id = id.clone();
        frame = frame.child(
            el().pin(None, Some(10.0), Some(10.0), None).child(glass_button(
                "status-download",
                "Download video",
                move |s: &mut AppUiState| retry_status_media(s, retry_id.clone()),
            )),
        );
    }
    frame
}

pub fn status_viewer_overlay(
    s: &AppUiState,
    t: &WhatsAppTheme,
    cx: &mut Cx<AppUiState>,
    layer: &mut Vec<El>,
) {
    let Some(viewer) = s.status.status_viewer.as_ref() else {
        return;
    };
    let Some(group) = s.status.statuses.iter().find(|group| group.author == viewer.author) else {
        return;
    };
    let Some(item) = group.items.get(viewer.item_index) else {
        return;
    };
    let scale = cx.env().scale;
    let (win_w, win_h) = cx.window_size();
    let panel_w = (win_w - 48.0).clamp(320.0, 460.0);
    let panel_h = (win_h - 36.0).clamp(440.0, 760.0);
    let body_w = (panel_w - 36.0).max(240.0);
    let body_h = (panel_h - 260.0).clamp(200.0, 540.0);
    let now = now_ts();
    let total = group.items.len();
    let mut bars = row().key("status-progress").w_full().gap(4.0);
    for index in 0..total {
        let fraction = if index < viewer.item_index {
            1.0
        } else if index == viewer.item_index {
            s.status.status_viewer_progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let mut track = row()
            .grow(1.0)
            .h(3.0)
            .radius(1.5)
            .clip_rounded(1.5)
            .fill(Color::WHITE.alpha(0.28));
        if fraction > 0.0 {
            track = track.child(
                el().h_full()
                    .w_frac(fraction)
                    .fill(Color::WHITE),
            );
        }
        bars = bars.child(track);
    }
    let header = row()
        .key("status-viewer-header")
        .w_full()
        .gap(10.0)
        .center_y()
        .child(photo_avatar(
            s,
            t,
            group.author.as_str(),
            &initials_of(&group.author_name),
            group.avatar_path.as_deref(),
            34.0,
            scale,
        ))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(group.author_name.clone())
                        .font(typo::ROW_TITLE)
                        .color(Color::WHITE)
                        .truncate(),
                )
                .child(
                    text(relative_time(item.timestamp, now))
                        .font(typo::CAPTION)
                        .color(Color::WHITE.alpha(0.72)),
                ),
        );
    let header = if group.is_own {
        header.child(glass_button("status-delete", "Delete", |s| {
            delete_current_status(s)
        }))
    } else {
        let label = if group.muted { "Unmute" } else { "Mute" };
        header.child(glass_button(
            "status-mute-toggle",
            label,
            |s: &mut AppUiState| toggle_current_muted(s),
        ))
    };
    let header = header
        .child(glass_icon_button(
            "status-pause-toggle",
            if viewer.playback.is_paused() {
                &PLAY_ICON
            } else {
                &PAUSE_ICON
            },
            if viewer.playback.is_paused() { "Play" } else { "Pause" },
            |s: &mut AppUiState| toggle_viewer_pause(s),
        ))
        .child(glass_icon_button(
            "status-close",
            &glyphs::CLOSE,
            "Close status",
            |s: &mut AppUiState| close_viewer(s),
        ));

    let body = status_body(s, t, item, body_w, body_h, scale);
    let prev_button = glass_icon_button(
        "status-prev",
        &glyphs::CHEVRON_LEFT,
        "Previous status",
        |s: &mut AppUiState| viewer_prev(s),
    );
    let next_button = glass_icon_button(
        "status-next",
        &glyphs::CHEVRON_RIGHT,
        "Next status",
        |s: &mut AppUiState| viewer_next(s),
    );
    let stage = el()
        .key("status-viewer-stage")
        .w_full()
        .h(body_h)
        .child(body)
        .child(el().absolute(8.0, (body_h - 32.0) / 2.0).child(prev_button))
        .child(
            el().absolute(body_w - 40.0, (body_h - 32.0) / 2.0)
                .child(next_button),
        );

    let mut content = col()
        .key("status-viewer-content")
        .w_full()
        .gap(10.0)
        .child(bars)
        .child(header)
        .child(stage);
    if let Some(caption) = item.content.caption() {
        content = content.child(
            row()
                .key("status-caption")
                .w_full()
                .px(14.0)
                .py(9.0)
                .radius(12.0)
                .fill(Color::WHITE.alpha(0.12))
                .child(
                    text(caption.to_owned())
                        .font(typo::BODY)
                        .color(Color::WHITE)
                        .wrap()
                        .w_full(),
                ),
        );
    }
    if !group.is_own {
        let mut reactions = row().key("status-reactions").w_full().gap(6.0).center();
        for (index, emoji) in STATUS_REACTIONS.iter().enumerate() {
            let emoji_copy = emoji.to_string();
            reactions = reactions.child(
                el().key(format!("status-react-{index}"))
                    .size(34.0, 34.0)
                    .radius(17.0)
                    .center()
                    .fill(Color::WHITE.alpha(0.12))
                    .role("button")
                    .label(format!("React with {emoji}"))
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .hover(Color::WHITE.alpha(0.2))
                    .press(Color::WHITE.alpha(0.28))
                    .on_press(move |s: &mut AppUiState| {
                        react_to_current(s, &emoji_copy);
                    })
                    .child(text((*emoji).to_owned()).font(typo::EMOJI_LARGE).color(Color::WHITE)),
            );
        }
        let reply_input = TextInput::new(&viewer.reply_input)
            .placeholder("Reply…")
            .label("Reply to status")
            .plain()
            .width(None)
            .on_edit_opt(|s: &mut AppUiState| {
                s.status.status_viewer.as_mut().map(|viewer| &mut viewer.reply_input)
            })
            .on_submit(|s: &mut AppUiState, _tx| submit_status_reply(s))
            .build(&t.kit)
            .key("status-reply-input");
        let reply_row = row()
            .key("status-reply")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(el().grow(1.0).shrink().min_w(0.0).child(reply_input))
            .child(
                Button::new("Send")
                    .variant(ButtonVariant::Submit)
                    .on_press(|s: &mut AppUiState| submit_status_reply(s))
                    .build(&t.kit)
                    .key("status-reply-send"),
            );
        content = content.child(reactions).child(reply_row);
    }

    let panel = col()
        .key("status-viewer-panel")
        .w(panel_w)
        .h(panel_h)
        .gap(10.0)
        .padding(18.0)
        .radius(24.0)
        .fill(Color::BLACK.alpha(0.58))
        .border(1.0, Color::WHITE.alpha(0.12))
        .shadow(8.0, 28.0, Color::BLACK.alpha(0.45))
        .focusable(true)
        .autofocus()
        .on_key_preview(viewer_key_nav)
        .child(content);
    layer.push(
        el().key("status-viewer")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(0.86))
            .center()
            .on_background_press(|s: &mut AppUiState| close_viewer(s))
            .child(panel),
    );
}

fn post_tab_button(
    t: &WhatsAppTheme,
    key: &str,
    label: &str,
    selected: bool,
    tab: StatusPostTab,
) -> El {
    el().key(key)
        .grow(1.0)
        .h(34.0)
        .radius(10.0)
        .center()
        .fill(if selected {
            t.row_selected
        } else {
            Color::default()
        })
        .border(1.0, if selected { t.accent } else { t.separator })
        .role("tab")
        .label(label.to_owned())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(move |s: &mut AppUiState| {
            if let Some(dialog) = s.status.status_post_dialog.as_mut() {
                dialog.tab = tab;
            }
        })
        .child(
            text(label.to_owned())
                .font(typo::CAPTION_STRONG)
                .color(if selected { t.accent } else { t.text_secondary }),
        )
}

fn text_status_editor(
    dialog: &StatusPostDialogState,
    t: &WhatsAppTheme,
    k: &rune_kit::Kit,
) -> El {
    let input = TextInput::new(&dialog.text_input)
        .placeholder("Type a status")
        .label("Status text")
        .clear_button()
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.status.status_post_dialog
                .as_mut()
                .map(|dialog| &mut dialog.text_input)
        })
        .on_submit(|s: &mut AppUiState, _tx| submit_post_status(s))
        .build(k)
        .key("status-post-text");
    let preview_text = if dialog.text_input.text.trim().is_empty() {
        "Your status preview".to_owned()
    } else {
        dialog.text_input.text.trim().to_owned()
    };
    let preview = col()
        .key("status-text-preview")
        .w_full()
        .h(120.0)
        .radius(14.0)
        .clip_rounded(14.0)
        .fill(argb_color(dialog.background_argb))
        .center()
        .padding(16.0)
        .child(
            text(preview_text)
                .font(status_text_style(dialog.font))
                .color(if dialog.text_input.text.trim().is_empty() {
                    Color::WHITE.alpha(0.65)
                } else {
                    Color::WHITE
                })
                .align(rune::Align::Center)
                .wrap_anywhere()
                .max_w(380.0),
        );
    let mut swatches = row().key("status-colors").w_full().gap(8.0).flex_wrap();
    for (index, argb) in STATUS_COLORS.iter().enumerate() {
        let value = *argb;
        let selected = dialog.background_argb == value;
        let mut swatch = el()
            .key(format!("status-color-{index}"))
            .size(34.0, 34.0)
            .radius(17.0)
            .fill(argb_color(value))
            .role("button")
            .label("Status background color")
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(Color::WHITE.alpha(0.12))
            .press(Color::WHITE.alpha(0.18))
            .center()
            .on_press(move |s: &mut AppUiState| {
                if let Some(dialog) = s.status.status_post_dialog.as_mut() {
                    dialog.background_argb = value;
                }
            });
        if selected {
            swatch = swatch
                .border(3.0, t.accent)
                .child(icon(&glyphs::CHECK, 16.0).color(Color::WHITE));
        }
        swatches = swatches.child(swatch);
    }
    let mut fonts = row().key("status-fonts").w_full().gap(6.0).flex_wrap();
    for (index, (font_value, label)) in STATUS_FONTS.iter().enumerate() {
        let selected = dialog.font == *font_value;
        let value = *font_value;
        fonts = fonts.child(
            el().key(format!("status-font-{index}"))
                .px(12.0)
                .py(7.0)
                .radius(9.0)
                .fill(if selected {
                    t.row_selected
                } else {
                    Color::default()
                })
                .border(1.0, if selected { t.accent } else { t.separator })
                .role("button")
                .label(format!("Font {label}"))
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    if let Some(dialog) = s.status.status_post_dialog.as_mut() {
                        dialog.font = value;
                    }
                })
                .child(
                    text((*label).to_owned())
                        .font(status_text_style(value))
                        .color(if selected { t.accent } else { t.text }),
                ),
        );
    }
    col()
        .key("status-text-tab")
        .w_full()
        .gap(12.0)
        .child(
            text("Text")
                .font(typo::CAPTION_STRONG)
                .color(t.text_secondary),
        )
        .child(input)
        .child(preview)
        .child(
            text("Background")
                .font(typo::CAPTION_STRONG)
                .color(t.text_secondary),
        )
        .child(swatches)
        .child(
            text("Font")
                .font(typo::CAPTION_STRONG)
                .color(t.text_secondary),
        )
        .child(fonts)
}

fn open_media_picker(tx: &mut Tx) {
    let mut options = FileDialogOptions::new().filter(
        "Photos and videos",
        &[
            "jpg", "jpeg", "png", "webp", "gif", "mp4", "m4v", "mov", "3gp", "webm", "mkv",
        ],
    );
    options.title = "Choose status media".into();
    tx.open_file(options, |s: &mut AppUiState, result, _tx| {
        if let Ok(Some(path)) = result
            && let Some(dialog) = s.status.status_post_dialog.as_mut()
        {
            dialog.media_path = Some(path);
        }
    });
}

fn media_status_editor(
    dialog: &StatusPostDialogState,
    t: &WhatsAppTheme,
    k: &rune_kit::Kit,
) -> El {
    let filename = dialog
        .media_path
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "No file selected".to_owned());
    let has_file = dialog.media_path.is_some();
    let is_video = dialog
        .media_path
        .as_ref()
        .and_then(|path| path.extension())
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "mp4" | "m4v" | "mov" | "3gp" | "webm" | "mkv"
            )
        });
    let choose = Button::new("Choose photo or video")
        .variant(ButtonVariant::Outline)
        .on_press(|_s: &mut AppUiState, tx: &mut Tx| open_media_picker(tx))
        .build(k)
        .key("status-choose-media");
    let file_card = row()
        .key("status-media-preview")
        .w_full()
        .gap(10.0)
        .center_y()
        .padding(12.0)
        .radius(12.0)
        .fill(t.tok.card)
        .border(1.0, t.separator)
        .child(
            icon(
                if is_video {
                    &VIDEO_ICON
                } else {
                    &IMAGE_ICON
                },
                26.0,
            )
            .color(if has_file { t.accent } else { t.text_secondary }),
        )
        .child(
            text(filename)
                .key("status-media-filename")
                .font(typo::UI)
                .color(if has_file { t.text } else { t.text_secondary })
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate(),
        );
    let caption = TextInput::new(&dialog.caption_input)
        .placeholder("Add a caption")
        .label("Caption")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.status.status_post_dialog
                .as_mut()
                .map(|dialog| &mut dialog.caption_input)
        })
        .on_submit(|s: &mut AppUiState, _tx| submit_post_status(s))
        .build(k)
        .key("status-caption-input");
    col()
        .key("status-media-tab")
        .w_full()
        .gap(12.0)
        .child(
            text("Photo or video")
                .font(typo::CAPTION_STRONG)
                .color(t.text_secondary),
        )
        .child(choose)
        .child(file_card)
        .child(caption)
}

pub fn post_status_dialog(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.status.status_post_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let tabs = row()
        .key("status-post-tabs")
        .w_full()
        .gap(6.0)
        .child(post_tab_button(
            t,
            "status-tab-text",
            "Text Status",
            dialog.tab == StatusPostTab::Text,
            StatusPostTab::Text,
        ))
        .child(post_tab_button(
            t,
            "status-tab-media",
            "Photo / Video",
            dialog.tab == StatusPostTab::Media,
            StatusPostTab::Media,
        ));
    let editor = match dialog.tab {
        StatusPostTab::Text => text_status_editor(dialog, t, k),
        StatusPostTab::Media => media_status_editor(dialog, t, k),
    };
    let footer = row()
        .w_full()
        .gap(8.0)
        .justify_end()
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| close_post_status(s))
                .build(k)
                .key("status-post-cancel"),
        )
        .child(
            Button::new("Post")
                .variant(ButtonVariant::Submit)
                .on_press(|s: &mut AppUiState| submit_post_status(s))
                .build(k)
                .key("status-post-submit"),
        );
    Dialog::new("status-post", "New status")
        .open(true)
        .width(480.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(col().w_full().gap(12.0).child(tabs).child(editor))
        .footer(footer)
        .on_close(close_post_status)
        .build(k, layer);
}
