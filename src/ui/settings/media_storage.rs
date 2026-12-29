use super::*;
use crate::ui::format::{format_file_size, format_scheduled_time};
use crate::ui::state::DatabaseRecoveryPhase;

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
                    if s.is_app_lock_locked() {
                        return;
                    }
                    let options = FileDialogOptions {
                        title: "Choose download folder".into(),
                        directory: s.settings.download_dir.clone(),
                        ..FileDialogOptions::default()
                    };
                    tx.open_folder(options, |s: &mut AppUiState, result, _tx| {
                        if s.is_app_lock_locked() {
                            return;
                        }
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
    let cache_label = s
        .storage
        .overview
        .as_ref()
        .map(|overview| crate::ui::format::format_file_size(overview.total_cache_bytes))
        .unwrap_or_else(|| {
            if s.storage.overview_load.is_loading() {
                "Calculating…".to_owned()
            } else {
                "—".to_owned()
            }
        });
    let cache_row = row()
        .key("set-media-cache")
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
                .child(text("Media cache").font(BODY).color(t.text))
                .child(
                    text("Photos, videos and other media saved for chats")
                        .font(NOTE)
                        .color(t.text_secondary)
                        .wrap()
                        .w_full(),
                ),
        )
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    text(cache_label)
                        .key("set-media-cache-size")
                        .font(NOTE)
                        .color(t.text_secondary),
                )
                .child(
                    el().key("settings-media-storage-open").child(
                        Button::new("Review storage")
                            .variant(ButtonVariant::Outline)
                            .on_press(|s: &mut AppUiState| s.open_storage())
                            .build(&t.kit),
                    ),
                ),
        );
    let storage = group(
        t,
        "settings-media-storage",
        "Storage",
        vec![
            cache_row,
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
    let cameras = s.calls.cameras.cameras();
    let mut labels: Vec<String> = vec!["Automatic".to_owned()];
    for camera in cameras {
        let name = camera.name.trim();
        let duplicate = cameras
            .iter()
            .filter(|other| other.name.trim() == name)
            .count()
            > 1;
        let short: String = if duplicate {
            camera
                .path
                .rsplit('/')
                .next()
                .map(str::to_owned)
                .unwrap_or_else(|| camera.path.clone())
        } else if name.chars().count() > 22 {
            let mut text: String = name.chars().take(21).collect();
            text.push('…');
            text
        } else {
            name.to_owned()
        };
        labels.push(if short.is_empty() {
            camera.path.clone()
        } else {
            short
        });
    }
    let selected = s
        .settings
        .video_camera
        .as_deref()
        .and_then(|chosen| cameras.iter().position(|camera| camera.path == chosen))
        .map_or(0, |index| index + 1);
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let camera_row = if cameras.is_empty() {
        row()
            .key("settings-camera")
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
                    .child(text("Camera").font(BODY).color(t.text))
                    .child(
                        text(if s.calls.cameras.is_loaded() {
                            "No camera found. Calls use voice instead."
                        } else {
                            "Looking for cameras…"
                        })
                        .font(NOTE)
                        .color(t.text_secondary)
                        .wrap()
                        .w_full(),
                    ),
            )
    } else {
        row()
            .key("settings-camera")
            .w_full()
            .gap(16.0)
            .center_y()
            .child(label_copy(
                t,
                "Camera",
                Some("Camera used for video calls"),
            ))
            .child(
                el().key("settings-camera-picker").child(
                    SegmentedControl::new(&label_refs, Some(selected))
                        .label("Call camera")
                        .width(None)
                        .on_pick(|s: &mut AppUiState, index: usize, _tx| {
                            let chosen = if index == 0 {
                                None
                            } else {
                                s.calls
                                    .cameras
                                    .cameras()
                                    .get(index - 1)
                                    .map(|camera| camera.path.clone())
                            };
                            if s.settings.video_camera != chosen {
                                update_settings(s, |st| st.video_camera = chosen);
                            }
                        })
                        .build(&t.kit),
                ),
            )
    };
    let calls = group(
        t,
        "settings-media-calls",
        "Calls",
        vec![camera_row],
    );
    let recovery = db_recovery_group(s, t);
    col()
        .key("settings-media")
        .w_full()
        .gap(TAB_GAP)
        .child(calls)
        .child(downloads)
        .child(storage)
        .child(recovery)
}

fn db_recovery_group(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let db = &s.settings_ui.db_recovery;
    let phase = db.phase;
    let busy = phase.is_busy();
    let (integrity_note, integrity_color) = if phase == DatabaseRecoveryPhase::CheckingIntegrity {
        ("Checking local message database…".to_owned(), t.text_secondary)
    } else if let Some(health) = &db.health {
        if !health.integrity_ok {
            let detail = match &health.detail {
                Some(extra) if !extra.is_empty() => format!("Issues detected: {extra}"),
                _ => "Issues detected".to_owned(),
            };
            (detail, t.danger)
        } else if let Some(checked_at) = health.last_checked_at {
            (
                format!("Verified OK · {}", format_scheduled_time(checked_at)),
                t.text_secondary,
            )
        } else {
            (
                "Check the local message database for corruption".to_owned(),
                t.text_secondary,
            )
        }
    } else if db.load.is_loading() {
        ("Checking status…".to_owned(), t.text_secondary)
    } else {
        (
            "Check the local message database for corruption".to_owned(),
            t.text_secondary,
        )
    };
    let backup_note = if phase == DatabaseRecoveryPhase::BackingUp {
        "Creating verified backup…".to_owned()
    } else if let Some(health) = &db.health
        && let Some(latest) = health.backups.first()
    {
        let count = health.backups.len();
        let count_label = if count == 1 {
            "1 backup".to_owned()
        } else {
            format!("{count} backups")
        };
        let size_label = format_file_size(latest.size_bytes);
        if latest.created_at > 0 {
            format!(
                "{count_label} · Latest: {} ({}, {size_label})",
                latest.file_name,
                format_scheduled_time(latest.created_at),
            )
        } else {
            format!("{count_label} · Latest: {} ({size_label})", latest.file_name)
        }
    } else {
        "Automatic daily backups enabled".to_owned()
    };
    let integrity_row = row()
        .key("set-db-integrity")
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
                .child(text("Database integrity").font(BODY).color(t.text))
                .child(
                    text(integrity_note)
                        .key("set-db-integrity-status")
                        .font(NOTE)
                        .color(integrity_color)
                        .wrap()
                        .w_full(),
                ),
        )
        .child(
            el().key("set-db-integrity-check").child(
                Button::new(if phase == DatabaseRecoveryPhase::CheckingIntegrity {
                    "Checking…"
                } else {
                    "Check integrity"
                })
                .variant(ButtonVariant::Outline)
                .disabled(busy)
                .on_press(|s: &mut AppUiState| {
                    let _ = s.settings_step(SettingsEvent::CheckDatabaseIntegrity);
                })
                .build(&t.kit),
            ),
        );
    let backups_row = row()
        .key("set-db-backups")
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
                .child(text("Backups").font(BODY).color(t.text))
                .child(
                    text(backup_note)
                        .key("set-db-backups-status")
                        .font(NOTE)
                        .color(t.text_secondary)
                        .wrap()
                        .w_full(),
                ),
        )
        .child(
            el().key("set-db-backup-now").child(
                Button::new(if phase == DatabaseRecoveryPhase::BackingUp {
                    "Backing up…"
                } else {
                    "Back up now"
                })
                .variant(ButtonVariant::Outline)
                .disabled(busy)
                .on_press(|s: &mut AppUiState| {
                    let _ = s.settings_step(SettingsEvent::CreateDatabaseBackup);
                })
                .build(&t.kit),
            ),
        );
    let reset_row = row()
        .key("set-db-reset-session")
        .w_full()
        .gap(16.0)
        .center_y()
        .child(label_copy(
            t,
            "Reset WhatsApp session",
            Some("Re-link this device if syncing gets stuck. Your local chats stay on this computer."),
        ))
        .child(
            el().key("set-db-reset-session-open").child(
                Button::new("Reset session…")
                    .variant(ButtonVariant::Outline)
                    .on_press(|s: &mut AppUiState| {
                        let _ = s.settings_step(SettingsEvent::RequestResetSession);
                    })
                    .build(&t.kit),
            ),
        );
    group(
        t,
        "settings-db-recovery",
        "Database & Recovery",
        vec![integrity_row, backups_row, reset_row],
    )
}

pub(super) fn reset_session_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    if !s.settings_ui.db_recovery.confirm_reset_session.is_open() {
        return;
    }
    let body = text(
        "This unlinks the current WhatsApp session so you can re-link this device. \
         Your local chats and media stay on this computer.",
    )
    .font(BODY)
    .color(t.text_secondary)
    .wrap()
    .w_full();
    let footer = row()
        .w_full()
        .gap(8.0)
        .child(el().grow(1.0))
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| {
                    let _ = s.settings_step(SettingsEvent::CancelResetSession);
                })
                .build(&t.kit)
                .key("settings-reset-session-cancel"),
        )
        .child(
            Button::new("Reset session")
                .variant(ButtonVariant::Danger)
                .on_press(|s: &mut AppUiState| {
                    let _ = s.settings_step(SettingsEvent::ConfirmResetSession);
                })
                .build(&t.kit)
                .key("settings-reset-session-confirm"),
        );
    Dialog::new("settings-reset-session-dialog", "Reset WhatsApp session?")
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| {
            let _ = s.settings_step(SettingsEvent::CancelResetSession);
        })
        .build(&t.kit, layer);
}
