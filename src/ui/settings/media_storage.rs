use super::*;

pub(super) fn media(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let autodl = s.settings.auto_download_images;
    let dir_label = s
        .settings
        .download_dir
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "Default".to_owned());
    let mut dir_buttons = row().gap(8.0).center_y().child(
        el().key("set-download-dir-choose").child(
            Button::new("Choose folder…")
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut AppUiState, tx: &mut Tx| {
                    let options = FileDialogOptions {
                        title: "Choose download folder".into(),
                        directory: s.settings.download_dir.clone(),
                        ..FileDialogOptions::default()
                    };
                    tx.open_folder(options, |s: &mut AppUiState, result, _tx| {
                        if let Ok(Some(path)) = result {
                            update_settings(s, |st| st.download_dir = Some(path));
                        }
                    });
                })
                .build(&t.kit),
        ),
    );
    if s.settings.download_dir.is_some() {
        dir_buttons = dir_buttons.child(
            el().key("set-download-dir-reset").child(
                Button::new("Reset")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppUiState| {
                        update_settings(s, |st| st.download_dir = None);
                    })
                    .build(&t.kit),
            ),
        );
    }
    let downloads = group(
        t,
        "settings-media-downloads",
        "Automatic downloads",
        vec![
            setting_row(
                t,
                "set-autodl",
                "Auto-download media",
                Some("Download media automatically as it arrives or scrolls into view"),
                Toggle::new(autodl).on_toggle(|s: &mut AppUiState| {
                    update_settings(s, |st| st.auto_download_images = !st.auto_download_images)
                }),
            ),
            setting_row(
                t,
                "set-autodl-photos",
                "Photos",
                Some("Download photos automatically"),
                Toggle::new(autodl && s.settings.auto_download_photos)
                    .disabled(!autodl)
                    .on_toggle(|s: &mut AppUiState| {
                        if s.settings.auto_download_images {
                            update_settings(s, |st| {
                                st.auto_download_photos = !st.auto_download_photos;
                            });
                        }
                    }),
            ),
            setting_row(
                t,
                "set-autodl-audio",
                "Voice messages & audio",
                Some("Download voice notes and audio files automatically"),
                Toggle::new(autodl && s.settings.auto_download_audio)
                    .disabled(!autodl)
                    .on_toggle(|s: &mut AppUiState| {
                        if s.settings.auto_download_images {
                            update_settings(s, |st| {
                                st.auto_download_audio = !st.auto_download_audio;
                            });
                        }
                    }),
            ),
            setting_row(
                t,
                "set-autodl-videos",
                "Videos & GIFs",
                Some("Download videos and GIFs automatically"),
                Toggle::new(autodl && s.settings.auto_download_videos)
                    .disabled(!autodl)
                    .on_toggle(|s: &mut AppUiState| {
                        if s.settings.auto_download_images {
                            update_settings(s, |st| {
                                st.auto_download_videos = !st.auto_download_videos;
                            });
                        }
                    }),
            ),
            setting_row(
                t,
                "set-autodl-docs",
                "Documents",
                Some("Download documents automatically"),
                Toggle::new(autodl && s.settings.auto_download_documents)
                    .disabled(!autodl)
                    .on_toggle(|s: &mut AppUiState| {
                        if s.settings.auto_download_images {
                            update_settings(s, |st| {
                                st.auto_download_documents = !st.auto_download_documents;
                            });
                        }
                    }),
            ),
        ],
    );
    let storage = group(
        t,
        "settings-media-storage",
        "Storage",
        vec![
            row()
                .key("set-download-dir")
                .w_full()
                .gap(16.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(2.0)
                        .a11y_hidden()
                        .child(text("Download folder").font(BODY).color(t.text))
                        .child(
                            text(dir_label)
                                .key("set-download-dir-value")
                                .font(NOTE)
                                .color(t.text_secondary)
                                .truncate()
                                .w_full(),
                        ),
                )
                .child(dir_buttons),
        ],
    );
    col()
        .key("settings-media")
        .w_full()
        .gap(TAB_GAP)
        .child(downloads)
        .child(storage)
}
