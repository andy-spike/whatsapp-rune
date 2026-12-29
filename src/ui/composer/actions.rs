use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use rune::{ClipboardContent, FileDialogOptions, Tx};

use crate::bridge::{OutgoingMediaKind, UiCommand};
use crate::domain::StickerEntry;
use crate::ui::chat::TIMELINE_KEY;
use crate::ui::format::encode_mentions;
use crate::ui::state::{AppUiState, ComposerEvent, PendingAttachment};

use super::COMPOSER_INPUT_KEY;

pub fn submit_composer(s: &mut AppUiState) -> bool {
    let body = s.composer.composer_draft.text.trim().to_owned();
    let has_attachments = !s.composer.pending_attachments.is_empty();
    if body.is_empty() && !has_attachments {
        return false;
    }
    let was_edit = if let Some((chat, message_id)) = s.composer.editing_target() {
        if body.is_empty() {
            return false;
        }
        if s.chat.messages.contains_key(&chat)
            && s.message(&chat, &message_id).is_none_or(|m| m.deleted)
        {
            s.cancel_edit_preserving_draft();
            s.push_toast("Message is no longer available to edit", true);
            return false;
        }
        s.composer_step(ComposerEvent::EndEdit);
        s.dispatch(UiCommand::EditMessage {
            chat,
            message_id,
            text: body,
        });
        true
    } else if has_attachments {
        let Some(chat) = s.chat.active_chat.id_cloned() else {
            return false;
        };
        let had_selected = s.composer.attachment_focus.is_some();
        if s.composer.attachment_focus.is_none() {
            s.composer_step(ComposerEvent::AttachmentForceSelect(0));
        }
        if had_selected || !s.composer.composer_draft.text.is_empty() {
            s.sync_selected_attachment_caption();
        }
        let attachments = s.take_pending_attachments();
        let (mut reply_to, mut reply_chat) = s
            .composer
            .take_reply()
            .map_or((None, None), |q| (Some(q.message_id), q.remote_jid));
        s.prepare_for_send(&chat);
        let is_album_item = |attachment: &PendingAttachment| {
            !attachment.send_as_document
                && !attachment.view_once
                && !attachment.gif_playback
                && matches!(
                    attachment.kind,
                    OutgoingMediaKind::Image | OutgoingMediaKind::Video
                )
        };
        let mut groups: Vec<Vec<PendingAttachment>> = Vec::new();
        for attachment in attachments {
            if is_album_item(&attachment)
                && groups.last().is_some_and(|group| {
                    group.iter().all(is_album_item)
                })
            {
                if let Some(group) = groups.last_mut() {
                    group.push(attachment);
                }
            } else {
                groups.push(vec![attachment]);
            }
        }
        for group in groups {
            if group.len() >= 2 && group.iter().all(is_album_item) {
                let items = group
                    .into_iter()
                    .map(|attachment| {
                        let caption = attachment.caption.trim();
                        crate::domain::AlbumItem {
                            path: attachment.path,
                            kind: attachment.kind,
                            caption: (!caption.is_empty()).then(|| caption.to_owned()),
                            hd: attachment.hd,
                            gif_playback: attachment.gif_playback,
                        }
                    })
                    .collect();
                s.dispatch(UiCommand::SendAlbum {
                    chat: chat.clone(),
                    items,
                    reply_to: reply_to.take(),
                    reply_chat: reply_chat.take(),
                });
            } else {
                for attachment in group {
                    let kind = if attachment.send_as_document {
                        OutgoingMediaKind::Document
                    } else {
                        attachment.kind
                    };
                    let caption = attachment.caption.trim();
                    let caption = (!caption.is_empty()).then(|| caption.to_owned());
                    s.dispatch(UiCommand::SendMedia {
                        chat: chat.clone(),
                        path: attachment.path,
                        kind,
                        caption,
                        reply_to: reply_to.take(),
                        reply_chat: reply_chat.take(),
                        view_once: attachment.view_once,
                        hd: attachment.hd,
                        gif_playback: attachment.gif_playback,
                        video_note: attachment.video_note,
                    });
                }
            }
        }
        false
    } else {
        let Some(chat) = s.chat.active_chat.id_cloned() else {
            return false;
        };
        let (reply_to, reply_chat) = s
            .composer
            .take_reply()
            .map_or((None, None), |q| (Some(q.message_id), q.remote_jid));
        let (text, mentions) = encode_mentions(&body, &s.composer.composer_mentions);
        s.prepare_for_send(&chat);
        s.dispatch(UiCommand::SendText {
            chat,
            text,
            reply_to,
            reply_chat,
            mentions,
        });
        false
    };
    s.composer_step(ComposerEvent::ClearAfterSend);
    s.sync_quick_reply_picker();
    if was_edit {
        s.clear_scroll_bottom();
    }
    s.request_focus_composer();
    if !was_edit && let Some(chat) = s.chat.active_chat.id_cloned() {
        s.clear_draft_after_send(&chat);
    }
    stop_typing(s);
    true
}

pub fn note_draft_changed(s: &mut AppUiState) {
    let Some(chat) = s.chat.active_chat.id_cloned() else {
        return;
    };
    if s.composer.pending_attachments.is_empty() {
        s.sync_active_draft();
    }
    let empty = s.composer.composer_draft.text.trim().is_empty();
    if !empty {
        s.typing_draft_edited(chat, std::time::Instant::now());
    } else {
        stop_typing(s);
    }
}

fn stop_typing(s: &mut AppUiState) {
    s.typing_stop();
}

pub fn insert_emoji(s: &mut AppUiState, emoji: &str) {
    s.composer.composer_draft.insert(emoji);
    s.request_focus_composer();
    note_draft_changed(s);
}

pub fn cancel_banner(s: &mut AppUiState) -> bool {
    if s.composer.is_editing() {
        s.cancel_edit_preserving_draft();
        s.request_focus_composer();
        return true;
    }
    if s.clear_pending_attachments() {
        s.request_focus_composer();
        return true;
    }
    if s.composer.take_reply().is_some() {
        s.sync_active_draft();
        s.request_focus_composer();
        return true;
    }
    false
}

pub fn infer_media_kind(path: &Path) -> OutgoingMediaKind {
    crate::media::infer_outgoing_kind(path)
}

fn stage_attachment_with(
    s: &mut AppUiState,
    path: PathBuf,
    temp_file: bool,
    kind: OutgoingMediaKind,
    gif_playback: bool,
) -> bool {
    s.stage_attachment_with(path, temp_file, kind, gif_playback)
}

pub fn stage_attachment(s: &mut AppUiState, path: PathBuf, temp_file: bool) -> bool {
    let kind = infer_media_kind(&path);
    stage_attachment_with(s, path, temp_file, kind, false)
}

pub fn stage_gif_attachment(s: &mut AppUiState, path: PathBuf, temp_file: bool) -> bool {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let kind = if extension.as_deref() == Some("gif") {
        OutgoingMediaKind::Image
    } else {
        infer_media_kind(&path)
    };
    stage_attachment_with(s, path, temp_file, kind, true)
}

pub(super) fn handle_composer_paste(
    s: &mut AppUiState,
    content: &ClipboardContent,
    tx: &mut Tx,
) -> bool {
    s.app_lock_note_activity();
    let files = content.files();
    if !files.is_empty() {
        let mut staged = false;
        for (path, _) in crate::desktop::classify_dropped_files(files) {
            staged |= stage_attachment(s, path, false);
        }
        if staged {
            tx.focus(COMPOSER_INPUT_KEY, false);
            return true;
        }
    }
    if let Some(image) = content.image() {
        match crate::desktop::save_pasted_png(image.png()) {
            Ok(path) => {
                if stage_attachment(s, path, true) {
                    tx.focus(COMPOSER_INPUT_KEY, false);
                }
            }
            Err(error) => s.push_toast(format!("Couldn't paste image: {error}"), true),
        }
        return true;
    }
    false
}

pub(super) fn submit_and_focus(s: &mut AppUiState, tx: &mut Tx) {
    if submit_composer(s) {
        s.composer.last_send_cooldown.mark(tx.clock());
        if s.chat.requests.scroll_bottom.is_pending() {
            tx.scroll_to_bottom(TIMELINE_KEY);
        }
        tx.focus(COMPOSER_INPUT_KEY, false);
    }
}

pub fn wrap_composer_selection(s: &mut AppUiState, marker: char) -> bool {
    let edit = &mut s.composer.composer_draft;
    let (start, end) = edit.range();
    let selected = edit.selected().to_owned();
    let marker_len = marker.len_utf8();
    if selected.is_empty() {
        edit.set_selection(start, start);
        edit.insert(&format!("{marker}{marker}"));
        edit.set_selection(start + marker_len, start + marker_len);
    } else if selected.len() >= marker_len * 2
        && selected.starts_with(marker)
        && selected.ends_with(marker)
    {
        let inner = selected[marker_len..selected.len() - marker_len].to_owned();
        edit.set_selection(start, end);
        edit.insert(&inner);
        edit.set_selection(start, start + inner.len());
    } else {
        edit.set_selection(start, end);
        edit.insert(&format!("{marker}{selected}{marker}"));
        edit.set_selection(start + marker_len, start + marker_len + selected.len());
    }
    if !s.composer.pending_attachments.is_empty() {
        s.sync_selected_attachment_caption();
    }
    note_draft_changed(s);
    true
}

pub fn send_sticker(s: &mut AppUiState, entry: &StickerEntry) -> bool {
    let Some(chat) = s.chat.active_chat.id_cloned() else {
        return false;
    };
    if entry.path.as_os_str().is_empty() {
        return false;
    }
    let now = crate::ui::format::now_ts();
    if let Some(stored) = s
        .composer
        .stickers
        .iter_mut()
        .find(|item| item.filehash == entry.filehash)
    {
        stored.recent = true;
        stored.last_used = now;
    }
    let (reply_to, reply_chat) = s
        .composer
        .take_reply()
        .map_or((None, None), |q| (Some(q.message_id), q.remote_jid));
    s.prepare_for_send(&chat);
    s.dispatch(UiCommand::SendMedia {
        chat,
        path: entry.path.clone(),
        kind: OutgoingMediaKind::Sticker,
        caption: None,
        reply_to,
        reply_chat,
        view_once: false,
        hd: false,
        gif_playback: false,
        video_note: false,
    });
    s.composer_step(ComposerEvent::CloseEmojiPicker);
    s.request_focus_composer();
    true
}

const GIF_SCAN_TTL: Duration = Duration::from_secs(2);
const GIF_SCAN_CACHE_MAX: usize = 32;

type GifScanEntry = (SystemTime, PathBuf);
type GifScanCache = RefCell<HashMap<PathBuf, (Vec<GifScanEntry>, Instant)>>;

thread_local! {
    static GIF_SCAN_CACHE: GifScanCache = RefCell::new(HashMap::new());
}

fn scan_gif_dir(dir: &Path) -> Vec<(SystemTime, PathBuf)> {
    GIF_SCAN_CACHE.with(|cache| {
        let now = Instant::now();
        if let Some((entries, scanned_at)) = cache.borrow().get(dir)
            && now.duration_since(*scanned_at) < GIF_SCAN_TTL
        {
            return entries.clone();
        }
        let mut extra: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .filter_map(|entry| {
                        let path = entry.path();
                        let is_gif = path
                            .extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("gif"));
                        if !is_gif {
                            return None;
                        }
                        Some((entry.metadata().ok()?.modified().ok()?, path))
                    })
                    .collect()
            })
            .unwrap_or_default();
        extra.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        let mut entries = cache.borrow_mut();
        if entries.len() >= GIF_SCAN_CACHE_MAX {
            entries.clear();
        }
        entries.insert(dir.to_path_buf(), (extra.clone(), now));
        extra
    })
}

pub fn recent_gif_paths(s: &AppUiState) -> Vec<PathBuf> {
    let mut found: Vec<(i64, PathBuf)> = Vec::new();
    for list in s.chat.messages.values() {
        for msg in list {
            if msg.deleted || !msg.kind.is_gif() {
                continue;
            }
            let Some(media) = msg.kind.media() else {
                continue;
            };
            let Some(path) = media.local_path.clone() else {
                continue;
            };
            if !(s.runtime.bridge.is_none() || crate::ui::widgets::path_is_file_cached(&path)) {
                continue;
            }
            if found.iter().any(|(_, existing)| existing == &path) {
                continue;
            }
            found.push((msg.timestamp, path));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut paths: Vec<PathBuf> = found.into_iter().take(12).map(|(_, path)| path).collect();
    if let Some(cache_dir) = &s.media.media_cache_dir {
        for dir in [cache_dir.clone(), cache_dir.join("wa")] {
            for (_, path) in scan_gif_dir(&dir) {
                if paths.len() >= 12 {
                    break;
                }
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
    }
    paths
}

pub(super) fn open_gif_dialog(s: &AppUiState, tx: &mut Tx) {
    let Some(chat) = s.chat.active_chat.id_cloned() else {
        return;
    };
    let mut options = FileDialogOptions::new()
        .filter("GIFs", &["gif", "mp4"])
        .filter("All files", &["*"]);
    options.title = "Attach GIF".into();
    tx.open_file(options, move |s: &mut AppUiState, result, _tx| {
        if s.is_app_lock_locked()
            || s.chat.active_chat.id() != Some(&chat)
            || s.is_chat_locked_hidden(&chat)
            || !s.active_chat_accessible()
        {
            return;
        }
        if let Ok(Some(path)) = result
            && stage_gif_attachment(s, path, false)
        {
            s.composer_step(ComposerEvent::CloseEmojiPicker);
            s.request_focus_composer();
        }
    });
}

pub(super) fn open_video_note_dialog(s: &AppUiState, tx: &mut Tx) {
    let Some(chat) = s.chat.active_chat.id_cloned() else {
        return;
    };
    let mut options = FileDialogOptions::new()
        .filter("Videos", &["mp4", "mov", "mkv", "webm"])
        .filter("All files", &["*"]);
    options.title = "Choose a video for a video note".into();
    tx.open_file(options, move |s: &mut AppUiState, result, _tx| {
        if s.is_app_lock_locked()
            || s.chat.active_chat.id() != Some(&chat)
            || s.is_chat_locked_hidden(&chat)
            || !s.active_chat_accessible()
        {
            return;
        }
        if let Ok(Some(path)) = result {
            if infer_media_kind(&path) != OutgoingMediaKind::Video {
                s.push_toast("Video notes need a video file", true);
                return;
            }
            if stage_attachment(s, path, false) {
                let index = s.composer.pending_attachments.len().saturating_sub(1);
                s.toggle_attachment_video_note(index);
                s.request_focus_composer();
            }
        }
    });
}

pub(super) fn open_sticker_dialog(_s: &AppUiState, tx: &mut Tx) {
    let mut options = FileDialogOptions::new().filter("WebP stickers", &["webp"]);
    options.title = "Import sticker".into();
    tx.open_file(options, |s: &mut AppUiState, result, _tx| {
        if s.is_app_lock_locked() {
            return;
        }
        if let Ok(Some(path)) = result {
            s.dispatch(UiCommand::ImportSticker { path });
        }
    });
}
