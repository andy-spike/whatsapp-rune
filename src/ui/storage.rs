use rune::{Cursor, El, ScrollSpec, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, Dialog, IconButton, IconButtonVariant, ScrollBar, Spinner, glyphs,
};

use crate::domain::{ChatId, StorageFileEntry};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{format_file_size, pluralize};
use crate::ui::media_actions::selection_checkbox;
use crate::ui::state::{
    AppUiState, StorageConfirmPhase, StorageDialogPhase,
};
use crate::ui::typo;

const STORAGE_WIDTH: f32 = 560.0;
const LIST_HEIGHT: f32 = 400.0;

fn selection_bar(s: &AppUiState, t: &WhatsAppTheme) -> Option<El> {
    let (count, size, _) = s.storage.selected_summary();
    if count == 0 {
        return None;
    }
    Some(
        row()
            .key("storage-selection-bar")
            .w_full()
            .min_h(48.0)
            .px(14.0)
            .py(6.0)
            .gap(8.0)
            .center_y()
            .fill(t.header)
            .border_sides([1.0, 0.0, 1.0, 0.0], t.separator)
            .child(
                text(format!(
                    "{count} selected · {}",
                    format_file_size(size)
                ))
                .key("storage-selection-summary")
                .font(typo::CAPTION_STRONG)
                .color(t.text)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate(),
            )
            .child(
                el().key("storage-selection-delete").child(
                    Button::new("Delete…")
                        .variant(ButtonVariant::Danger)
                        .on_press(|s: &mut AppUiState| s.request_storage_delete())
                        .build(&t.kit),
                ),
            )
            .child(
                el().key("storage-selection-clear").child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppUiState| s.storage_clear_selection())
                        .build(&t.kit),
                ),
            ),
    )
}

fn irreplaceable_tag(t: &WhatsAppTheme) -> El {
    row()
        .self_start()
        .h(20.0)
        .px(6.0)
        .gap(4.0)
        .center_y()
        .radius(10.0)
        .fill(t.warning.alpha(0.14))
        .child(icon(&glyphs::WARNING, 11.0).color(t.warning))
        .child(
            text("Can't download again")
                .font(typo::META)
                .color(t.warning),
        )
}

fn file_row(s: &AppUiState, t: &WhatsAppTheme, entry: &StorageFileEntry, show_chat: bool) -> El {
    let selected = s
        .storage
        .selected
        .contains(&(entry.chat_id.clone(), entry.path.clone()));
    let chat = entry.chat_id.clone();
    let path = entry.path.clone();
    let checkbox = selection_checkbox(
        format!("storage-file-select/{}/{}", entry.chat_id, entry.path.display()),
        selected,
        &format!("Select {}", entry.file_name),
        t,
        false,
        move |s: &mut AppUiState| {
            s.toggle_storage_selection(&chat, &path);
        },
    );
    let mut meta = format_file_size(entry.size_bytes);
    if show_chat {
        meta.push_str(&format!(" · {}", entry.chat_title));
    }
    if entry.message_count > 1 {
        meta.push_str(&format!(" · {} messages", entry.message_count));
    }
    let mut info = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(entry.file_name.clone())
                .font(typo::UI_STRONG)
                .color(t.text)
                .truncate(),
        )
        .child(
            text(meta)
                .font(typo::META)
                .color(t.text_secondary)
                .truncate(),
        );
    if entry.irreplaceable {
        info = info.child(irreplaceable_tag(t));
    }
    row()
        .key(format!("storage-file/{}/{}", entry.chat_id, entry.path.display()))
        .w_full()
        .py(8.0)
        .px(4.0)
        .gap(10.0)
        .center_y()
        .radius(8.0)
        .hover(t.tok.hover)
        .child(checkbox)
        .child(
            el().size(36.0, 36.0)
                .radius(8.0)
                .center()
                .fill(t.accent.alpha(0.10))
                .child(icon(&glyphs::FILE, 17.0).color(t.accent_ink)),
        )
        .child(info)
}

fn section_label(t: &WhatsAppTheme, label: &str) -> El {
    text(label.to_owned())
        .font(typo::SECTION)
        .color(t.text_secondary)
}

fn overview_body(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let Some(overview) = s.storage.overview.as_ref() else {
        if s.storage.overview_load.is_loading() {
            return col()
                .w_full()
                .py(48.0)
                .center()
                .gap(10.0)
                .child(Spinner::new().size(22.0).color(t.accent).build(&t.kit))
                .child(
                    text("Calculating storage use…")
                        .font(typo::UI)
                        .color(t.text_secondary),
                );
        }
        return col().w_full().py(48.0).center().child(
            text("Couldn't read storage use")
                .font(typo::UI)
                .color(t.text_secondary),
        );
    };
    let mut body = col()
        .key("storage-overview")
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(10.0)
        .child(
            row()
                .key("storage-total-row")
                .w_full()
                .radius(10.0)
                .fill(t.accent.alpha(0.10))
                .px(12.0)
                .py(10.0)
                .gap(10.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text("Media cache")
                                .font(typo::CAPTION_STRONG)
                                .color(t.text_secondary),
                        )
                        .child(
                            text(format_file_size(overview.total_cache_bytes))
                                .key("storage-total-size")
                                .font(typo::HEADING)
                                .color(t.text)
                                .truncate(),
                        ),
                )
                .child(
                    text(format!(
                        "{} · {}",
                        pluralize(overview.chats.len() as u64, "chat", "chats"),
                        pluralize(
                            overview.chats.iter().map(|c| c.file_count).sum::<u32>() as u64,
                            "file",
                            "files"
                        )
                    ))
                    .font(typo::META)
                    .color(t.text_secondary),
                ),
        );
    if overview.chats.is_empty() {
        body = body.child(
            col()
                .w_full()
                .py(24.0)
                .gap(4.0)
                .center()
                .child(
                    text("No saved media")
                        .font(typo::HEADING)
                        .color(t.text),
                )
                .child(
                    text("Downloaded photos, videos and documents will appear here.")
                        .font(typo::UI)
                        .color(t.text_secondary)
                        .align(rune::Align::Center),
                ),
        );
    } else {
        body = body.child(section_label(t, "Chats by size"));
        for chat in &overview.chats {
            let chat_id = chat.chat_id.clone();
            let mut details = format!(
                "{} · {}",
                pluralize(u64::from(chat.file_count), "file", "files"),
                format_file_size(chat.size_bytes)
            );
            if chat.irreplaceable_count > 0 {
                details.push_str(&format!(
                    " · {} can't download again",
                    chat.irreplaceable_count
                ));
            }
            body = body.child(
                row()
                    .key(format!("storage-chat-row/{}", chat.chat_id))
                    .role("button")
                    .label(format!("{} {}", chat.title, details))
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .w_full()
                    .py(9.0)
                    .px(6.0)
                    .gap(10.0)
                    .center_y()
                    .radius(8.0)
                    .hover(t.tok.hover)
                    .press(t.tok.press)
                    .on_press(move |s: &mut AppUiState| {
                        s.open_storage_chat(chat_id.clone());
                    })
                    .child(
                        el().size(36.0, 36.0)
                            .radius(18.0)
                            .center()
                            .fill(t.row_selected)
                            .child(
                                text(crate::ui::widgets::initials_of(&chat.title))
                                    .font(typo::META)
                                    .color(t.text),
                            ),
                    )
                    .child(
                        col()
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .gap(1.0)
                            .child(
                                text(chat.title.clone())
                                    .font(typo::UI_STRONG)
                                    .color(t.text)
                                    .truncate(),
                            )
                            .child(
                                text(details)
                                    .font(typo::META)
                                    .color(t.text_secondary)
                                    .truncate(),
                            ),
                    )
                    .child(
                        icon(&glyphs::CHEVRON_RIGHT, 14.0)
                            .color(t.text_secondary.alpha(0.7)),
                    ),
            );
        }
    }
    body = body.child(
        col()
            .w_full()
            .gap(4.0)
            .child(section_label(t, "Larger than 5 MB")),
    );
    if overview.large_files.is_empty() {
        body = body.child(
            text("No files larger than 5 MB")
                .font(typo::CAPTION)
                .color(t.text_secondary),
        );
    } else {
        for entry in &overview.large_files {
            body = body.child(file_row(s, t, entry, true));
        }
    }
    body
}

fn chat_body(s: &AppUiState, t: &WhatsAppTheme, chat: &ChatId) -> El {
    if s.storage.chat_files.is_none()
        && s.storage.chat_load.is_loading()
    {
        return col()
            .w_full()
            .py(48.0)
            .center()
            .gap(10.0)
            .child(Spinner::new().size(22.0).color(t.accent).build(&t.kit))
            .child(
                text("Loading files…")
                    .font(typo::UI)
                    .color(t.text_secondary),
            );
    }
    let files = s
        .storage
        .chat_files
        .as_ref()
        .filter(|files| &files.chat_id == chat)
        .map(|files| files.files.as_slice())
        .unwrap_or(&[]);
    if files.is_empty() {
        return col()
            .w_full()
            .py(48.0)
            .gap(4.0)
            .center()
            .child(
                text("No downloaded media")
                    .font(typo::HEADING)
                    .color(t.text),
            )
            .child(
                text("Media you download in this chat will be listed here.")
                    .font(typo::UI)
                    .color(t.text_secondary),
            );
    }
    let mut list = col()
        .key("storage-chat-files")
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(2.0);
    for entry in files {
        list = list.child(file_row(s, t, entry, false));
    }
    list
}

fn main_dialog(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let (key, title, body, footer): (&'static str, String, El, El) = match &s.storage.phase {
        StorageDialogPhase::Closed => return,
        StorageDialogPhase::Overview => {
            let body = col()
                .w_full()
                .child(
                    col()
                        .w_full()
                        .h(LIST_HEIGHT)
                        .min_h(0.0)
                        .scroll(ScrollSpec::default())
                        .child(overview_body(s, t))
                        .scroll_bar(&t.kit),
                );
            let footer = row().w_full().gap(8.0).child(el().grow(1.0)).child(
                el().key("storage-close").child(
                    Button::new("Close")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppUiState| s.close_storage())
                        .build(&t.kit),
                ),
            );
            ("storage-dialog", "Storage".to_owned(), body, footer)
        }
        StorageDialogPhase::Chat { chat } => {
            let title = s
                .storage
                .chat_files
                .as_ref()
                .map(|files| files.title.clone())
                .filter(|title| !title.trim().is_empty())
                .or_else(|| s.chat_by_id(chat).map(|summary| summary.title.clone()))
                .unwrap_or_else(|| "Chat media".to_owned());
            let back = IconButton::new(&glyphs::CHEVRON_LEFT)
                .variant(IconButtonVariant::GhostMuted)
                .label("Back to storage")
                .help("Back")
                .on_press(|s: &mut AppUiState| s.storage_back())
                .build(&t.kit)
                .key("storage-back");
            let body = col()
                .w_full()
                .gap(0.0)
                .child(
                    row()
                        .key("storage-chat-head")
                        .w_full()
                        .px(12.0)
                        .py(6.0)
                        .center_y()
                        .gap(8.0)
                        .child(back)
                        .child(
                            text("Files, largest first".to_owned())
                                .font(typo::CAPTION)
                                .color(t.text_secondary),
                        ),
                )
                .child(
                    col()
                        .w_full()
                        .h(LIST_HEIGHT - 44.0)
                        .min_h(0.0)
                        .scroll(ScrollSpec::default())
                        .child(chat_body(s, t, chat))
                        .scroll_bar(&t.kit),
                );
            let footer = row()
                .w_full()
                .gap(8.0)
                .child(
                    el().key("storage-back-footer").child(
                        Button::new("All chats")
                            .variant(ButtonVariant::Ghost)
                            .on_press(|s: &mut AppUiState| s.storage_back())
                            .build(&t.kit),
                    ),
                )
                .child(el().grow(1.0))
                .child(
                    el().key("storage-close").child(
                        Button::new("Close")
                            .variant(ButtonVariant::Ghost)
                            .on_press(|s: &mut AppUiState| s.close_storage())
                            .build(&t.kit),
                    ),
                );
            ("storage-dialog", title, body, footer)
        }
    };
    let mut content = col().w_full();
    if let Some(bar) = selection_bar(s, t) {
        content = content.child(bar);
    }
    content = content.child(body);
    Dialog::new(key, title)
        .open(true)
        .width(STORAGE_WIDTH)
        .fit()
        .body_padded(false)
        .child(content)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.close_storage())
        .build(&t.kit, layer);
}

fn confirmation_dialog(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let k = &t.kit;
    let (title, body, confirm_label, next_step): (&str, String, &str, bool) =
        match &s.storage.confirm {
            StorageConfirmPhase::Closed => return,
            StorageConfirmPhase::DeleteSingle { count, size } => (
                "Delete media?",
                format!(
                    "Delete {} ({}) from this device? Messages stay in the chat.",
                    pluralize(u64::from(*count), "file", "files"),
                    format_file_size(*size)
                ),
                "Delete",
                false,
            ),
            StorageConfirmPhase::DeleteFirst {
                count,
                size,
                irreplaceable,
            } => (
                "Some media can't be downloaded again",
                format!(
                    "Delete {} ({})? {} of them can't be downloaded again from WhatsApp.",
                    pluralize(u64::from(*count), "file", "files"),
                    format_file_size(*size),
                    irreplaceable
                ),
                "Continue",
                true,
            ),
            StorageConfirmPhase::DeleteSecond {
                count,
                size,
                irreplaceable,
            } => (
                "Delete permanently?",
                format!(
                    "{} can't be downloaded again. This will permanently delete {} ({}) from this device.",
                    pluralize(u64::from(*irreplaceable), "file", "files"),
                    pluralize(u64::from(*count), "file", "files"),
                    format_file_size(*size)
                ),
                "Delete permanently",
                false,
            ),
            StorageConfirmPhase::ClearSingle { count, size, .. } => (
                "Delete media in this chat?",
                format!(
                    "Delete {} ({})? Messages stay in the chat; media that can still be fetched will show \"Download again\".",
                    pluralize(u64::from(*count), "downloaded file", "downloaded files"),
                    format_file_size(*size)
                ),
                "Delete media",
                false,
            ),
            StorageConfirmPhase::ClearFirst {
                count,
                size,
                irreplaceable,
                ..
            } => (
                "Some media can't be downloaded again",
                format!(
                    "Delete {} ({})? {} of them can't be downloaded again from WhatsApp.",
                    pluralize(u64::from(*count), "downloaded file", "downloaded files"),
                    format_file_size(*size),
                    irreplaceable
                ),
                "Continue",
                true,
            ),
            StorageConfirmPhase::ClearSecond {
                count,
                size,
                irreplaceable,
                ..
            } => (
                "Delete media permanently?",
                format!(
                    "{} can't be downloaded again. This will permanently delete {} ({}) from this device.",
                    pluralize(u64::from(*irreplaceable), "file", "files"),
                    pluralize(u64::from(*count), "downloaded file", "downloaded files"),
                    format_file_size(*size)
                ),
                "Delete permanently",
                false,
            ),
        };
    let cancel = el().key("storage-confirm-cancel").child(
        Button::new("Cancel")
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut AppUiState| s.storage_cancel_confirm())
            .build(k),
    );
    let confirm = if next_step {
        el().key("storage-confirm-continue").child(
            Button::new(confirm_label)
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut AppUiState| s.storage_confirm_next())
                .build(k),
        )
    } else {
        el().key("storage-confirm-delete").child(
            Button::new(confirm_label)
                .variant(ButtonVariant::Danger)
                .on_press(|s: &mut AppUiState| s.storage_confirm_delete())
                .build(k),
        )
    };
    let footer = row()
        .w_full()
        .gap(8.0)
        .child(el().grow(1.0))
        .child(cancel)
        .child(confirm);
    Dialog::new("storage-confirm-dialog", title)
        .open(true)
        .width(440.0)
        .fit()
        .body_padded(true)
        .child(
            text(body)
                .font(typo::UI)
                .color(t.text_secondary)
                .wrap_anywhere()
                .w_full(),
        )
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.storage_cancel_confirm())
        .build(k, layer);
}

pub fn storage_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if s.storage.is_open() {
        main_dialog(s, t, layer);
    }
    if s.storage.is_confirming() {
        confirmation_dialog(s, t, layer);
    }
}

