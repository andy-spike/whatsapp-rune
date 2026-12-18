use super::*;

pub(super) fn status_body(
    s: &AppUiState,
    t: &WhatsAppTheme,
    item: &StatusItem,
    body_w: f32,
    body_h: f32,
    scale: f32,
) -> El {
    match &item.content {
        StatusContent::Text {
            text: body,
            background_argb,
            font,
        } => col()
            .key("status-text-body")
            .w_full()
            .h(body_h)
            .radius(18.0)
            .clip_rounded(18.0)
            .fill(argb_color(*background_argb))
            .center()
            .padding(28.0)
            .child(
                text(body.clone())
                    .font(status_text_style(*font))
                    .color(Color::WHITE)
                    .align(rune::Align::Center)
                    .wrap_anywhere()
                    .max_w((body_w - 64.0).max(180.0)),
            ),
        StatusContent::Image { media, .. } => {
            status_image_body(s, t, &item.id, media, body_w, body_h, scale)
        }
        StatusContent::Video {
            media,
            duration_secs,
            ..
        } => status_video_body(s, t, &item.id, media, *duration_secs, body_w, body_h, scale),
    }
}

pub(super) fn ready_media_path(s: &AppUiState, media: &MediaMeta) -> Option<std::path::PathBuf> {
    if media.status != MediaStatus::Ready {
        return None;
    }
    let path = media.local_path.as_ref()?;
    (s.runtime.image_cache.is_some()
        || s.runtime.bridge.is_none()
        || crate::ui::widgets::path_is_file_cached(path))
    .then(|| path.clone())
}

pub(super) fn status_image_body(
    s: &AppUiState,
    t: &WhatsAppTheme,
    id: &MessageId,
    media: &MediaMeta,
    body_w: f32,
    body_h: f32,
    scale: f32,
) -> El {
    let mut frame = el()
        .key("status-image")
        .w_full()
        .h(body_h)
        .radius(18.0)
        .clip_rounded(18.0)
        .fill(Color::BLACK.alpha(0.35))
        .center();
    let ready = ready_media_path(s, media);
    let image = ready
        .as_ref()
        .and_then(|path| crate::ui::media::load_image_scaled(s, path, body_w, scale))
        .filter(|image| image.error().is_none());
    if let Some(image) = image {
        frame = frame.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(image.pixels(), SurfaceFit::Fill),
        );
    } else if ready.is_none() {
        let retry_id = id.clone();
        let status = media.status.clone();
        frame = match status {
            MediaStatus::Failed(_) => frame
                .gap(10.0)
                .child(icon(&IMAGE_ICON, 38.0).color(Color::WHITE.alpha(0.6)))
                .child(
                    text("Couldn't load this photo")
                        .font(typo::UI)
                        .color(Color::WHITE.alpha(0.8)),
                )
                .child(glass_button(
                    "status-download",
                    "Retry download",
                    move |s| {
                        retry_status_media(s, retry_id.clone());
                    },
                )),
            MediaStatus::Unavailable => frame
                .gap(10.0)
                .child(icon(&IMAGE_ICON, 38.0).color(Color::WHITE.alpha(0.45)))
                .child(
                    text("Media unavailable")
                        .font(typo::UI)
                        .color(Color::WHITE.alpha(0.65)),
                )
                .child(glass_button(
                    "status-download",
                    "Retry download",
                    move |s| {
                        retry_status_media(s, retry_id.clone());
                    },
                )),
            _ => frame
                .gap(10.0)
                .child(Spinner::new().size(22.0).color(Color::WHITE).build(&t.kit))
                .child(
                    text("Downloading photo…")
                        .font(typo::UI)
                        .color(Color::WHITE.alpha(0.8)),
                )
                .child(glass_button(
                    "status-download",
                    "Download photo",
                    move |s| {
                        retry_status_media(s, retry_id.clone());
                    },
                )),
        };
    } else {
        frame = frame.child(icon(&IMAGE_ICON, 38.0).color(Color::WHITE.alpha(0.6)));
    }
    frame
}

#[allow(clippy::too_many_arguments)]
pub(super) fn status_video_body(
    s: &AppUiState,
    _t: &WhatsAppTheme,
    id: &MessageId,
    media: &MediaMeta,
    duration_secs: Option<u32>,
    body_w: f32,
    body_h: f32,
    scale: f32,
) -> El {
    let mut frame = el()
        .key("status-video")
        .w_full()
        .h(body_h)
        .radius(18.0)
        .clip_rounded(18.0)
        .fill(Color::BLACK.alpha(0.55))
        .center();
    let poster = media
        .thumbnail_path
        .as_ref()
        .or(media.local_path.as_ref())
        .and_then(|path| {
            if media.thumbnail_path.as_ref() == Some(path)
                || crate::ui::widgets::path_is_file_cached(path)
                || s.runtime.image_cache.is_some()
            {
                crate::ui::media::load_image_scaled(s, path, body_w, scale)
            } else {
                None
            }
        })
        .filter(|image| image.error().is_none());
    if let Some(image) = poster {
        frame = frame.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(image.pixels(), SurfaceFit::Fill),
        );
    } else {
        frame = frame.child(icon(&VIDEO_ICON, 42.0).color(Color::WHITE.alpha(0.55)));
    }
    frame = frame.child(
        el().size(54.0, 54.0)
            .radius(27.0)
            .center()
            .fill(Color::BLACK.alpha(0.45))
            .child(icon(&PLAY_ICON, 24.0).color(Color::WHITE)),
    );
    if let Some(secs) = duration_secs.filter(|secs| *secs > 0) {
        frame = frame.child(
            el().key("status-video-duration")
                .pin(None, None, Some(10.0), Some(10.0))
                .px(8.0)
                .py(3.0)
                .radius(6.0)
                .fill(Color::BLACK.alpha(0.55))
                .child(
                    text(format_duration(secs))
                        .font(typo::META_STRONG)
                        .color(Color::WHITE),
                ),
        );
    }
    let ready = ready_media_path(s, media);
    if let Some(path) = ready {
        frame = frame.child(
            el().pin(None, Some(10.0), Some(10.0), None)
                .child(glass_button(
                    "status-open-external",
                    "Open externally",
                    move |s: &mut AppUiState| open_external(s, &path),
                )),
        );
    } else if matches!(media.status, MediaStatus::Unavailable) {
        let retry_id = id.clone();
        frame = frame
            .child(
                el().pin(None, None, Some(10.0), Some(10.0)).child(
                    text("Media unavailable")
                        .font(typo::UI)
                        .color(Color::WHITE.alpha(0.65)),
                ),
            )
            .child(
                el().pin(None, Some(10.0), Some(10.0), None)
                    .child(glass_button(
                        "status-download",
                        "Retry download",
                        move |s: &mut AppUiState| retry_status_media(s, retry_id.clone()),
                    )),
            );
    } else if matches!(media.status, MediaStatus::Failed(_)) {
        let retry_id = id.clone();
        frame = frame.child(el().pin(None, None, Some(10.0), None).child(glass_button(
            "status-download",
            "Retry download",
            move |s: &mut AppUiState| retry_status_media(s, retry_id.clone()),
        )));
    } else {
        let retry_id = id.clone();
        frame = frame.child(
            el().pin(None, Some(10.0), Some(10.0), None)
                .child(glass_button(
                    "status-download",
                    "Download video",
                    move |s: &mut AppUiState| retry_status_media(s, retry_id.clone()),
                )),
        );
    }
    frame
}
