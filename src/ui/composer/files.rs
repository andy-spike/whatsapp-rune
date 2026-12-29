use std::path::PathBuf;

use rune::{FileDialogFilesResult, FileDialogOptions, Tx};

use crate::bridge::OutgoingMediaKind;
use crate::ui::state::AppUiState;

use super::actions::{infer_media_kind, stage_attachment};

pub const MAX_MULTI_FILES: usize = 100;

const IMAGE_VIDEO_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "bmp", "mp4", "mov", "mkv", "webm",
    "m4v", "3gp",
];

const DOCUMENT_EXTENSIONS: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md", "csv", "tsv", "rtf", "odt",
    "ods", "odp", "zip", "tar", "gz", "7z", "rar", "json", "xml", "epub", "vcf", "ics",
];

fn stage_selected(s: &mut AppUiState, paths: Vec<PathBuf>, documents: bool) {
    let total = paths.len();
    let selected: Vec<PathBuf> = paths.into_iter().take(MAX_MULTI_FILES).collect();
    if total > MAX_MULTI_FILES {
        s.push_toast(
            format!("Only the first {MAX_MULTI_FILES} files were added"),
            false,
        );
    }
    let mut staged = false;
    for path in selected {
        let kind = infer_media_kind(&path);
        if stage_attachment(s, path, false) {
            let index = s.composer.pending_attachments.len().saturating_sub(1);
            if documents
                && let Some(attachment) = s.composer.pending_attachments.get_mut(index)
            {
                attachment.send_as_document = true;
                attachment.video_note = false;
            } else if !documents
                && kind == OutgoingMediaKind::Document
                && let Some(attachment) = s.composer.pending_attachments.get_mut(index)
            {
                attachment.send_as_document = true;
            }
            staged = true;
        }
    }
    if staged {
        s.request_focus_composer();
    }
}

fn handle_files(
    s: &mut AppUiState,
    captured_chat: &crate::domain::ChatId,
    result: FileDialogFilesResult,
    documents: bool,
) {
    if s.is_app_lock_locked()
        || s.is_chat_locked_hidden(captured_chat)
        || !s.active_chat_accessible()
    {
        return;
    }
    match result {
        Ok(Some(paths)) => {
            if s.chat.active_chat.id() != Some(captured_chat) {
                s.push_toast("Attachment cancelled because you switched chats", false);
                return;
            }
            if !paths.is_empty() {
                stage_selected(s, paths, documents);
            }
        }
        Ok(None) => {}
        Err(error) => s.push_toast(format!("Couldn't open the file picker: {error}"), true),
    }
}

pub(super) fn open_photo_video_dialog(s: &AppUiState, tx: &mut Tx) {
    let Some(captured_chat) = s.chat.active_chat.id_cloned() else {
        return;
    };
    let options = FileDialogOptions::new()
        .filter("Photos & videos", IMAGE_VIDEO_EXTENSIONS);
    let options = FileDialogOptions {
        title: "Choose photos or videos".into(),
        ..options
    };
    tx.open_files(options, move |s: &mut AppUiState, result, _tx| {
        handle_files(s, &captured_chat, result, false);
    });
}

pub(super) fn open_document_dialog(s: &AppUiState, tx: &mut Tx) {
    let Some(captured_chat) = s.chat.active_chat.id_cloned() else {
        return;
    };
    let options = FileDialogOptions::new()
        .filter("Documents", DOCUMENT_EXTENSIONS)
        .filter("All files", &["*"]);
    let options = FileDialogOptions {
        title: "Choose documents".into(),
        ..options
    };
    tx.open_files(options, move |s: &mut AppUiState, result, _tx| {
        handle_files(s, &captured_chat, result, true);
    });
}
