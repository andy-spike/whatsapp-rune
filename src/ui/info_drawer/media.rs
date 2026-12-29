use super::*;

pub(super) fn ready_path(msg: &MessageItem) -> Option<std::path::PathBuf> {
    let media = msg.kind.media()?;
    match media.status {
        MediaStatus::Ready => media.local_path.clone(),
        _ => None,
    }
}

pub(super) fn common_groups(s: &AppUiState, t: &WhatsAppTheme, chat_id: &ChatId) -> Option<El> {
    let user = UserId::new(chat_id.as_str());
    let groups: Vec<_> = s
        .contacts
        .common_groups
        .get(&user)?
        .iter()
        .filter(|group| !s.is_chat_locked_hidden(&group.id))
        .collect();
    let version = version_of(|h| {
        hash_theme(t, h);
        chat_id.hash(h);
        s.runtime.image_cache.is_some().hash(h);
        s.locked_chats_accessible().hash(h);
        groups.len().hash(h);
        for group in &groups {
            group.id.hash(h);
            group.subject.hash(h);
            if let Some(summary) = s.chat_by_id(&group.id) {
                summary.title.hash(h);
                summary.initials.hash(h);
                summary.avatar_path.hash(h);
                if let Some(path) = summary.avatar_path.as_ref() {
                    crate::ui::widgets::path_is_file_cached(path).hash(h);
                }
            }
        }
    });
    Some(rune::memo("info-common-groups", version, || {
        let mut card = section(t, "info-common-groups").child(
            row()
                .w_full()
                .center_y()
                .child(
                    text("Groups in common")
                        .font(LABEL)
                        .color(t.text_secondary)
                        .grow(1.0),
                )
                .child(
                    text(groups.len().to_string())
                        .key("info-common-groups-count")
                        .font(LABEL)
                        .color(t.text_secondary),
                ),
        );
        if groups.is_empty() {
            return card.child(
                text("No groups in common")
                    .font(META)
                    .color(t.text_secondary),
            );
        }
        for group in &groups {
            let summary = s.chat_by_id(&group.id);
            let title = summary
                .map(|chat| chat.title.clone())
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| group.subject.clone());
            let display = phone_display(&title);
            let initials = summary
                .map(|chat| chat.initials.clone())
                .filter(|initials| !initials.trim().is_empty())
                .unwrap_or_else(|| initials_of(&display));
            let avatar_path = summary.and_then(|chat| chat.avatar_path.as_deref());
            let target = group.id.clone();
            card = card.child(
                row()
                    .key(format!("info-common-group-{}", group.id))
                    .role("button")
                    .label(display.clone())
                    .focusable(true)
                    .press_on_return()
                    .press_on_down()
                    .cursor(Cursor::Pointer)
                    .w_full()
                    .py(6.0)
                    .px(4.0)
                    .gap(10.0)
                    .center_y()
                    .radius(8.0)
                    .hover(t.tok.hover)
                    .press(t.tok.press)
                    .on_press(move |s: &mut AppUiState| {
                        s.select_chat(target.clone());
                    })
                    .child(photo_avatar(
                        s,
                        t,
                        group.id.as_str(),
                        &initials,
                        avatar_path,
                        32.0,
                        2.0,
                    ))
                    .child(
                        text(display)
                            .font(BODY)
                            .color(t.text)
                            .truncate()
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0),
                    ),
            );
        }
        card
    }))
}

fn hash_shared_media(media: &MediaMeta, h: &mut DefaultHasher) {
    (media.status == MediaStatus::Ready).hash(h);
    media.width.hash(h);
    media.height.hash(h);
    media.local_path.hash(h);
    media.thumbnail_path.hash(h);
    if let Some(path) = media.local_path.as_ref() {
        crate::ui::widgets::path_is_file_cached(path).hash(h);
    }
    if let Some(path) = media.thumbnail_path.as_ref() {
        crate::ui::widgets::path_is_file_cached(path).hash(h);
    }
}

fn hash_shared_message(msg: &MessageItem, h: &mut DefaultHasher) {
    msg.id.hash(h);
    msg.chat_id.hash(h);
    msg.sender_name.hash(h);
    msg.outgoing.hash(h);
    msg.timestamp.hash(h);
    msg.deleted.hash(h);
    match &msg.kind {
        MessageKind::Image { media, caption } => {
            false.hash(h);
            caption.hash(h);
            hash_shared_media(media, h);
        }
        MessageKind::Video { media, caption, .. } => {
            true.hash(h);
            caption.hash(h);
            hash_shared_media(media, h);
        }
        MessageKind::Document {
            media, file_name, ..
        } => {
            file_name.hash(h);
            media.size_bytes.hash(h);
            hash_shared_media(media, h);
        }
        _ => {}
    }
}

pub(super) fn shared_media(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    width: f32,
) -> Option<El> {
    let messages = s
        .media
        .gallery_cache
        .get(chat_id)
        .map(Vec::as_slice)
        .unwrap_or_else(|| s.active_messages());
    let visual: Vec<&MessageItem> = messages
        .iter()
        .rev()
        .filter(|m| {
            !m.deleted
                && !m.view_once
                && matches!(
                    m.kind,
                    MessageKind::Image { .. } | MessageKind::Video { .. }
                )
        })
        .collect();
    let docs: Vec<&MessageItem> = messages
        .iter()
        .rev()
        .filter(|m| !m.deleted && !m.view_once && matches!(m.kind, MessageKind::Document { .. }))
        .collect();
    let total = visual.len() + docs.len();
    if total == 0 && !s.media.gallery_cache.contains_key(chat_id) {
        return None;
    }
    let version = version_of(|h| {
        hash_theme(t, h);
        chat_id.hash(h);
        width.to_bits().hash(h);
        total.hash(h);
        (now_ts() / 60).hash(h);
        s.runtime.image_cache.is_some().hash(h);
        s.runtime.bridge.is_none().hash(h);
        s.media.gallery_cache.contains_key(chat_id).hash(h);
        for msg in visual.iter().take(MEDIA_TILES) {
            hash_shared_message(msg, h);
        }
        for msg in docs.iter().take(DOC_ROWS) {
            hash_shared_message(msg, h);
        }
    });
    Some(rune::memo("info-media", version, || {
        let open_chat = chat_id.clone();
        let see_all = row()
            .key("info-media-see-all")
            .role("button")
            .label("See all media, links and docs")
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .px(6.0)
            .py(2.0)
            .radius(6.0)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState| gallery::open_gallery(s, open_chat.clone()))
            .child(text("See all").font(LABEL).color(t.accent));

        let mut card = section(t, "info-media").child(
            row()
                .w_full()
                .center_y()
                .gap(4.0)
                .child(
                    text("Media and docs")
                        .font(LABEL)
                        .color(t.text_secondary)
                        .grow(1.0),
                )
                .child(
                    text(total.to_string())
                        .key("info-media-count")
                        .font(LABEL)
                        .color(t.text_secondary),
                )
                .child(see_all),
        );

        if !visual.is_empty() {
            let gap = 6.0;
            let tile = ((width - 1.0 - 2.0 * SECTION_PX - 2.0 * gap) / 3.0).floor();
            let mut grid = col().w_full().gap(gap);
            for chunk in visual
                .iter()
                .take(MEDIA_TILES)
                .collect::<Vec<_>>()
                .chunks(3)
            {
                let mut line = row().gap(gap);
                for msg in chunk {
                    line = line.child(media_tile(s, t, msg, tile));
                }
                grid = grid.child(line);
            }
            card = card.child(grid);
        }

        for msg in docs.iter().take(DOC_ROWS) {
            card = card.child(doc_row(t, msg));
        }
        if total == 0 {
            card = card.child(
                text("No media in this chat yet")
                    .font(META)
                    .color(t.text_secondary),
            );
        }
        card
    }))
}

pub(super) fn media_tile(s: &AppUiState, t: &WhatsAppTheme, msg: &MessageItem, size: f32) -> El {
    let video = matches!(msg.kind, MessageKind::Video { .. });
    let glyph = if video {
        &glyphs::TRIANGLE_RIGHT
    } else {
        &glyphs::FILE_IMAGE
    };
    let mut tile = el()
        .key(format!("info-media-{}", msg.id))
        .size(size, size)
        .radius(6.0)
        .clip_rounded(6.0)
        .center()
        .fill(t.text.alpha(0.07));
    let thumbnail = msg
        .kind
        .media()
        .and_then(|media| gallery::thumbnail_layer(s, media, size, 2.0));
    let has_image = thumbnail.is_some();
    match thumbnail {
        Some(layer) => tile = tile.child(layer),
        None => tile = tile.child(icon(glyph, 22.0).color(t.text_secondary.alpha(0.7))),
    }
    if video && has_image {
        tile = tile.child(
            el().absolute((size - 24.0) / 2.0, (size - 24.0) / 2.0)
                .size(24.0, 24.0)
                .radius(12.0)
                .center()
                .fill(rune::Color::BLACK.alpha(0.5))
                .child(icon(&glyphs::TRIANGLE_RIGHT, 12.0).color(rune::Color::WHITE)),
        );
    }
    if let Some(path) = ready_path(msg) {
        let caption = match &msg.kind {
            MessageKind::Image { caption, .. } | MessageKind::Video { caption, .. } => {
                caption.clone()
            }
            _ => None,
        };
        let base = LightboxState::for_message(msg, path.clone(), caption);
        tile = tile
            .role("button")
            .label(if video { "Play video" } else { "View photo" })
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(t.text.alpha(0.12))
            .on_press(move |s: &mut AppUiState| {
                if video {
                    open_external(s, &path);
                } else {
                    let mut state = base.clone();
                    if let Some(size) = crate::ui::media::displayed_dimensions(&state.path) {
                        state.natural = Some(size);
                    }
                    s.open_lightbox(state);
                }
            });
    } else if msg
        .kind
        .media()
        .is_some_and(|media| media.status == MediaStatus::DeletedPermanently)
    {
        tile = tile.child(
            el().absolute((size - 76.0) / 2.0, (size - 18.0) / 2.0)
                .h(18.0)
                .px(6.0)
                .center()
                .radius(9.0)
                .fill(t.tok.card)
                .child(
                    text("Media deleted")
                        .font(typo::META)
                        .color(t.text_secondary),
                ),
        );
    } else {
        let chat = msg.chat_id.clone();
        let message_id = msg.id.clone();
        let deleted = msg
            .kind
            .media()
            .is_some_and(|media| media.status == MediaStatus::Deleted);
        tile = tile
            .role("button")
            .label(if deleted {
                "Download again".to_owned()
            } else if video {
                "Download video".to_owned()
            } else {
                "Download photo".to_owned()
            })
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(t.text.alpha(0.12))
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
                let _ = s.request_media_download(chat.clone(), message_id.clone());
                crate::ui::chat::jump_to_message(s, tx, &chat, &message_id);
            });
    }
    tile
}

pub(super) fn doc_row(t: &WhatsAppTheme, msg: &MessageItem) -> El {
    let (file_name, size) = match &msg.kind {
        MessageKind::Document {
            file_name, media, ..
        } => (file_name.clone(), media.size_bytes),
        _ => (String::new(), None),
    };
    let mut line = row()
        .key(format!("info-doc-{}", msg.id))
        .w_full()
        .py(6.0)
        .px(6.0)
        .gap(10.0)
        .radius(6.0)
        .center_y()
        .child(icon(&glyphs::FILE, 18.0).color(t.text_secondary))
        .child(
            text(file_name.clone())
                .font(BODY)
                .color(t.text)
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    if let Some(bytes) = size {
        line = line.child(
            text(format_file_size(bytes))
                .font(META)
                .color(t.text_secondary),
        );
    }
    if let Some(path) = ready_path(msg) {
        line = line
            .role("button")
            .label(format!("Open {file_name}"))
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .on_press(move |s: &mut AppUiState| open_external(s, &path));
    } else if msg
        .kind
        .media()
        .is_some_and(|media| media.status == MediaStatus::DeletedPermanently)
    {
        line = line.child(
            text("Media deleted")
                .font(typo::META)
                .color(t.text_secondary),
        );
    } else {
        let chat = msg.chat_id.clone();
        let message_id = msg.id.clone();
        let deleted = msg
            .kind
            .media()
            .is_some_and(|media| media.status == MediaStatus::Deleted);
        line = line
            .role("button")
            .label(if deleted {
                format!("Download again {file_name}")
            } else {
                format!("Download {file_name}")
            })
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
                let _ = s.request_media_download(chat.clone(), message_id.clone());
                crate::ui::chat::jump_to_message(s, tx, &chat, &message_id);
            });
    }
    line
}
