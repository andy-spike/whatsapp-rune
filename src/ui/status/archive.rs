use super::*;

use crate::domain::{ArchivedStatus, StatusContent};
use crate::ui::format::{format_local_datetime_input, now_ts};

fn archived_preview(entry: &ArchivedStatus) -> String {
    match &entry.status.content {
        StatusContent::Text { text, .. } => text.split_whitespace().collect::<Vec<_>>().join(" "),
        StatusContent::Image { caption, .. } => caption
            .clone()
            .filter(|text| !text.trim().is_empty())
            .unwrap_or_else(|| "Photo".to_owned()),
        StatusContent::Video { caption, .. } => caption
            .clone()
            .filter(|text| !text.trim().is_empty())
            .unwrap_or_else(|| "Video".to_owned()),
    }
}

fn like_reaction(entry: &ArchivedStatus, user_id: &crate::domain::UserId) -> Option<String> {
    entry
        .viewers
        .iter()
        .find(|viewer| &viewer.user_id == user_id)
        .and_then(|viewer| viewer.reaction.clone())
        .filter(|emoji| !emoji.trim().is_empty())
}

pub(super) fn archived_section(
    s: &AppUiState,
    t: &WhatsAppTheme,
    now: i64,
) -> Option<El> {
    if !s.settings.status_archive_enabled {
        return None;
    }
    let mut section = col().key("status-archive-section").w_full();
    let mut header = row()
        .key("status-archive-header")
        .w_full()
        .px(12.0)
        .pt(10.0)
        .pb(4.0)
        .gap(6.0)
        .center_y()
        .child(
            text("Archived")
                .font(typo::SECTION)
                .color(t.text_secondary)
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    if !s.status.archived.is_empty() {
        header = header.child(
            Button::new("Delete all")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| s.dispatch(UiCommand::ClearArchivedStatuses))
                .build(&t.kit)
                .key("status-archive-clear"),
        );
    }
    section = section.child(header);
    if s.status.archived.is_empty() {
        section = section.child(
            text("Your statuses older than 24 hours appear here.")
                .key("status-archive-empty")
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap()
                .w_full()
                .px(12.0)
                .pb(8.0),
        );
        return Some(section);
    }
    for entry in &s.status.archived {
        let id = entry.status.id.clone();
        let open_id = id.clone();
        let preview = archived_preview(entry);
        let likes = entry.likes();
        let views = entry.viewers.len();
        let meta = format!(
            "{} · {views} {} · {likes} {}",
            relative_time(entry.status.timestamp, now),
            if views == 1 { "view" } else { "views" },
            if likes == 1 { "like" } else { "likes" },
        );
        let delete_id = id.clone();
        let row_el = row()
            .key(format!("status-archive-{}", id.as_str()))
            .w_full()
            .gap(8.0)
            .center_y()
            .radius(12.0)
            .px(8.0)
            .py(4.0);
        let main = row()
            .key(format!("status-archive-open-{}", id.as_str()))
            .role("button")
            .label(format!("Archived status, {preview}"))
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .px(4.0)
            .py(5.0)
            .gap(10.0)
            .center_y()
            .radius(10.0)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState| s.open_archived_status(open_id.clone()))
            .child(
                el().size(38.0, 38.0)
                    .radius(10.0)
                    .center()
                    .fill(t.row_selected)
                    .child(icon(&glyphs::CLOCK, 18.0).color(t.text_secondary)),
            )
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        text(preview)
                            .font(typo::UI)
                            .color(t.text)
                            .truncate(),
                    )
                    .child(text(meta).font(typo::CAPTION).color(t.text_secondary).truncate()),
            );
        let delete = Button::new("Delete")
            .variant(ButtonVariant::Ghost)
            .on_press(move |s: &mut AppUiState| {
                s.dispatch(UiCommand::DeleteOwnStatus {
                    id: delete_id.clone(),
                });
            })
            .build(&t.kit)
            .key(format!("status-archive-delete-{}", id.as_str()));
        section = section.child(row_el.child(main).child(delete));
    }
    Some(section)
}

pub fn archived_status_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(id) = s.status.archive_view.state() else {
        return;
    };
    let Some(entry) = s
        .status
        .archived
        .iter()
        .find(|entry| &entry.status.id == id)
    else {
        return;
    };
    let k = &t.kit;
    let now = now_ts();
    let preview = archived_preview(entry);
    let mut body = col()
        .key("status-archive-detail")
        .w_full()
        .gap(12.0)
        .child(
            col()
                .w_full()
                .gap(6.0)
                .padding(14.0)
                .radius(12.0)
                .fill(t.tok.card)
                .border(1.0, t.separator)
                .child(
                    text(preview.clone())
                        .key("status-archive-detail-text")
                        .font(typo::BODY)
                        .color(t.text)
                        .wrap()
                        .w_full(),
                )
                .child(
                    text(format!(
                        "Posted {} · {}",
                        format_local_datetime_input(entry.status.timestamp),
                        relative_time(entry.status.timestamp, now)
                    ))
                    .font(typo::CAPTION)
                    .color(t.text_secondary),
                ),
        )
        .child(
            text(format!(
                "{} {} · {} {}",
                entry.viewers.len(),
                if entry.viewers.len() == 1 { "view" } else { "views" },
                entry.likes(),
                if entry.likes() == 1 { "like" } else { "likes" }
            ))
            .key("status-archive-detail-counts")
            .font(typo::SECTION)
            .color(t.text_secondary),
        );
    let mut viewers = col().key("status-archive-detail-viewers").w_full().gap(2.0);
    if entry.viewers.is_empty() {
        viewers = viewers.child(
            text("No views yet")
                .font(typo::UI)
                .color(t.text_secondary)
                .w_full()
                .py(14.0)
                .align(rune::Align::Center),
        );
    }
    for viewer in &entry.viewers {
        let initials = initials_of(&viewer.name);
        let viewed = viewer
            .viewed_at
            .map(|at| format!("Viewed {}", relative_time(at, now)))
            .unwrap_or_default();
        let mut copy = col()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .gap(1.0)
            .child(
                text(viewer.name.clone())
                    .font(typo::UI_STRONG)
                    .color(t.text)
                    .truncate(),
            );
        if !viewed.is_empty() {
            copy = copy.child(
                text(viewed)
                    .font(typo::META)
                    .color(t.text_secondary),
            );
        }
        let mut row_el = row()
            .key(format!("status-archive-viewer-{}", viewer.user_id))
            .w_full()
            .gap(10.0)
            .center_y()
            .px(6.0)
            .py(5.0)
            .child(photo_avatar(
                s,
                t,
                viewer.user_id.as_str(),
                &initials,
                viewer.avatar_path.as_deref(),
                34.0,
                2.0,
            ))
            .child(copy);
        if let Some(emoji) = like_reaction(entry, &viewer.user_id) {
            row_el = row_el.child(
                el().key(format!("status-archive-reaction-{}", viewer.user_id))
                    .px(8.0)
                    .py(3.0)
                    .radius(12.0)
                    .fill(t.accent.alpha(0.14))
                    .child(text(emoji).font(typo::UI)),
            );
        }
        viewers = viewers.child(row_el);
    }
    body = body.child(viewers);
    let delete_id = id.clone();
    let footer = row()
        .w_full()
        .gap(8.0)
        .child(
            Button::new("Delete status")
                .variant(ButtonVariant::Danger)
                .on_press(move |s: &mut AppUiState| {
                    s.close_archived_status();
                    s.dispatch(UiCommand::DeleteOwnStatus {
                        id: delete_id.clone(),
                    });
                })
                .build(k)
                .key("status-archive-detail-delete"),
        )
        .child(el().grow(1.0))
        .child(
            Button::new("Close")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| s.close_archived_status())
                .build(k)
                .key("status-archive-detail-close"),
        );
    Dialog::new("status-archive-dialog", "Archived status")
        .open(true)
        .width(440.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.close_archived_status())
        .build(k, layer);
}
