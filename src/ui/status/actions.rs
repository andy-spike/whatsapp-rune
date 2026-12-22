use super::*;
use crate::domain::StatusAudienceChoice;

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
        audience_choice: StatusAudienceChoice::PhoneSetting,
        audience_query: TextEdit::default(),
    });
    if s.status.audience_sync.known().is_none() {
        s.status.audience_sync = crate::ui::state::StatusAudienceSyncState::Loading;
    }
    s.dispatch(UiCommand::LoadStatusAudience);
    s.dispatch(UiCommand::LoadContacts);
}

pub fn close_post_status(s: &mut AppUiState) {
    s.status.status_post_dialog.close();
}

pub fn submit_post_status(s: &mut AppUiState) {
    let Some(dialog) = s.status.status_post_dialog.take() else {
        return;
    };
    if !dialog.audience_ready(&s.status.audience_sync) {
        let message = match &dialog.audience_choice {
            StatusAudienceChoice::PhoneSetting => {
                "Your status audience from your phone hasn't synced yet. Choose who can see this status."
            }
            StatusAudienceChoice::Custom(_) => "Choose at least one contact",
        };
        s.status.status_post_dialog.open(dialog);
        s.push_toast(message, true);
        return;
    }
    let audience = dialog.audience_choice.clone();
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
                audience,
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
            s.dispatch(UiCommand::PostMediaStatus {
                path,
                caption,
                audience,
            });
        }
    }
}

pub fn open_current_status_viewers(s: &mut AppUiState) {
    let Some((group, item)) = s.current_status() else {
        return;
    };
    if !group.is_own && !item.outgoing {
        return;
    }
    let id = item.id.clone();
    s.open_status_viewers(id);
}

pub fn open_own_status_viewers(s: &mut AppUiState) {
    let Some(item) = s
        .status
        .statuses
        .iter()
        .find(|group| group.is_own)
        .and_then(|group| group.items.last())
    else {
        return;
    };
    let id = item.id.clone();
    s.open_status_viewers(id);
}

pub fn open_status_viewer(s: &mut AppUiState, author: UserId) {
    let Some(group) = s
        .status
        .statuses
        .iter()
        .find(|group| group.author == author)
    else {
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
    if let Some(author) = s
        .status
        .statuses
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

pub(super) fn mark_current_viewed(s: &mut AppUiState) {
    let Some((author, index, id, outgoing, viewed)) =
        s.status.status_viewer.as_ref().and_then(|viewer| {
            let group = s
                .status
                .statuses
                .iter()
                .find(|group| group.author == viewer.author)?;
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
    if let Some(group) = s
        .status
        .statuses
        .iter_mut()
        .find(|group| group.author == author)
    {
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
    let Some((author, index)) = s
        .status
        .status_viewer
        .as_ref()
        .map(|viewer| (viewer.author.clone(), viewer.item_index))
    else {
        return;
    };
    let Some(position) = s
        .status
        .statuses
        .iter()
        .position(|group| group.author == author)
    else {
        close_viewer(s);
        return;
    };
    if index + 1 < s.status.statuses[position].items.len() {
        if let Some(viewer) = s.status.status_viewer.state_mut() {
            let _ = viewer.step(StatusViewerEvent::ShowItem { index: index + 1 });
        }
        s.reset_status_viewer_timing();
        mark_current_viewed(s);
        s.ensure_status_media_download();
        return;
    }
    if let Some(next) = s.status.statuses.get(position + 1) {
        let next_author = next.author.clone();
        let next_index = next.items.iter().position(|item| !item.viewed).unwrap_or(0);
        if let Some(viewer) = s.status.status_viewer.state_mut() {
            let _ = viewer.step(StatusViewerEvent::ShowAuthor {
                author: next_author,
                item_index: next_index,
            });
        }
        s.reset_status_viewer_timing();
        mark_current_viewed(s);
        s.ensure_status_media_download();
    } else {
        close_viewer(s);
    }
}

pub fn viewer_prev(s: &mut AppUiState) {
    let Some((author, index)) = s
        .status
        .status_viewer
        .as_ref()
        .map(|viewer| (viewer.author.clone(), viewer.item_index))
    else {
        return;
    };
    if index > 0 {
        if let Some(viewer) = s.status.status_viewer.state_mut() {
            let _ = viewer.step(StatusViewerEvent::ShowItem { index: index - 1 });
        }
        s.reset_status_viewer_timing();
        mark_current_viewed(s);
        s.ensure_status_media_download();
        return;
    }
    let Some(position) = s
        .status
        .statuses
        .iter()
        .position(|group| group.author == author)
    else {
        close_viewer(s);
        return;
    };
    if position > 0 {
        let previous = &s.status.statuses[position - 1];
        if let Some(last) = previous.items.len().checked_sub(1) {
            let previous_author = previous.author.clone();
            if let Some(viewer) = s.status.status_viewer.state_mut() {
                let _ = viewer.step(StatusViewerEvent::ShowAuthor {
                    author: previous_author,
                    item_index: last,
                });
            }
            s.reset_status_viewer_timing();
            mark_current_viewed(s);
            s.ensure_status_media_download();
        }
    }
}

pub fn toggle_viewer_pause(s: &mut AppUiState) {
    if let Some(viewer) = s.status.status_viewer.state_mut() {
        let _ = viewer.step(StatusViewerEvent::TogglePlayback);
        s.status.status_viewer_last_tick.clear();
    }
}

pub(super) fn current_target(s: &AppUiState) -> Option<(UserId, MessageId)> {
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

pub(super) fn react_to_current(s: &mut AppUiState, emoji: &str) {
    let Some((author, id)) = current_target(s) else {
        return;
    };
    s.dispatch(UiCommand::ReactToStatus {
        id,
        author,
        emoji: emoji.to_owned(),
    });
}

pub(super) fn toggle_current_muted(s: &mut AppUiState) {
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
    if let Some(group) = s
        .status
        .statuses
        .iter_mut()
        .find(|group| group.author == author)
    {
        group.muted = !muted;
    }
}

pub(super) fn delete_current_status(s: &mut AppUiState) {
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
    if let Some(item) = s
        .status
        .statuses
        .iter_mut()
        .flat_map(|group| group.items.iter_mut())
        .find(|item| item.id == id)
        && let Some(media) = item.content.media_mut()
    {
        media.status = MediaStatus::Downloading(0.0);
    }
    s.dispatch(UiCommand::DownloadStatusMedia { id });
}
