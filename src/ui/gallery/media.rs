use super::*;

pub(crate) fn thumbnail_layer(
    s: &AppUiState,
    media: &MediaMeta,
    size: f32,
    scale: f32,
) -> Option<El> {
    for path in [media.thumbnail_path.as_ref(), media.local_path.as_ref()]
        .into_iter()
        .flatten()
    {
        if let Some(image) = crate::ui::media::load_image_scaled(s, path, size, scale)
            && image.error().is_none()
        {
            return Some(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(image.pixels(), SurfaceFit::Fill),
            );
        }
    }
    None
}

fn gallery_tile_size() -> f32 {
    ((GALLERY_WIDTH - 2.0 * GALLERY_PAD - 2.0 * GALLERY_GAP) / 3.0).floor()
}

pub(super) fn media_grid(s: &AppUiState, t: &WhatsAppTheme, messages: &[MessageItem]) -> El {
    let visual: Vec<&MessageItem> = messages
        .iter()
        .filter(|message| {
            !message.deleted
                && !message.view_once
                && matches!(
                    message.kind,
                    MessageKind::Image { .. } | MessageKind::Video { .. }
                )
        })
        .collect();
    if visual.is_empty() {
        return empty_panel(
            t,
            "gallery-media-empty",
            "No media yet",
            "Photos and videos shared in this chat will appear here.",
        );
    }
    let size = gallery_tile_size();
    let mut grid = col()
        .key("gallery-media-grid")
        .w_full()
        .px(GALLERY_PAD)
        .py(12.0)
        .gap(GALLERY_GAP)
        .items_start();
    for chunk in visual.chunks(3) {
        let mut line = row().gap(GALLERY_GAP).items_start();
        for message in chunk {
            line = line.child(media_tile(s, t, message, size, 2.0));
        }
        grid = grid.child(line);
    }
    grid
}

fn media_tile(
    s: &AppUiState,
    t: &WhatsAppTheme,
    message: &MessageItem,
    size: f32,
    scale: f32,
) -> El {
    let video = matches!(message.kind, MessageKind::Video { .. });
    let media = message.kind.media();
    let ready = media.and_then(|media| ready_local_path(s, media));
    let thumbnail = media.and_then(|media| thumbnail_layer(s, media, size, scale));
    let has_thumbnail = thumbnail.is_some();
    let mut tile = el()
        .key(format!("gallery-media-{}", message.id))
        .size(size, size)
        .radius(10.0)
        .clip_rounded(10.0)
        .center()
        .fill(t.text.alpha(if t.dark { 0.08 } else { 0.06 }))
        .border(1.0, t.bubble_border);
    match thumbnail {
        Some(layer) => tile = tile.child(layer),
        None if media.is_some() => {
            tile = tile.child(
                icon(
                    if video {
                        &glyphs::TRIANGLE_RIGHT
                    } else {
                        &crate::ui::format::IMAGE_ICON
                    },
                    28.0,
                )
                .color(t.text_secondary.alpha(0.55)),
            );
        }
        None => {}
    }
    if video && has_thumbnail {
        tile = tile.child(
            el().absolute((size - 34.0) / 2.0, (size - 34.0) / 2.0)
                .size(34.0, 34.0)
                .radius(17.0)
                .center()
                .fill(Color::BLACK.alpha(0.55))
                .child(icon(&glyphs::TRIANGLE_RIGHT, 16.0).color(Color::WHITE)),
        );
    }
    if let (Some(_), Some(path)) = (media, ready) {
        let caption = match &message.kind {
            MessageKind::Image { caption, .. } | MessageKind::Video { caption, .. } => {
                caption.clone()
            }
            _ => None,
        };
        if video {
            tile = tile
                .role("button")
                .label("Play video")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| open_external(s, &path));
        } else {
            let base = LightboxState::for_message(message, path.clone(), caption);
            tile = tile
                .role("button")
                .label("View photo")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    let mut state = base.clone();
                    if let Some(natural) = crate::ui::media::displayed_dimensions(&state.path) {
                        state.natural = Some(natural);
                    }
                    s.open_lightbox(state);
                });
        }
    } else if let Some(media) = media {
        let downloading = matches!(media.status, MediaStatus::Downloading(_));
        if media.status == MediaStatus::DeletedPermanently {
            tile = tile.child(
                el().absolute((size - 92.0) / 2.0, (size - 22.0) / 2.0)
                    .h(22.0)
                    .px(8.0)
                    .center()
                    .radius(11.0)
                    .fill(Color::BLACK.alpha(0.58))
                    .child(
                        text("Media deleted")
                            .font(typo::META)
                            .color(Color::WHITE),
                    ),
            );
        } else if !downloading {
            let chat = message.chat_id.clone();
            let id = message.id.clone();
            let label = if media.status == MediaStatus::Deleted {
                "Download again"
            } else if video {
                "Download video"
            } else {
                "Download photo"
            };
            tile = tile
                .role("button")
                .label(label)
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    let _ = s.request_gallery_download(&chat, &id);
                })
                .child(
                    el().absolute((size - 30.0) / 2.0, (size - 30.0) / 2.0)
                        .size(30.0, 30.0)
                        .radius(15.0)
                        .center()
                        .fill(Color::BLACK.alpha(0.5))
                        .child(icon(&DOWNLOAD_ICON, 15.0).color(Color::WHITE)),
                );
        } else {
            tile = tile.child(
                el().absolute((size - 30.0) / 2.0, (size - 30.0) / 2.0)
                    .size(30.0, 30.0)
                    .radius(15.0)
                    .center()
                    .fill(Color::BLACK.alpha(0.5))
                    .child(Spinner::new().size(15.0).color(Color::WHITE).build(&t.kit)),
            );
        }
    }
    let chat = message.chat_id.clone();
    let id = message.id.clone();
    let selected = s
        .media
        .gallery
        .state()
        .is_some_and(|gallery| gallery.is_selected(&chat, &id));
    let select_chat = chat.clone();
    let select_id = id.clone();
    let select = el()
        .key(format!("gallery-media-select-{}", message.id))
        .pin(Some(6.0), Some(6.0), None, None)
        .child(selection_checkbox(
            format!("gallery-media-check-{}", message.id),
            selected,
            "Select media",
            t,
            true,
            move |s: &mut AppUiState| {
                s.toggle_gallery_selection(&select_chat, &select_id);
            },
        ));
    let jump = el()
        .key(format!("gallery-media-jump-{}", message.id))
        .pin(None, Some(6.0), Some(6.0), None)
        .size(26.0, 26.0)
        .radius(13.0)
        .center()
        .fill(Color::BLACK.alpha(0.55))
        .role("button")
        .label("Jump to message")
        .help("Jump to message")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover(Color::BLACK.alpha(0.72))
        .child(icon(&JUMP_ICON, 14.0).color(Color::WHITE))
        .on_press(move |s: &mut AppUiState| {
            jump_to_message(s, chat.clone(), id.clone());
        });
    el().key(format!("gallery-media-cell-{}", message.id))
        .size(size, size)
        .child(tile)
        .child(select)
        .child(jump)
}
