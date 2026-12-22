use super::*;

fn overlay_button(
    key: String,
    label: impl Into<String>,
    glyph: &'static Icon,
    size: f32,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    let glyph_size = (size * 0.5).round();
    let label = label.into();
    el().key(key)
        .size(size, size)
        .radius(size / 2.0)
        .center()
        .fill(Color::BLACK.alpha(0.55))
        .role("button")
        .label(label.clone())
        .help(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(Color::BLACK.alpha(0.72))
        .press(Color::BLACK.alpha(0.84))
        .on_press(on_press)
        .child(icon(glyph, glyph_size).color(Color::WHITE))
}

fn toggle_video_action(
    msg: &MessageItem,
    path: PathBuf,
    is_gif: bool,
) -> impl Fn(&mut AppUiState) + 'static {
    let chat_id = msg.chat_id.clone();
    let message_id = msg.id.clone();
    move |s: &mut AppUiState| {
        s.toggle_inline_video(chat_id.clone(), message_id.clone(), path.clone(), is_gif);
    }
}

pub(super) fn open_video_lightbox_action(
    msg: &MessageItem,
    path: PathBuf,
) -> impl Fn(&mut AppUiState) + 'static {
    let msg = msg.clone();
    move |s: &mut AppUiState| {
        let state = VideoLightboxState::for_message(&msg, path.clone());
        s.open_video_lightbox(state);
    }
}

fn external_video_action(path: PathBuf) -> impl Fn(&mut AppUiState) + 'static {
    move |s: &mut AppUiState| open_external(s, &path)
}

pub(super) fn video_poster_source(s: &AppUiState, media: &MediaMeta) -> Option<PathBuf> {
    if let Some(thumbnail) = media.thumbnail_path.as_ref() {
        return Some(thumbnail.clone());
    }
    let cache_dir = s.media.media_cache_dir.as_ref()?;
    let local = ready_path(s, media)?;
    let poster = crate::media::video_poster_cache_path(cache_dir, local);
    crate::ui::widgets::path_is_file_cached(&poster).then_some(poster)
}

fn video_display_size(media: &MediaMeta, image: Option<&Image>, max_w: f32) -> (f32, f32) {
    let known = natural_size(media, image);
    let natural = known.or(Some((16.0, 9.0)));
    fit_box(
        natural.map(|(w, h)| {
            let k = max_w / w;
            (w * k, h * k)
        }),
        (max_w, IMAGE_MAX.1),
        (VIDEO_MIN.0.min(max_w), VIDEO_MIN.1),
    )
}

pub(super) fn gif_frame(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    scale: f32,
    max_w: f32,
) -> El {
    let media_w = max_w.max(140.0);
    let ready = ready_path(s, media).cloned();
    let active = s
        .media
        .video_playback
        .status()
        .filter(|status| status.chat_id == msg.chat_id && status.message_id == msg.id);
    let playing = active.as_ref().is_some_and(|status| status.playing);
    let loading = s.video_is_loading(&msg.chat_id, &msg.id);
    let frame_image = if active.is_some() {
        s.media.video_playback.current_frame_image()
    } else {
        s.media
            .inline_gif_cache
            .preview_image(&msg.chat_id, &msg.id)
    };
    if let Some(image) = &frame_image {
        s.pin_image(image);
    }
    let thumbnail = if frame_image.is_none() {
        media
            .thumbnail_path
            .as_ref()
            .and_then(|path| load_image_scaled(s, path, media_w.max(IMAGE_MAX.1), scale))
    } else {
        None
    };
    let displayed = frame_image.as_ref().or(thumbnail.as_ref());
    let size = video_display_size(media, displayed, max_w);
    let mut tile = frame(t, format!("media/{}", msg.id), size).fill(Color::BLACK.alpha(0.82));
    if let Some(image) = displayed {
        let layer = if ready.is_some() {
            photo_layer(image, SurfaceFit::Fit)
        } else {
            blurred_layer(image, SurfaceFit::Fit)
        };
        tile = tile.child(layer).child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(Color::BLACK.alpha(if ready.is_some() { 0.10 } else { 0.28 })),
        );
    } else if ready.is_some() {
        tile = tile.child(icon(&IMAGE_ICON, 36.0).color(Color::WHITE.alpha(0.7)));
    }
    if let Some(path) = ready {
        let toggle = toggle_video_action(msg, path.clone(), true);
        tile = tile.child(
            el().key(format!("video-play-{}", msg.id))
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .role("button")
                .label(if playing { "Pause GIF" } else { "Play GIF" })
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .on_press(toggle),
        );
        tile = tile.child(gif_badge(&msg.id));
        if loading {
            tile = tile.child(
                el().absolute(0.0, 0.0).w_full().h_full().center().child(
                    el().size(40.0, 40.0)
                        .radius(20.0)
                        .center()
                        .fill(Color::BLACK.alpha(0.5))
                        .child(Spinner::new().size(18.0).color(Color::WHITE).build(&t.kit)),
                ),
            );
        }
        let lightbox = open_video_lightbox_action(msg, path.clone());
        tile = tile.child(
            overlay_button(
                format!("video-expand-{}", msg.id),
                "Open GIF in player",
                &EXPAND_ICON,
                30.0,
                lightbox,
            )
            .pin(None, Some(8.0), Some(8.0), None),
        );
        let external = external_video_action(path);
        tile = tile.child(
            overlay_button(
                format!("video-external-{}", msg.id),
                "Open GIF externally",
                &OPEN_EXTERNAL_ICON,
                30.0,
                external,
            )
            .pin(None, None, Some(8.0), Some(8.0)),
        );
    } else {
        if let Some(overlay) = status_overlay(s, msg, t, media, displayed.is_some(), false) {
            if displayed.is_some() {
                tile = tile.child(
                    el().absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .fill(Color::BLACK.alpha(0.28)),
                );
            }
            tile = tile.child(overlay);
        }
        if matches!(
            media.status,
            MediaStatus::NotDownloaded
                | MediaStatus::Failed(_)
                | MediaStatus::Unavailable
                | MediaStatus::Deleted
        ) {
            tile = tile
                .role("button")
                .label(if media.status == MediaStatus::Deleted {
                    "Download again"
                } else {
                    "Download GIF"
                })
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .on_press(download(msg));
        }
    }
    tile
}

pub(super) fn video_frame(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    duration: Option<u32>,
    scale: f32,
    max_w: f32,
) -> El {
    let media_w = max_w.max(140.0);
    let ready = ready_path(s, media).cloned();
    let active = s
        .media
        .video_playback
        .status()
        .filter(|status| status.chat_id == msg.chat_id && status.message_id == msg.id);
    let playing = active.as_ref().is_some_and(|status| status.playing);
    let muted = active.as_ref().is_some_and(|status| status.muted);
    let loading = s.video_is_loading(&msg.chat_id, &msg.id);
    let frame_image = if active.is_some() {
        s.media.video_playback.current_frame_image()
    } else {
        None
    };
    if let Some(image) = &frame_image {
        s.pin_image(image);
    }
    let poster = if frame_image.is_none() {
        video_poster_source(s, media)
            .as_ref()
            .and_then(|path| load_image_scaled(s, path, media_w.max(IMAGE_MAX.1), scale))
    } else {
        None
    };
    let displayed = frame_image.as_ref().or(poster.as_ref());
    let size = video_display_size(media, displayed, max_w);
    let mut tile = frame(t, format!("media/{}", msg.id), size).fill(Color::BLACK.alpha(0.82));
    if let Some(image) = displayed {
        let layer = if ready.is_some() {
            photo_layer(image, SurfaceFit::Fit)
        } else {
            blurred_layer(image, SurfaceFit::Fit)
        };
        tile = tile.child(layer).child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(Color::BLACK.alpha(if ready.is_some() { 0.16 } else { 0.28 })),
        );
    } else if ready.is_some() {
        tile = tile.child(icon(&VIDEO_ICON, 38.0).color(Color::WHITE.alpha(0.72)));
    }
    let Some(path) = ready else {
        if let Some(overlay) = status_overlay(s, msg, t, media, displayed.is_some(), false) {
            if displayed.is_some() {
                tile = tile.child(
                    el().absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .fill(Color::BLACK.alpha(0.28)),
                );
            }
            tile = tile.child(overlay);
        }
        return if matches!(
            media.status,
            MediaStatus::NotDownloaded
                | MediaStatus::Failed(_)
                | MediaStatus::Unavailable
                | MediaStatus::Deleted
        ) {
            tile.role("button")
                .label(if media.status == MediaStatus::Deleted {
                    "Download again"
                } else {
                    "Download video"
                })
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .on_press(download(msg))
        } else {
            tile
        };
    };
    let toggle = toggle_video_action(msg, path.clone(), false);
    let lightbox = open_video_lightbox_action(msg, path.clone());
    let external = external_video_action(path.clone());
    match &active {
        None => {
            let center = if loading {
                el().key(format!("video-play-{}", msg.id))
                    .size(52.0, 52.0)
                    .radius(26.0)
                    .center()
                    .fill(Color::BLACK.alpha(0.5))
                    .border(1.5, Color::WHITE.alpha(0.85))
                    .role("button")
                    .label("Preparing video")
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .on_press(toggle)
                    .child(Spinner::new().size(20.0).color(Color::WHITE).build(&t.kit))
            } else {
                el().key(format!("video-play-{}", msg.id))
                    .size(52.0, 52.0)
                    .radius(26.0)
                    .center()
                    .fill(Color::BLACK.alpha(0.5))
                    .border(1.5, Color::WHITE.alpha(0.85))
                    .role("button")
                    .label("Play video")
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .hover(Color::BLACK.alpha(0.72))
                    .press(Color::BLACK.alpha(0.84))
                    .on_press(toggle)
                    .child(icon(&PLAY_ICON, 24.0).color(Color::WHITE).ml(3.0))
            };
            tile = tile.child(center);
            if let Some(secs) = duration {
                tile = tile.child(
                    row()
                        .pin(Some(8.0), None, None, Some(8.0))
                        .h(20.0)
                        .px(7.0)
                        .gap(4.0)
                        .center_y()
                        .radius(10.0)
                        .fill(Color::BLACK.alpha(0.55))
                        .child(icon(&PLAY_ICON, 9.0).color(Color::WHITE))
                        .child(text(format_duration(secs)).font(META).color(Color::WHITE)),
                );
            }
            tile = tile.child(
                overlay_button(
                    format!("video-expand-{}", msg.id),
                    "Open in video player",
                    &EXPAND_ICON,
                    30.0,
                    lightbox,
                )
                .pin(None, Some(8.0), Some(8.0), None),
            );
            tile = tile.child(
                overlay_button(
                    format!("video-external-{}", msg.id),
                    "Open video externally",
                    &OPEN_EXTERNAL_ICON,
                    30.0,
                    external,
                )
                .pin(None, None, Some(8.0), Some(8.0)),
            );
        }
        Some(status) => {
            let progress = status.progress.clamp(0.0, 1.0);
            let mut bar = row()
                .key(format!("video-progress-{}", msg.id))
                .pin(Some(8.0), Some(8.0), Some(8.0), None)
                .h(3.0)
                .radius(1.5)
                .clip_rounded(1.5)
                .fill(Color::WHITE.alpha(0.28));
            if progress > 0.0 {
                bar = bar.child(el().h_full().w_frac(progress).fill(Color::WHITE));
            }
            tile = tile.child(bar);
            let controls = row()
                .key(format!("video-controls-{}", msg.id))
                .pin(None, None, Some(8.0), Some(8.0))
                .gap(4.0)
                .center_y()
                .padding(4.0)
                .radius(20.0)
                .fill(Color::BLACK.alpha(0.55))
                .child(overlay_button(
                    format!("video-play-{}", msg.id),
                    if playing { "Pause video" } else { "Play video" },
                    if playing { &PAUSE_ICON } else { &PLAY_ICON },
                    28.0,
                    toggle_video_action(msg, path.clone(), false),
                ))
                .child(overlay_button(
                    format!("video-mute-{}", msg.id),
                    if muted { "Unmute" } else { "Mute" },
                    if muted {
                        &SPEAKER_MUTE_ICON
                    } else {
                        &SPEAKER_ICON
                    },
                    28.0,
                    |s: &mut AppUiState| s.toggle_video_mute(),
                ))
                .child(overlay_button(
                    format!("video-expand-{}", msg.id),
                    "Open in video player",
                    &EXPAND_ICON,
                    28.0,
                    lightbox,
                ))
                .child(overlay_button(
                    format!("video-external-{}", msg.id),
                    "Open video externally",
                    &OPEN_EXTERNAL_ICON,
                    28.0,
                    external,
                ));
            tile = tile.child(controls);
        }
    }
    tile
}
