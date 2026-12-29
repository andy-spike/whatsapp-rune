use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rune::{Cursor, El, FileDialogOptions, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{ChatId, MediaStatus, MessageId, MessageItem, MessageKind};
use crate::theme::WhatsAppTheme;
use crate::ui::state::{AppUiState, GalleryEvent, GlobalMediaEvent, NavSection};
use crate::ui::typo;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelectionContext {
    None,
    Global,
    Gallery,
}

fn selection_context(s: &AppUiState) -> SelectionContext {
    if s.media.gallery.is_open()
        && s.media
            .gallery
            .state()
            .is_some_and(|gallery| !gallery.selected.is_empty())
    {
        return SelectionContext::Gallery;
    }
    if s.chat_list.nav_section == NavSection::Media && s.media_view.is_open() {
        return SelectionContext::Global;
    }
    if s.media.gallery.is_open() {
        return SelectionContext::Gallery;
    }
    SelectionContext::None
}

pub fn selected_messages(s: &AppUiState) -> Vec<MessageItem> {
    match selection_context(s) {
        SelectionContext::Global => s.media_view.selected_messages(),
        SelectionContext::Gallery => s
            .media
            .gallery
            .state()
            .map(|gallery| gallery.selected_messages())
            .unwrap_or_default(),
        SelectionContext::None => Vec::new(),
    }
}

fn clear_selection(s: &mut AppUiState) {
    match selection_context(s) {
        SelectionContext::Global => {
            s.media_view_step(GlobalMediaEvent::ClearSelection);
        }
        SelectionContext::Gallery => {
            s.clear_gallery_selection();
        }
        SelectionContext::None => {}
    }
}

fn forward_selected(s: &mut AppUiState) {
    let messages: Vec<MessageItem> = selected_messages(s)
        .into_iter()
        .filter(|message| !message.view_once && !message.deleted)
        .collect();
    if messages.is_empty() {
        return;
    }
    let mut grouped: BTreeMap<String, (ChatId, Vec<MessageId>)> = BTreeMap::new();
    for message in messages {
        grouped
            .entry(message.chat_id.0.clone())
            .or_insert_with(|| (message.chat_id.clone(), Vec::new()))
            .1
            .push(message.id);
    }
    let sources: Vec<(ChatId, Vec<MessageId>)> = grouped.into_values().collect();
    crate::ui::menus::open_forward_dialog_sources(s, sources);
}

fn safe_file_name(name: &str) -> String {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim()
        .trim_matches('.')
        .replace(['/', '\\', '\0'], "_");
    if base.is_empty() {
        "media".to_owned()
    } else {
        base
    }
}

fn suggested_file_name(message: &MessageItem, path: &Path) -> String {
    match &message.kind {
        MessageKind::Document { file_name, .. } => safe_file_name(file_name),
        MessageKind::Image { .. } => {
            let ext = path
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("jpg");
            format!("photo-{}.{}", message.timestamp, safe_file_name(ext))
        }
        MessageKind::Video { .. } => {
            let ext = path
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("mp4");
            format!("video-{}.{}", message.timestamp, safe_file_name(ext))
        }
        MessageKind::Audio { ptt: true, .. } => "voice-message.ogg".to_owned(),
        _ => {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("media");
            safe_file_name(name)
        }
    }
}

fn unique_destination(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => (stem, Some(ext)),
        _ => (name, None),
    };
    for index in 1..=9999 {
        let candidate = match extension {
            Some(ext) => dir.join(format!("{stem} ({index}).{ext}")),
            None => dir.join(format!("{stem} ({index})")),
        };
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}-{}{}", std::process::id(), extension.map_or(String::new(), |e| format!(".{e}"))))
}

fn copy_files_to_folder(dir: PathBuf, files: Vec<(PathBuf, String)>) {
    let count = files.len();
    let spawn = std::thread::Builder::new()
        .name("save-media-copy".into())
        .spawn(move || {
            for (source, name) in files {
                let dest = unique_destination(&dir, &name);
                if let Err(error) = std::fs::copy(&source, &dest) {
                    tracing::warn!(%error, "could not save media file");
                }
            }
        });
    if spawn.is_err() {
        tracing::warn!(count, "could not start media save thread");
    }
}

fn save_selected_dialog(s: &mut AppUiState, tx: &mut Tx) {
    let messages = selected_messages(s);
    let mut files: Vec<(PathBuf, String)> = Vec::new();
    let mut chat_ids: Vec<ChatId> = Vec::new();
    for message in messages {
        if s.is_chat_locked_hidden(&message.chat_id) {
            continue;
        }
        let Some(media) = message.kind.media() else {
            continue;
        };
        if media.status != MediaStatus::Ready {
            continue;
        }
        let Some(path) = media.local_path.as_ref().filter(|path| path.is_file()) else {
            continue;
        };
        if !chat_ids.contains(&message.chat_id) {
            chat_ids.push(message.chat_id.clone());
        }
        files.push((path.clone(), suggested_file_name(&message, path)));
    }
    if files.is_empty() {
        s.push_toast("No downloaded media to save", true);
        return;
    }
    let options = FileDialogOptions {
        title: "Save media to".into(),
        ..FileDialogOptions::new()
    };
    tx.open_folder(options, move |s: &mut AppUiState, result, _tx| {
        if s.is_app_lock_locked()
            || chat_ids
                .iter()
                .any(|chat_id| s.is_chat_locked_hidden(chat_id))
        {
            return;
        }
        match result {
            Ok(Some(dir)) => {
                let count = files.len();
                copy_files_to_folder(dir, files);
                s.push_toast(
                    format!(
                        "Saving {}…",
                        crate::ui::format::pluralize(count as u64, "file", "files")
                    ),
                    false,
                );
            }
            Ok(None) => {}
            Err(error) => s.push_toast(format!("Couldn't choose a folder: {error}"), true),
        }
    });
}

fn request_delete_selected(s: &mut AppUiState) {
    if selected_messages(s).is_empty() {
        return;
    }
    match selection_context(s) {
        SelectionContext::Global => {
            s.media_view_step(GlobalMediaEvent::RequestDelete);
        }
        SelectionContext::Gallery => {
            s.request_gallery_delete();
        }
        SelectionContext::None => {}
    }
}

fn cancel_delete_selected(s: &mut AppUiState) {
    if s.media_view.confirm_delete.is_open() {
        s.media_view_step(GlobalMediaEvent::CancelDelete);
    }
    if s.media
        .gallery
        .state()
        .is_some_and(|gallery| gallery.confirm_delete.is_open())
    {
        s.cancel_gallery_delete();
    }
}

fn confirm_delete_selected(s: &mut AppUiState) {
    let messages = selected_messages(s);
    if messages.is_empty() {
        cancel_delete_selected(s);
        return;
    }
    let count = messages.len();
    let context = selection_context(s);
    for message in &messages {
        s.dispatch(UiCommand::DeleteMessage {
            chat: message.chat_id.clone(),
            message_id: message.id.clone(),
            for_everyone: false,
        });
        match context {
            SelectionContext::Global => {
                s.media_view_step(GlobalMediaEvent::MessageRemoved {
                    chat: message.chat_id.clone(),
                    message_id: message.id.clone(),
                });
            }
            SelectionContext::Gallery => {
                let effect = s.media.gallery.step(GalleryEvent::MessageRemoved {
                    chat: message.chat_id.clone(),
                    message_id: message.id.clone(),
                });
                s.apply_effect(effect);
            }
            SelectionContext::None => {}
        }
    }
    cancel_delete_selected(s);
    clear_selection(s);
    s.push_toast(
        format!(
            "Deleted {} for you",
            crate::ui::format::pluralize(count as u64, "item", "items")
        ),
        false,
    );
}

pub fn go_to_media_message(s: &mut AppUiState, chat: ChatId, message_id: MessageId) {
    if s.media.gallery.is_open() {
        s.close_gallery();
    }
    if s.media_view.is_open() {
        s.media_view_step(GlobalMediaEvent::Close);
    }
    s.chat_list.nav_section = NavSection::Chats;
    crate::ui::search::open_search_hit(s, chat, message_id);
}

pub fn selection_mark(checked: bool, t: &WhatsAppTheme, on_dark: bool) -> El {
    let mark = el().size(20.0, 20.0).radius(10.0).center();
    if checked {
        mark.fill(t.accent)
            .child(icon(&glyphs::CHECK_SMALL, 14.0).color(t.on_accent))
    } else {
        let border = if on_dark {
            rune::Color::WHITE.alpha(0.85)
        } else {
            t.text_secondary.alpha(0.7)
        };
        mark.fill(if on_dark {
            rune::Color::BLACK.alpha(0.35)
        } else {
            t.tok.card
        })
        .border(1.5, border)
    }
}

pub fn selection_checkbox(
    key: String,
    checked: bool,
    label: &str,
    t: &WhatsAppTheme,
    on_dark: bool,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    el().key(key)
        .size(28.0, 28.0)
        .radius(14.0)
        .center()
        .role("checkbox")
        .label(label.to_owned())
        .checked(checked)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(on_press)
        .child(selection_mark(checked, t, on_dark))
}

pub fn selection_toolbar(s: &AppUiState, t: &WhatsAppTheme) -> Option<El> {
    let selected = selected_messages(s);
    let count = selected.len();
    if count == 0 {
        return None;
    }
    let can_forward = selected.iter().any(|m| !m.view_once && !m.deleted);
    let forward = el().key("media-selection-forward").child(
        Button::new("Forward")
            .variant(ButtonVariant::Ghost)
            .disabled(!can_forward)
            .on_press(forward_selected)
            .build(&t.kit),
    );
    let save = el().key("media-selection-save").child(
        Button::new("Save to…")
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut AppUiState, tx: &mut Tx| save_selected_dialog(s, tx))
            .build(&t.kit),
    );
    let delete = el().key("media-selection-delete").child(
        Button::new("Delete for me")
            .variant(ButtonVariant::Ghost)
            .on_press(request_delete_selected)
            .build(&t.kit),
    );
    let clear = el().key("media-selection-clear").child(
        Button::new("Cancel")
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut AppUiState| clear_selection(s))
            .build(&t.kit),
    );
    Some(
        row()
            .key("media-selection-toolbar")
            .w_full()
            .min_h(52.0)
            .px(16.0)
            .py(6.0)
            .gap(8.0)
            .center_y()
            .flex_wrap()
            .fill(t.header)
            .border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
            .child(
                text(if count == 1 {
                    "1 selected".to_owned()
                } else {
                    format!("{count} selected")
                })
                .key("media-selection-count")
                .font(typo::HEADING)
                .color(t.text)
                .grow(1.0)
                .shrink()
                .min_w(0.0),
            )
            .child(forward)
            .child(save)
            .child(delete)
            .child(clear),
    )
}

pub fn selection_confirm_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let confirming = s.media_view.confirm_delete.is_open()
        || s.media
            .gallery
            .state()
            .is_some_and(|gallery| gallery.confirm_delete.is_open());
    if !confirming {
        return;
    }
    let count = selected_messages(s).len();
    let body = col()
        .key("media-delete-confirm-body")
        .w_full()
        .gap(12.0)
        .child(
            text(format!(
                "Delete {count} selected {} for you? This won't remove {} for other people.",
                if count == 1 { "item" } else { "items" },
                if count == 1 { "it" } else { "them" }
            ))
            .font(typo::UI)
            .color(t.text)
            .wrap_anywhere()
            .w_full(),
        );
    let footer = row()
        .w_full()
        .gap(8.0)
        .child(el().grow(1.0))
        .child(
            el().key("media-delete-confirm-cancel").child(
                Button::new("Cancel")
                    .variant(ButtonVariant::Ghost)
                    .on_press(cancel_delete_selected)
                    .build(&t.kit),
            ),
        )
        .child(
            el().key("media-delete-confirm-submit").child(
                Button::new("Delete for me")
                    .variant(ButtonVariant::Danger)
                    .disabled(count == 0)
                    .on_press(confirm_delete_selected)
                    .build(&t.kit),
            ),
        );
    Dialog::new("media-delete-confirm", "Delete items?")
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(cancel_delete_selected)
        .build(&t.kit, layer);
}

pub fn request_global_media_download(s: &mut AppUiState, chat: &ChatId, id: &MessageId) -> bool {
    let Some(message) = s
        .media_view
        .messages
        .iter_mut()
        .find(|m| &m.chat_id == chat && &m.id == id)
    else {
        return false;
    };
    let Some(media) = message.kind.media_mut() else {
        return false;
    };
    if matches!(media.status, MediaStatus::Downloading(_)) {
        return false;
    }
    media.status = MediaStatus::Downloading(0.0);
    s.dispatch(UiCommand::DownloadMedia {
        chat: chat.clone(),
        message_id: id.clone(),
    });
    true
}
