use super::*;

pub(super) fn view_once_card(msg: &MessageItem, t: &WhatsAppTheme, card_w: f32) -> El {
    let kind_label = match &msg.kind {
        MessageKind::Image { .. } => "Photo",
        MessageKind::Video { .. } => "Video",
        MessageKind::Audio { ptt: true, .. } => "Voice message",
        MessageKind::Audio { .. } => "Audio",
        MessageKind::Document { .. } => "Document",
        _ => "Message",
    };
    let opened = msg.view_once_opened && !msg.outgoing;
    let label = if opened {
        "Opened".to_owned()
    } else if msg.outgoing {
        "Sent · View once".to_owned()
    } else {
        format!("{kind_label} · View once")
    };
    let subtitle = if opened {
        "This media can no longer be viewed".to_owned()
    } else if msg.outgoing {
        "Only visible once".to_owned()
    } else {
        match msg.kind.media().map(|media| &media.status) {
            Some(MediaStatus::Downloading(_)) => "Downloading…".to_owned(),
            Some(MediaStatus::Failed(_)) => "Tap to retry".to_owned(),
            Some(MediaStatus::Unavailable) => "Media unavailable".to_owned(),
            Some(MediaStatus::Deleted) => "Deleted · Download again".to_owned(),
            Some(MediaStatus::DeletedPermanently) => "Media deleted".to_owned(),
            _ => "Tap to view once".to_owned(),
        }
    };
    let ink = if opened || msg.outgoing {
        t.text_secondary
    } else {
        t.accent
    };
    let glyph = if opened {
        &glyphs::EYE_OFF
    } else {
        &glyphs::EYE
    };
    let card = row()
        .key(format!("view-once/{}", msg.id))
        .w(card_w)
        .gap(10.0)
        .center_y()
        .padding(9.0)
        .radius(FRAME_RADIUS)
        .fill(t.text.alpha(0.06))
        .child(
            el().size(38.0, 38.0)
                .radius(19.0)
                .center()
                .fill(
                    t.accent
                        .alpha(if opened || msg.outgoing { 0.08 } else { 0.15 }),
                )
                .child(icon(glyph, 18.0).color(ink)),
        )
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(text(label.clone()).font(FILE_NAME).color(t.text).truncate())
                .child(text(subtitle).font(META).color(t.bubble_meta).truncate()),
        );
    if opened || msg.outgoing {
        card
    } else {
        let chat = msg.chat_id.clone();
        let message_id = msg.id.clone();
        card.role("button")
            .focusable(true)
            .press_on_return()
            .label("View once media")
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState| {
                s.request_view_once_open(chat.clone(), message_id.clone());
            })
    }
}

pub(super) fn download(msg: &MessageItem) -> impl Fn(&mut AppUiState) + 'static {
    let chat = msg.chat_id.clone();
    let message_id = msg.id.clone();
    move |s: &mut AppUiState| {
        s.request_media_download(chat.clone(), message_id.clone());
    }
}

pub(super) fn download_and_play(msg: &MessageItem) -> impl Fn(&mut AppUiState) + 'static {
    let chat = msg.chat_id.clone();
    let message_id = msg.id.clone();
    move |s: &mut AppUiState| s.download_and_play(chat.clone(), message_id.clone())
}

pub(super) fn is_playing(s: &AppUiState, msg: &MessageItem) -> bool {
    s.audio.is_playing_target(&msg.chat_id, &msg.id)
}

pub(super) fn toggle_playback(msg: &MessageItem) -> impl Fn(&mut AppUiState) + 'static {
    let this = (msg.chat_id.clone(), msg.id.clone());
    move |s: &mut AppUiState| {
        s.toggle_audio_playback(this.clone());
    }
}

pub(crate) fn load_image_scaled(
    s: &AppUiState,
    path: &Path,
    size_pt: f32,
    scale: f32,
) -> Option<Image> {
    let cache = s.runtime.image_cache.as_ref()?;
    let image = cache.file_scaled(path, size_pt, scale);
    s.pin_image(&image);
    Some(image)
}

pub(super) fn load_image_full(s: &AppUiState, path: &Path) -> Option<Image> {
    let cache = s.runtime.image_cache.as_ref()?;
    let image = cache.file_scaled(path, 1600.0, 2.0);
    s.pin_image(&image);
    Some(image)
}

pub(super) fn natural_size(media: &MediaMeta, image: Option<&Image>) -> Option<(f32, f32)> {
    match (media.width, media.height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some((w as f32, h as f32)),
        _ => image
            .and_then(Image::size)
            .filter(|[w, h]| *w > 0 && *h > 0)
            .map(|[w, h]| (w as f32, h as f32)),
    }
}

pub fn fit_box(natural: Option<(f32, f32)>, max: (f32, f32), min: (f32, f32)) -> (f32, f32) {
    let Some((w, h)) = natural.filter(|(w, h)| *w > 0.0 && *h > 0.0) else {
        return (max.0, (max.0 * 0.75).min(max.1));
    };
    let k = (max.0 / w).min(max.1 / h).min(1.0);
    ((w * k).clamp(min.0, max.0), (h * k).clamp(min.1, max.1))
}

fn media_disc(key: String) -> El {
    el().key(key)
        .size(44.0, 44.0)
        .radius(22.0)
        .center()
        .fill(Color::BLACK.alpha(0.5))
}

pub(super) fn status_overlay(
    s: &AppUiState,
    msg: &MessageItem,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    on_dark: bool,
    compact: bool,
) -> Option<El> {
    let disc = match &media.status {
        MediaStatus::Ready if ready_path(s, media).is_some() => return None,
        MediaStatus::Downloading(_) => media_disc(format!("media-loading/{}", msg.id))
            .label("Downloading")
            .child(Spinner::new().size(18.0).color(Color::WHITE).build(&t.kit)),
        MediaStatus::Failed(_) => media_disc(format!("media-retry/{}", msg.id))
            .role("button")
            .focusable(true)
            .press_on_return()
            .label("Retry download")
            .cursor(rune::Cursor::Pointer)
            .hover(Color::BLACK.alpha(0.62))
            .press(Color::BLACK.alpha(0.72))
            .child(icon(&RETRY_ICON, 18.0).color(Color::WHITE))
            .on_press(download(msg)),
        MediaStatus::Unavailable => media_disc(format!("media-retry/{}", msg.id))
            .fill(Color::BLACK.alpha(0.38))
            .role("button")
            .focusable(true)
            .press_on_return()
            .label("Retry download")
            .cursor(rune::Cursor::Pointer)
            .child(icon(&RETRY_ICON, 18.0).color(Color::WHITE.alpha(0.85)))
            .on_press(download(msg)),
        MediaStatus::Deleted => media_disc(format!("media-download/{}", msg.id))
            .role("button")
            .label("Download again")
            .cursor(rune::Cursor::Pointer)
            .hover(Color::BLACK.alpha(0.62))
            .press(Color::BLACK.alpha(0.72))
            .child(icon(&DOWNLOAD_ICON, 18.0).color(Color::WHITE))
            .on_press(download(msg)),
        MediaStatus::DeletedPermanently => media_disc(format!("media-deleted/{}", msg.id))
            .fill(Color::BLACK.alpha(0.38))
            .label("Media deleted")
            .child(icon(&RETRY_ICON, 18.0).color(Color::WHITE.alpha(0.6))),
        _ => media_disc(format!("media-download/{}", msg.id))
            .role("button")
            .focusable(true)
            .press_on_return()
            .label("Download")
            .cursor(rune::Cursor::Pointer)
            .hover(Color::BLACK.alpha(0.62))
            .press(Color::BLACK.alpha(0.72))
            .child(icon(&DOWNLOAD_ICON, 18.0).color(Color::WHITE))
            .on_press(download(msg)),
    };
    let caption = match &media.status {
        MediaStatus::Failed(_) => Some("Couldn't download".to_string()),
        MediaStatus::Unavailable => Some(if compact {
            "Unavailable".to_owned()
        } else {
            "Unavailable · View on phone".to_owned()
        }),
        MediaStatus::Deleted => Some("Download again".to_owned()),
        MediaStatus::DeletedPermanently => Some("Media deleted".to_owned()),
        _ => None,
    };
    let label_color = if on_dark {
        Color::WHITE.alpha(0.9)
    } else {
        t.text_secondary
    };
    let mut stack = col().gap(6.0).center_y().child(disc);
    if let Some(caption) = caption {
        stack = stack.child(
            text(caption)
                .font(META)
                .color(label_color)
                .px(8.0)
                .wrap()
                .align(rune::Align::Center),
        );
    }
    Some(stack)
}

pub(super) fn frame(t: &WhatsAppTheme, key: String, (w, h): (f32, f32)) -> El {
    el().key(key)
        .size(w, h)
        .radius(FRAME_RADIUS)
        .clip_rounded(FRAME_RADIUS)
        .center()
        .fill(t.text.alpha(if t.dark { 0.08 } else { 0.06 }))
        .border(1.0, t.bubble_border)
}

const PREVIEW_BLUR: f32 = 22.0;

pub(super) fn photo_layer(image: &Image, fit: SurfaceFit) -> El {
    el().absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .pixels_fit(image.pixels(), fit)
}

pub(super) fn blurred_layer(image: &Image, fit: SurfaceFit) -> El {
    photo_layer(image, fit).blur(PREVIEW_BLUR).scale(1.12)
}

pub(crate) fn displayed_dimensions(path: &Path) -> Option<[u32; 2]> {
    use ::image::ImageDecoder;
    use ::image::metadata::Orientation;
    let mut decoder = ::image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let (w, h) = decoder.dimensions();
    let turned = matches!(
        decoder.orientation().unwrap_or(Orientation::NoTransforms),
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    (w > 0 && h > 0).then_some(if turned { [h, w] } else { [w, h] })
}

fn open_lightbox(
    msg: &MessageItem,
    path: PathBuf,
    caption: Option<String>,
    preview: LightboxPreview,
) -> impl Fn(&mut AppUiState) + 'static {
    let mut base = LightboxState::for_message(msg, path, caption);
    base.preview = Some(preview);
    move |s: &mut AppUiState| {
        let mut state = base.clone();
        if let Some(size) = displayed_dimensions(&state.path) {
            state.natural = Some(size);
        }
        s.open_lightbox(state);
    }
}

pub(super) fn gif_badge(msg_id: &MessageId) -> El {
    row()
        .key(format!("gif-badge/{msg_id}"))
        .pin(Some(8.0), Some(8.0), None, None)
        .h(20.0)
        .px(7.0)
        .center_y()
        .radius(6.0)
        .fill(Color::BLACK.alpha(0.62))
        .child(text("GIF").font(typo::BADGE).color(Color::WHITE))
}

pub(crate) fn album_tile(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    scale: f32,
    (width, height): (f32, f32),
) -> El {
    let size = width.max(height);
    if let MessageKind::Video {
        media,
        caption,
        duration_secs,
        ..
    } = &msg.kind
    {
        let ready = ready_path(s, media).cloned();
        let poster = super::video::video_poster_source(s, media);
        let image = poster
            .as_ref()
            .and_then(|p| load_image_scaled(s, p, size, scale));
        let mut tile = el()
            .key(format!("album-video/{}", msg.id))
            .size(width, height)
            .radius(FRAME_RADIUS)
            .clip_rounded(FRAME_RADIUS)
            .center()
            .fill(Color::BLACK.alpha(0.55))
            .border(1.0, t.bubble_border);
        match &image {
            Some(img) => tile = tile.child(photo_layer(img, SurfaceFit::Fill)),
            None => {
                tile = tile.child(icon(&VIDEO_ICON, 28.0).color(t.text_secondary.alpha(0.65)));
            }
        }
        let overlay = status_overlay(s, msg, t, media, image.is_some(), false);
        if let Some(overlay) = overlay {
            if image.is_some() {
                tile = tile.child(
                    el().absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .fill(Color::BLACK.alpha(0.28)),
                );
            }
            tile = tile.child(overlay);
        } else {
            tile = tile.child(
                el().size(30.0, 30.0)
                    .radius(15.0)
                    .center()
                    .fill(Color::BLACK.alpha(0.55))
                    .child(icon(&PLAY_ICON, 16.0).color(Color::WHITE).ml(1.5)),
            );
        }
        if let Some(secs) = duration_secs
            && ready.is_some()
        {
            tile = tile.child(
                el().pin(None, None, Some(5.0), Some(5.0))
                    .px(5.0)
                    .h(17.0)
                    .radius(8.5)
                    .center()
                    .fill(Color::BLACK.alpha(0.6))
                    .child(
                        text(format_duration(*secs))
                            .font(BADGE)
                            .color(Color::WHITE),
                    ),
            );
        }
        if let Some(path) = ready {
            let open = super::video::open_video_lightbox_action(msg, path);
            let _ = caption;
            tile = tile
                .role("button")
            .focusable(true)
            .press_on_return()
                .label("Open video")
                .cursor(Cursor::Pointer)
                .on_press(open);
        } else if matches!(
            media.status,
            MediaStatus::NotDownloaded
                | MediaStatus::Failed(_)
                | MediaStatus::Unavailable
                | MediaStatus::Deleted
        ) {
            tile = tile
                .role("button")
                .focusable(true)
                .press_on_return()
                .label(if media.status == MediaStatus::Deleted {
                    "Download again"
                } else {
                    "Download video"
                })
                .cursor(Cursor::Pointer)
                .on_press(download(msg));
        }
        return tile;
    }
    let MessageKind::Image { media, caption } = &msg.kind else {
        return el().size(width, height);
    };
    let ready = ready_path(s, media).cloned();
    let source = ready.as_ref().or(media.thumbnail_path.as_ref());
    let image = source.and_then(|p| load_image_scaled(s, p, size, scale));
    let mut tile = el()
        .key(format!("album-photo/{}", msg.id))
        .size(width, height)
        .radius(FRAME_RADIUS)
        .clip_rounded(FRAME_RADIUS)
        .center()
        .fill(t.text.alpha(if t.dark { 0.08 } else { 0.06 }))
        .border(1.0, t.bubble_border);
    let overlay = status_overlay(s, msg, t, media, image.is_some(), true);
    match &image {
        Some(img) if ready.is_none() => tile = tile.child(blurred_layer(img, SurfaceFit::Fill)),
        Some(img) => tile = tile.child(photo_layer(img, SurfaceFit::Fill)),
        None if overlay.is_none() => {
            tile = tile.child(icon(&IMAGE_ICON, 28.0).color(t.text_secondary.alpha(0.55)));
        }
        None => {}
    }
    if let Some(overlay) = overlay {
        if image.is_some() {
            tile = tile.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .fill(Color::BLACK.alpha(0.28)),
            );
        }
        tile = tile.child(overlay);
    }
    if s.chat.highlight.is_highlighted(&msg.id) {
        tile = tile.outline(2.0, 2.0, t.accent);
    } else if s.chat.highlight.is_fading(&msg.id) {
        tile = tile.outline(2.0, 2.0, t.accent.alpha(0.0));
    }
    if media.mime_type == "image/gif" {
        tile = tile.child(gif_badge(&msg.id));
    }
    if let Some(path) = ready {
        tile = tile
            .role("button")
            .focusable(true)
            .press_on_return()
            .label("View photo")
            .cursor(rune::Cursor::Pointer)
            .on_press(open_lightbox(
                msg,
                path.clone(),
                caption.clone(),
                LightboxPreview {
                    path,
                    size_pt: size,
                    scale,
                },
            ));
    } else if matches!(
        media.status,
        MediaStatus::NotDownloaded
            | MediaStatus::Failed(_)
            | MediaStatus::Unavailable
            | MediaStatus::Deleted
    ) {
        tile = tile
            .role("button")
            .focusable(true)
            .press_on_return()
            .label(if media.status == MediaStatus::Deleted {
                "Download again"
            } else {
                "Download photo"
            })
            .cursor(rune::Cursor::Pointer)
            .on_press(download(msg));
    }
    tile
}

pub(super) fn image_frame(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    caption: &Option<String>,
    scale: f32,
    max_w: f32,
) -> El {
    let ready = ready_path(s, media).cloned();
    let source = ready.as_ref().or(media.thumbnail_path.as_ref());
    let image = source.and_then(|p| load_image_scaled(s, p, max_w.max(IMAGE_MAX.1), scale));
    let natural = natural_size(media, image.as_ref());
    let fit = if natural.is_some() {
        SurfaceFit::Fill
    } else {
        SurfaceFit::Fit
    };
    let size = fit_box(natural, (max_w, IMAGE_MAX.1), (IMAGE_MIN.0.min(max_w), IMAGE_MIN.1));
    let mut tile = frame(t, format!("media/{}", msg.id), size);
    let overlay = status_overlay(s, msg, t, media, image.is_some(), false);
    match &image {
        Some(img) if ready.is_none() => tile = tile.child(blurred_layer(img, fit)),
        Some(img) => tile = tile.child(photo_layer(img, fit)),
        None if overlay.is_none() => {
            tile = tile.child(icon(&IMAGE_ICON, 40.0).color(t.text_secondary.alpha(0.55)));
        }
        None => {}
    }
    if let Some(overlay) = overlay {
        if image.is_some() {
            tile = tile.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .fill(Color::BLACK.alpha(0.28)),
            );
        }
        tile = tile.child(overlay);
    }
    if media.mime_type == "image/gif" {
        tile = tile.child(gif_badge(&msg.id));
    }
    if let Some(path) = ready {
        tile = tile
            .role("button")
            .focusable(true)
            .press_on_return()
            .label("View photo")
            .cursor(rune::Cursor::Pointer)
            .on_press(open_lightbox(
                msg,
                path.clone(),
                caption.clone(),
                LightboxPreview {
                    path,
                    size_pt: max_w.max(IMAGE_MAX.1),
                    scale,
                },
            ));
    } else if matches!(
        media.status,
        MediaStatus::NotDownloaded
            | MediaStatus::Failed(_)
            | MediaStatus::Unavailable
            | MediaStatus::Deleted
    ) {
        tile = tile
            .role("button")
            .focusable(true)
            .press_on_return()
            .label(if media.status == MediaStatus::Deleted {
                "Download again"
            } else {
                "Download photo"
            })
            .cursor(rune::Cursor::Pointer)
            .on_press(download(msg));
    }
    tile
}

pub(super) fn sticker_frame(
    msg: &MessageItem,
    s: &AppUiState,
    t: &WhatsAppTheme,
    media: &MediaMeta,
    has_sound: bool,
    scale: f32,
    max_side: f32,
) -> El {
    let ready_file = ready_path(s, media).cloned();
    let ready = ready_file.is_some();
    let image = ready_file
        .or_else(|| media.thumbnail_path.clone())
        .and_then(|p| load_image_scaled(s, &p, max_side, scale));
    let mut tile = el()
        .key(format!("media/{}", msg.id))
        .size(max_side, max_side)
        .center();
    match &image {
        Some(img) => {
            tile = tile.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(img.pixels(), SurfaceFit::Fit),
            );
        }
        None if ready => {
            tile = tile.child(text("Sticker").font(PILL).color(t.text_secondary));
        }
        None => {
            tile = tile
                .radius(18.0)
                .fill(t.text.alpha(0.05))
                .border(1.0, t.bubble_border);
        }
    }
    if let Some(overlay) = status_overlay(s, msg, t, media, image.is_some(), true) {
        tile = tile.child(overlay);
    }
    if ready && has_sound {
        let playing = is_playing(s, msg) && !s.audio.is_paused();
        tile = tile
            .child(
                el().pin(None, None, Some(6.0), Some(6.0))
                    .size(30.0, 30.0)
                    .radius(15.0)
                    .center()
                    .fill(Color::BLACK.alpha(0.55))
                    .child(
                        icon(if playing { &PAUSE_ICON } else { &SPEAKER_ICON }, 16.0)
                            .color(Color::WHITE),
                    ),
            )
            .role("button")
            .focusable(true)
            .press_on_return()
            .label(if playing { "Pause sound" } else { "Play sound" })
            .cursor(rune::Cursor::Pointer)
            .on_press(toggle_playback(msg));
    } else if !ready
        && matches!(
            media.status,
            MediaStatus::NotDownloaded
                | MediaStatus::Failed(_)
                | MediaStatus::Unavailable
                | MediaStatus::Deleted
        )
    {
        tile = tile
            .role("button")
            .focusable(true)
            .press_on_return()
            .label(if media.status == MediaStatus::Deleted {
                "Download again"
            } else {
                "Download sticker"
            })
            .cursor(rune::Cursor::Pointer)
            .on_press(download(msg));
    }
    tile
}
