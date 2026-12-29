use super::*;

pub fn waveform_heights(waveform: &[u8], bars: usize, seed: &str) -> Vec<f32> {
    if bars == 0 {
        return Vec::new();
    }
    if waveform.is_empty() {
        let h = fnv1a(seed);
        let phase = (h % 628) as f32 / 100.0;
        return (0..bars)
            .map(|i| {
                let x = i as f32;
                let jitter = ((h.rotate_left(i as u32 * 7) & 0xff) as f32) / 255.0;
                let wave =
                    0.5 + 0.3 * (x * 0.45 + phase).sin() + 0.2 * (x * 1.3 + phase * 2.0).sin();
                (0.18 + 0.62 * wave.clamp(0.0, 1.0) * (0.55 + 0.45 * jitter)).clamp(0.12, 1.0)
            })
            .collect();
    }
    (0..bars)
        .map(|i| {
            let a = i * waveform.len() / bars;
            let b = ((i + 1) * waveform.len() / bars)
                .max(a + 1)
                .min(waveform.len());
            let peak = waveform[a..b].iter().copied().max().unwrap_or(0);
            (f32::from(peak.min(100)) / 100.0).max(0.1)
        })
        .collect()
}

fn audio_play_button(
    msg: &MessageItem,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    ready: bool,
    playing: bool,
    ptt: bool,
) -> El {
    let key = format!("audio-play/{}", msg.id);
    let ink = if ptt { t.accent } else { t.warning };
    let fill = ink.alpha(if playing { 0.28 } else { 0.16 });
    match &media.status {
        MediaStatus::Downloading(_) => el()
            .key(key)
            .size(44.0, 44.0)
            .radius(22.0)
            .center()
            .fill(fill)
            .label("Downloading")
            .child(Spinner::new().size(18.0).color(ink).build(&t.kit)),
        _ if ready => {
            let glyph = if playing { &PAUSE_ICON } else { &PLAY_ICON };
            icon_disc(
                key,
                44.0,
                if playing { "Pause" } else { "Play" },
                glyph,
                22.0,
                ink,
            )
            .fill(fill)
            .on_press(toggle_playback(msg))
        }
        MediaStatus::Failed(_) => {
            icon_disc(key, 44.0, "Retry download", &RETRY_ICON, 18.0, t.danger)
                .fill(t.danger.alpha(0.14))
                .on_press(download_and_play(msg))
        }
        MediaStatus::Unavailable => icon_disc(
            key,
            44.0,
            "Media unavailable · Retry",
            &RETRY_ICON,
            18.0,
            t.text_secondary,
        )
        .fill(t.text.alpha(0.08))
        .on_press(download_and_play(msg)),
        MediaStatus::Deleted => icon_disc(
            key,
            44.0,
            "Download again",
            &DOWNLOAD_ICON,
            18.0,
            ink,
        )
        .fill(fill)
        .on_press(download_and_play(msg)),
        MediaStatus::DeletedPermanently => icon_disc(
            key,
            44.0,
            "Media deleted",
            &glyphs::WARNING,
            18.0,
            t.text_secondary,
        )
        .fill(t.text.alpha(0.08)),
        _ if ptt => icon_disc(key, 44.0, "Play", &PLAY_ICON, 22.0, ink)
            .fill(fill)
            .on_press(download_and_play(msg)),
        _ => icon_disc(key, 44.0, "Download and play", &DOWNLOAD_ICON, 18.0, ink)
            .fill(fill)
            .on_press(download_and_play(msg)),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn audio_card(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    duration: Option<u32>,
    ptt: bool,
    waveform: &[u8],
    card_w: f32,
    footer: El,
) -> El {
    let is_active = s.audio.is_playing_target(&msg.chat_id, &msg.id);
    let playing = is_active && !s.audio.is_paused();
    let ready = ready_path(s, media).is_some();
    let button = audio_play_button(msg, t, media, ready, playing, ptt);

    let tint = if is_active {
        t.accent
    } else if ready {
        t.text_secondary.alpha(0.8)
    } else {
        t.text_secondary.alpha(0.45)
    };
    let bars = ((card_w - 54.0).max(54.0) / WAVE_PITCH).floor() as usize;
    let bars = bars.clamp(12, WAVE_BARS);
    let filled_bars = if is_active {
        ((s.audio.progress().clamp(0.0, 1.0)) * bars as f32).round() as usize
    } else {
        0
    };
    let mut wave = row()
        .key(format!("audio-wave/{}", msg.id))
        .w_full()
        .h(28.0)
        .justify_between()
        .center_y();
    for (i, amp) in waveform_heights(waveform, bars, msg.id.as_str())
        .into_iter()
        .enumerate()
    {
        let bar_fill = if is_active && i < filled_bars {
            t.accent
        } else if is_active {
            t.text_secondary.alpha(0.35)
        } else {
            tint
        };
        wave = wave.child(el().w(2.5).h(3.0 + 23.0 * amp).radius(1.25).fill(bar_fill));
    }
    if ready {
        let wave_chat = msg.chat_id.clone();
        let wave_id = msg.id.clone();
        wave = wave
            .role("slider")
            .label("Seek audio")
            .cursor(rune::Cursor::Pointer)
            .on_drag(
                move |s: &mut AppUiState, d: &mut rune::Drag, _tx: &mut Tx| {
                    if d.w <= 0.0 || matches!(d.phase, rune::Phase::Up) {
                        return;
                    }
                    let fraction = (d.x / d.w).clamp(0.0, 1.0);
                    let target = (wave_chat.clone(), wave_id.clone());
                    if s.audio.is_playing_target(&target.0, &target.1) {
                        s.seek_audio(fraction);
                    } else if s.message(&target.0, &target.1).is_some_and(|m| {
                        m.kind
                            .media()
                            .is_some_and(|media| media.status == MediaStatus::Ready)
                    }) {
                        s.start_playback(target);
                        s.seek_audio(fraction);
                    }
                },
            );
    }

    let length = if is_active {
        let elapsed = format_duration(s.audio.position_secs() as u32);
        match duration {
            Some(total) => format!("{elapsed} / {}", format_duration(total)),
            None => elapsed,
        }
    } else {
        duration
            .map(format_duration)
            .unwrap_or_else(|| "--:--".into())
    };
    let meta_label = match media.size_bytes {
        Some(size) if !ready && !ptt => format!("{length} · {}", format_file_size(size)),
        _ => length,
    };
    let meta = text(meta_label).font(META).color(t.bubble_meta);

    let mut meta_row = row().w_full().gap(4.0).center_y();
    if ptt {
        meta_row = meta_row.child(icon(&glyphs::MIC, 12.0).color(t.accent));
    }
    let mut meta_row = meta_row.child(meta);
    if is_active {
        meta_row = meta_row.child(
            el().key(format!("audio-speed/{}", msg.id))
                .role("button")
                .label("Playback speed")
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .h(18.0)
                .px(6.0)
                .radius(9.0)
                .center()
                .fill(t.accent.alpha(0.14))
                .on_press(|s: &mut AppUiState| s.cycle_audio_speed())
                .child(
                    text(format!("{}x", s.audio.speed))
                        .font(META)
                        .color(t.accent_ink),
                ),
        );
    }

    let meta_row = meta_row.child(el().grow(1.0)).child(footer);

    row()
        .key(format!("audio/{}", msg.id))
        .w(card_w)
        .gap(10.0)
        .center_y()
        .child(button)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(3.0)
                .child(wave)
                .child(meta_row),
        )
}

pub fn extension_badge(file_name: &str, mime: &str) -> String {
    let from_name = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty());
    let from_mime = mime
        .split('/')
        .nth(1)
        .filter(|sub| *sub != "octet-stream")
        .map(|sub| sub.rsplit(['.', '-', '+']).next().unwrap_or(sub))
        .filter(|e| !e.is_empty());
    from_name
        .or(from_mime)
        .map(|e| e.chars().take(4).collect::<String>().to_ascii_uppercase())
        .unwrap_or_else(|| "FILE".into())
}

fn save_document_file(
    chat_id: ChatId,
    source: PathBuf,
    file_name: String,
    s: &mut AppUiState,
    tx: &mut Tx,
) {
    let save_name = Path::new(&file_name)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .or_else(|| {
            source
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .filter(|name| !name.is_empty())
        })
        .unwrap_or_else(|| "file".to_owned());
    let options = FileDialogOptions {
        title: "Save file".into(),
        directory: s.settings.download_dir.clone(),
        file_name: Some(save_name),
        ..FileDialogOptions::default()
    };
    tx.save_file(options, move |s: &mut AppUiState, result, _tx| {
        if s.is_app_lock_locked() || s.is_chat_locked_hidden(&chat_id) {
            return;
        }
        match result {
            Ok(Some(dest)) => {
                if dest == source {
                    s.push_toast("Choose a different file name or folder", true);
                    return;
                }
                s.push_toast(format!("Saving {file_name}…"), false);
                spawn_media_copy(source, dest);
            }
            Ok(None) => {}
            Err(error) => s.push_toast(format!("Couldn't save file: {error}"), true),
        }
    });
}

pub(super) fn document_card(
    s: &AppUiState,
    msg: &MessageItem,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    file_name: &str,
    card_w: f32,
) -> El {
    let ext = extension_badge(file_name, &media.mime_type);
    let mut meta = Vec::new();
    if matches!(media.status, MediaStatus::Unavailable) {
        meta.push("Unavailable".to_owned());
    } else if media.status == MediaStatus::Deleted {
        meta.push("Download again".to_owned());
    } else if media.status == MediaStatus::DeletedPermanently {
        meta.push("Media deleted".to_owned());
    }
    if let Some(size) = media.size_bytes {
        meta.push(format_file_size(size));
    }
    meta.push(ext.clone());
    let ready = ready_path(s, media).cloned();
    let disc_fill = t.text.alpha(if t.dark { 0.08 } else { 0.06 });
    let action_btn = |key: String, label: &str, glyph: &'static Icon, color: Color| {
        icon_disc(key, 32.0, label, glyph, 16.0, color)
            .fill(disc_fill)
            .hover(t.tok.hover)
            .press(t.tok.press)
    };
    let trailing = match &media.status {
        MediaStatus::Downloading(_) => el()
            .key(format!("media-loading/{}", msg.id))
            .size(32.0, 32.0)
            .radius(16.0)
            .center()
            .fill(disc_fill)
            .label("Downloading")
            .child(
                Spinner::new()
                    .size(14.0)
                    .color(t.text_secondary)
                    .build(&t.kit),
            ),
        _ if ready.is_some() => {
            let path = ready.clone().unwrap_or_default();
            let open_path = path.clone();
            let save_chat_id = msg.chat_id.clone();
            let save_path = path;
            let save_name = file_name.to_owned();
            let open_btn = row()
                .key(format!("document-open/{}", msg.id))
                .role("button")
                .label(format!("Open {file_name}"))
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .grow(1.0)
                .w(0.0)
                .h(30.0)
                .center()
                .radius(8.0)
                .fill(t.accent.alpha(if t.dark { 0.16 } else { 0.12 }))
                .hover(t.accent.alpha(if t.dark { 0.24 } else { 0.18 }))
                .press(t.accent.alpha(if t.dark { 0.32 } else { 0.24 }))
                .on_press(move |s: &mut AppUiState| open_external(s, &open_path))
                .child(text("Open").font(PILL).color(t.accent_ink));
            let save_btn = row()
                .key(format!("document-save/{}", msg.id))
                .role("button")
                .label(format!("Download {file_name}"))
                .help("Save as…")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .grow(1.0)
                .w(0.0)
                .h(30.0)
                .gap(6.0)
                .center()
                .radius(8.0)
                .fill(disc_fill)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
                    save_document_file(
                        save_chat_id.clone(),
                        save_path.clone(),
                        save_name.clone(),
                        s,
                        tx,
                    );
                })
                .child(icon(&DOWNLOAD_ICON, 14.0).color(t.text_secondary))
                .child(
                    text("Save as…")
                        .font(PILL)
                        .color(t.text_secondary)
                        .a11y_hidden(),
                );
            row()
                .key(format!("document-actions/{}", msg.id))
                .w_full()
                .center_y()
                .gap(8.0)
                .child(open_btn)
                .child(save_btn)
        }
        MediaStatus::Failed(_) => action_btn(
            format!("media-retry/{}", msg.id),
            "Retry download",
            &RETRY_ICON,
            t.danger,
        )
        .on_press(download(msg)),
        MediaStatus::Unavailable => action_btn(
            format!("media-retry/{}", msg.id),
            "Retry download",
            &RETRY_ICON,
            t.text_secondary,
        )
        .on_press(download(msg)),
        MediaStatus::Deleted => action_btn(
            format!("media-download/{}", msg.id),
            "Download again",
            &DOWNLOAD_ICON,
            t.accent,
        )
        .on_press(download(msg)),
        MediaStatus::DeletedPermanently => el()
            .key(format!("media-deleted/{}", msg.id))
            .h(28.0)
            .px(8.0)
            .center()
            .child(
                text("Media deleted")
                    .font(PILL)
                    .color(t.text_secondary),
            ),
        _ => action_btn(
            format!("media-download/{}", msg.id),
            "Download",
            &DOWNLOAD_ICON,
            t.text_secondary,
        )
        .on_press(download(msg)),
    };
    let badge = col()
        .size(38.0, 46.0)
        .radius(8.0)
        .center()
        .gap(1.0)
        .fill(t.accent.alpha(if t.dark { 0.16 } else { 0.12 }))
        .child(icon(&DOCUMENT_ICON, 18.0).color(t.accent_ink))
        .child(text(ext).font(BADGE).color(t.accent_ink));
    let info = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(3.0)
        .child(
            text(file_name.to_owned())
                .font(FILE_NAME)
                .color(t.text)
                .truncate_middle(),
        )
        .child(text(meta.join(" · ")).font(META).color(t.bubble_meta));
    let mut main = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(10.0)
        .center_y()
        .child(badge)
        .child(info);
    let is_ready = ready.is_some();
    if let Some(path) = ready {
        let open_label = format!("Open {file_name}");
        main = main
            .role("button")
            .label(open_label)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut AppUiState| open_external(s, &path));
    }
    let fill = t.text.alpha(if t.dark { 0.07 } else { 0.05 });
    if is_ready {
        return col()
            .key(format!("document/{}", msg.id))
            .w(card_w)
            .gap(9.0)
            .padding(9.0)
            .radius(FRAME_RADIUS)
            .fill(fill)
            .child(main.w_full())
            .child(trailing);
    }
    row()
        .key(format!("document/{}", msg.id))
        .w(card_w)
        .gap(12.0)
        .center_y()
        .py(9.0)
        .pl(9.0)
        .pr(12.0)
        .radius(FRAME_RADIUS)
        .fill(fill)
        .child(main)
        .child(trailing)
}

fn end_recording(s: &mut AppUiState, action: VoiceRecordingAction) {
    s.audio_step(AudioEvent::RecordingEnd(action));
}

fn voice_view_once_toggle(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let on = s.audio.recording.view_once;
    let ink = if on { t.on_accent } else { t.text_secondary };
    el().key(VOICE_VIEW_ONCE_KEY)
        .size(32.0, 32.0)
        .radius(16.0)
        .center()
        .fill(if on {
            t.accent
        } else {
            t.text.alpha(0.08)
        })
        .border(1.0, if on { t.accent } else { t.separator })
        .role("checkbox")
        .label("View once")
        .help("View once")
        .checked(on)
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(|s: &mut AppUiState| {
            s.audio_step(AudioEvent::RecordingToggleViewOnce);
        })
        .child(
            text("1")
                .font(typo::CAPTION_STRONG)
                .color(if on { t.on_accent } else { ink }),
        )
}

pub fn voice_recording_bar(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let paused = s.audio.recording.is_paused();
    let cancel = icon_disc(
        VOICE_CANCEL_KEY,
        40.0,
        "Cancel recording",
        &TRASH_ICON,
        20.0,
        t.danger,
    )
    .on_press(|s: &mut AppUiState| end_recording(s, VoiceRecordingAction::Cancel));

    let timer = text(format_duration(
        s.audio.recording.elapsed_secs.max(0.0) as u32
    ))
    .key("voice-time")
    .font(TIMER)
    .color(t.text);

    let view_once = voice_view_once_toggle(s, t);

    let send = icon_disc(
        VOICE_SEND_KEY,
        44.0,
        "Send voice message",
        &SEND_ICON,
        20.0,
        t.on_accent,
    )
    .fill(t.accent)
    .on_press(|s: &mut AppUiState| end_recording(s, VoiceRecordingAction::Send));

    let mut bar = row()
        .key(VOICE_BAR_KEY)
        .w_full()
        .h(62.0)
        .px(14.0)
        .gap(14.0)
        .center_y()
        .fill(t.header)
        .child(cancel);
    if paused {
        let preview_playing = s.audio.recording.preview_is_playing();
        let preview = icon_disc(
            VOICE_PREVIEW_KEY,
            40.0,
            if preview_playing {
                "Pause preview"
            } else {
                "Play preview"
            },
            if preview_playing {
                &PAUSE_ICON
            } else {
                &PLAY_ICON
            },
            18.0,
            t.accent,
        )
        .fill(t.accent.alpha(0.16))
        .on_press(|s: &mut AppUiState| {
            s.audio_step(AudioEvent::RecordingPreviewToggle);
        });
        let progress = el()
            .key("voice-preview-progress")
            .grow(1.0)
            .shrink()
            .h(6.0)
            .radius(3.0)
            .fill(t.text.alpha(0.10))
            .child(
                el().w_frac(s.audio.recording.preview_progress.clamp(0.0, 1.0))
                    .h_full()
                    .radius(3.0)
                    .fill(t.accent),
            );
        let resume = icon_disc(
            VOICE_RESUME_KEY,
            40.0,
            "Resume recording",
            &glyphs::MIC,
            18.0,
            t.accent,
        )
        .fill(t.accent.alpha(0.16))
        .on_press(|s: &mut AppUiState| {
            s.audio_step(AudioEvent::RecordingResumeRequest);
        });
        bar = bar
            .child(preview)
            .child(row().gap(8.0).center_y().child(timer))
            .child(progress)
            .child(view_once)
            .child(resume)
            .child(send);
    } else {
        let dot = el()
            .size(22.0, 22.0)
            .center()
            .child(
                el().absolute(0.0, 0.0)
                    .size(22.0, 22.0)
                    .radius(11.0)
                    .fill(t.danger.alpha(0.28))
                    .live_scale(&s.audio.recording.level),
            )
            .child(
                el().key("voice-dot")
                    .size(10.0, 10.0)
                    .radius(5.0)
                    .fill(t.danger)
                    .looping(LoopSpec::opacity(1.2, 0.0, 0.3, 1.0)),
            );
        let meter = el()
            .key("voice-level")
            .grow(1.0)
            .shrink()
            .h(6.0)
            .radius(3.0)
            .fill(t.text.alpha(0.10))
            .child(
                el().w_full()
                    .h_full()
                    .radius(3.0)
                    .fill(t.accent)
                    .origin(0.0, 0.5)
                    .live_w_frac(&s.audio.recording.level),
            );
        let pause = icon_disc(
            VOICE_PAUSE_KEY,
            40.0,
            "Pause recording",
            &PAUSE_ICON,
            18.0,
            t.text_secondary,
        )
        .fill(t.text.alpha(0.10))
        .on_press(|s: &mut AppUiState| {
            s.audio_step(AudioEvent::RecordingPauseRequest);
        });
        bar = bar
            .child(row().gap(8.0).center_y().child(dot).child(timer))
            .child(meter)
            .child(view_once)
            .child(pause)
            .child(send);
    }
    bar
}
