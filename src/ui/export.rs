use rune::{El, FileDialogOptions, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Progress, Spinner};

use crate::domain::ChatId;
use crate::theme::WhatsAppTheme;
use crate::ui::state::{AppUiState, ExportDialogPhase};
use crate::ui::typo;

const DIALOG_WIDTH: f32 = 430.0;

pub fn request_export_chat(s: &mut AppUiState, chat: ChatId) {
    s.request_export_chat(chat);
}

fn save_suggested_name(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    let base: String = if trimmed.is_empty() {
        "chat".to_owned()
    } else {
        trimmed.chars().take(60).collect()
    };
    format!("{base}.zip")
}

fn open_save_dialog(s: &AppUiState, chat: ChatId, include_media: bool, tx: &mut Tx) {
    let title = s
        .chat_by_id(&chat)
        .map(|summary| summary.title.clone())
        .unwrap_or_else(|| "chat".to_owned());
    let options = FileDialogOptions {
        title: "Export chat".into(),
        file_name: Some(save_suggested_name(&title)),
        directory: s.settings.download_dir.clone(),
        ..FileDialogOptions::new()
    }
    .filter("ZIP archive", &["zip"]);
    tx.save_file(options, move |s: &mut AppUiState, result, _tx| {
        if s.is_app_lock_locked()
            || !s.export.is_open()
            || s.export.phase.chat() != Some(&chat)
            || s.is_chat_locked_hidden(&chat)
        {
            return;
        }
        match result {
            Ok(Some(mut path)) => {
                let has_zip_extension = path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"));
                if !has_zip_extension {
                    path.set_extension("zip");
                }
                s.start_chat_export(chat.clone(), include_media, path);
            }
            Ok(None) => {}
            Err(error) => s.push_toast(format!("Couldn't choose where to save: {error}"), true),
        }
    });
}

fn footer(
    t: &WhatsAppTheme,
    cancel_key: &'static str,
    cancel_label: &str,
    cancel: impl Fn(&mut AppUiState) + 'static,
    extra: Vec<El>,
) -> El {
    let mut row = row()
        .w_full()
        .gap(8.0)
        .child(el().grow(1.0))
        .child(
            el().key(cancel_key).child(
                Button::new(cancel_label)
                    .variant(ButtonVariant::Ghost)
                    .on_press(cancel)
                    .build(&t.kit),
            ),
        );
    for item in extra {
        row = row.child(item);
    }
    row
}

pub fn export_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let k = &t.kit;
    match &s.export.phase {
        ExportDialogPhase::Closed => {}
        ExportDialogPhase::LockedWarning { chat } => {
            let name = s
                .chat_by_id(chat)
                .map(|summary| summary.title.clone())
                .unwrap_or_else(|| "this chat".to_owned());
            let body = col().w_full().gap(12.0).child(
                text(format!(
                    "Export \"{name}\"? This chat is locked, but the exported file is not protected. Anyone who opens it can read its messages and media."
                ))
                .font(typo::UI)
                .color(t.text_secondary)
                .wrap_anywhere()
                .w_full(),
            );
            let footer = footer(
                t,
                "export-locked-cancel",
                "Cancel",
                |s: &mut AppUiState| s.cancel_export_dialog(),
                vec![el().key("export-locked-continue").child(
                    Button::new("Continue")
                        .variant(ButtonVariant::Submit)
                        .on_press(|s: &mut AppUiState| s.confirm_locked_export())
                        .build(k),
                )],
            );
            Dialog::new("export-locked-warning", "Export locked chat?")
                .open(true)
                .width(DIALOG_WIDTH)
                .fit()
                .body_padded(true)
                .child(body)
                .footer(footer)
                .on_close(|s: &mut AppUiState| s.cancel_export_dialog())
                .build(k, layer);
        }
        ExportDialogPhase::ScopeChoice { chat } => {
            let chat_id = chat.clone();
            let body = col().w_full().gap(10.0).child(
                text("Include media files that are already downloaded on this computer? View-once and disappearing messages are never exported.")
                    .font(typo::UI)
                    .color(t.text_secondary)
                    .wrap_anywhere()
                    .w_full(),
            );
            let without_chat = chat_id.clone();
            let include_chat = chat_id.clone();
            let without = el().key("export-without-media").child(
                Button::new("Without media")
                    .variant(ButtonVariant::Outline)
                    .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
                        open_save_dialog(s, without_chat.clone(), false, tx);
                    })
                    .build(k),
            );
            let include = el().key("export-include-media").child(
                Button::new("Include media")
                    .variant(ButtonVariant::Submit)
                    .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
                        open_save_dialog(s, include_chat.clone(), true, tx);
                    })
                    .build(k),
            );
            let footer = footer(
                t,
                "export-scope-cancel",
                "Cancel",
                |s: &mut AppUiState| s.cancel_export_dialog(),
                vec![without, include],
            );
            Dialog::new("export-chat-scope", "Export chat")
                .open(true)
                .width(DIALOG_WIDTH)
                .fit()
                .body_padded(true)
                .child(body)
                .footer(footer)
                .on_close(|s: &mut AppUiState| s.cancel_export_dialog())
                .build(k, layer);
        }
        ExportDialogPhase::Exporting {
            export_id: _,
            chat: _,
            done,
            total,
        } => {
            let fraction = (*total > 0).then(|| (*done as f32 / *total as f32).clamp(0.0, 1.0));
            let label = if *total == 0 {
                "Preparing export…".to_owned()
            } else {
                format!("{done} of {total} steps")
            };
            let body = col()
                .w_full()
                .gap(12.0)
                .child(
                    text("Building a ZIP file with chat.txt and downloaded media.")
                        .font(typo::UI)
                        .color(t.text_secondary)
                        .wrap_anywhere()
                        .w_full(),
                )
                .child(
                    el().key("export-progress-bar").w_full().child(
                        Progress::new(fraction)
                            .label(label)
                            .show_value()
                            .height(6.0)
                            .color(t.accent)
                            .track_color(t.separator)
                            .build(k),
                    ),
                );
            let footer = footer(
                t,
                "export-progress-cancel",
                "Cancel",
                |s: &mut AppUiState| s.cancel_export_dialog(),
                Vec::new(),
            );
            Dialog::new("export-progress", "Exporting chat")
                .open(true)
                .width(DIALOG_WIDTH)
                .fit()
                .body_padded(true)
                .child(body)
                .footer(footer)
                .on_close(|s: &mut AppUiState| s.cancel_export_dialog())
                .build(k, layer);
        }
        ExportDialogPhase::Cancelling { .. } => {
            let body = row().w_full().gap(10.0).center_y().child(
                Spinner::new().size(18.0).color(t.accent).build(k),
            ).child(
                text("Cancelling export…")
                    .font(typo::UI)
                    .color(t.text_secondary),
            );
            Dialog::new("export-progress", "Exporting chat")
                .open(true)
                .width(DIALOG_WIDTH)
                .fit()
                .body_padded(true)
                .child(body)
                .build(k, layer);
        }
    }
}
