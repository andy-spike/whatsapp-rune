use super::*;

pub(super) fn post_tab_button(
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

pub(super) fn text_status_editor(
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
        .on_action(|s: &mut AppUiState, _tx| {
            if let Some(dialog) = s.status.status_post_dialog.as_mut() {
                let focused = dialog.text_input.focused;
                dialog.text_input = TextEdit::default();
                dialog.text_input.focused = focused;
            }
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

pub(super) fn open_media_picker(tx: &mut Tx) {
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

pub(super) fn media_status_editor(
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
