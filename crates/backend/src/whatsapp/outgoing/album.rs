use super::*;

pub struct AlbumRequest {
    pub chat: ChatId,
    pub items: Vec<crate::domain::AlbumItem>,
    pub reply_to: Option<MessageId>,
    pub reply_chat: Option<ChatId>,
}

struct PreparedAlbumItem {
    kind: MessageKind,
    wrapped: wa::Message,
    id: MessageId,
}

pub async fn album(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    request: AlbumRequest,
) -> Vec<Delivery> {
    let AlbumRequest {
        chat,
        items,
        reply_to,
        reply_chat,
    } = request;
    let chat = core.resolve_merged(&chat);
    if items.len() < 2 {
        core.error(Some(chat), "An album needs at least two photos or videos");
        return Vec::new();
    }
    if items.iter().any(|item| {
        !matches!(
            item.kind,
            OutgoingMediaKind::Image | OutgoingMediaKind::Video
        )
    }) {
        core.error(Some(chat), "Albums can only contain photos and videos");
        return Vec::new();
    }
    let Some(client_ref) = client.as_deref() else {
        core.error(Some(chat), NOT_CONNECTED);
        return Vec::new();
    };
    let Ok(address) = jid_of(chat.as_str()) else {
        core.error(Some(chat), "Invalid chat address");
        return Vec::new();
    };
    let parent_id = new_message_id();
    let mut parent_key = wa::MessageKey::default();
    parent_key.remote_jid = Some(address.to_non_ad_string());
    parent_key.from_me = Some(true);
    parent_key.id = Some(parent_id.0.clone());
    let mut prepared = Vec::new();
    for item in items {
        let Some(child) = prepare_album_child(&core, client_ref, &chat, item, &parent_key).await
        else {
            continue;
        };
        prepared.push(child);
    }
    if prepared.len() < 2 {
        for child in prepared {
            if core
                .checked(core.store.delete_message(&chat, &child.id))
                .is_some()
            {
                core.emit(BackendEvent::MessageRemoved {
                    chat: chat.clone(),
                    message_id: child.id,
                });
            }
        }
        return Vec::new();
    }
    let images = prepared
        .iter()
        .filter(|child| matches!(child.kind, MessageKind::Image { .. }))
        .count() as u32;
    let videos = prepared
        .iter()
        .filter(|child| matches!(child.kind, MessageKind::Video { .. }))
        .count() as u32;
    let mut album_message = wa::message::AlbumMessage::default();
    album_message.expected_image_count = Some(images);
    album_message.expected_video_count = Some(videos);
    if let Some(context) = reply_context(&core, &chat, reply_to.as_ref(), reply_chat.as_ref()) {
        album_message.context_info = MessageField::some(context);
    }
    let mut parent = wa::Message::default();
    parent.album_message = MessageField::some(album_message);
    let ephemeral = core.get_chat(&chat).map_or(0, |c| c.ephemeral_expiration);
    if let Err(error) = send(
        Some(client_ref),
        &chat,
        &parent_id,
        parent,
        ephemeral,
    )
    .await
    {
        for child in &prepared {
            fail(&core, &chat, &child.id, &error);
        }
        return Vec::new();
    }
    prepared
        .into_iter()
        .map(|child| Delivery {
            chat: chat.clone(),
            id: child.id,
            message: child.wrapped,
        })
        .collect()
}

async fn prepare_album_child(
    core: &Core,
    client: &Client,
    chat: &ChatId,
    item: crate::domain::AlbumItem,
    parent_key: &wa::MessageKey,
) -> Option<PreparedAlbumItem> {
    let (mut size, mut mime) = match validate_attachment(&item.path, item.kind).await {
        Ok(info) => info,
        Err(message) => {
            core.error(Some(chat.clone()), message);
            return None;
        }
    };
    let file_name = item
        .path
        .file_name()
        .map_or_else(|| "file".to_owned(), |n| n.to_string_lossy().into_owned());
    let prepared_image = if item.kind == OutgoingMediaKind::Image {
        process_outgoing_image(&item.path, item.hd)
    } else {
        None
    };
    let mut extension = item
        .path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_owned();
    if prepared_image
        .as_ref()
        .is_some_and(|image| image.encoded.is_some())
    {
        extension = "jpg".to_owned();
        mime = "image/jpeg";
    }
    let item_id = new_message_id();
    let cached = core.media_path(chat, &item_id, &extension);
    let copied = tokio::fs::create_dir_all(&core.media_dir).await.is_ok()
        && match prepared_image.as_ref().and_then(|image| image.encoded.as_ref()) {
            Some(bytes) => tokio::fs::write(&cached, bytes).await.is_ok(),
            None => tokio::fs::copy(&item.path, &cached).await.is_ok(),
        };
    if let Some(prepared) = &prepared_image
        && prepared.encoded.is_some()
        && copied
        && let Ok(metadata) = tokio::fs::metadata(&cached).await
    {
        size = metadata.len();
    }
    let mut dimensions = prepared_image.as_ref().map(|image| (image.width, image.height));
    if dimensions.is_none() && item.kind == OutgoingMediaKind::Image {
        dimensions = image_dimensions(&item.path);
    }
    if dimensions.is_none() && item.kind == OutgoingMediaKind::Image {
        dimensions = read_head(&item.path).await.and_then(|bytes| image_size(&bytes));
    }
    let mut thumbnail_path = None;
    if copied
        && let Some(thumbnail) = prepared_image
            .as_ref()
            .map(|image| image.thumbnail.as_slice())
    {
        let thumb_path = cached.with_extension("thumb.jpg");
        if tokio::fs::write(&thumb_path, thumbnail).await.is_ok() {
            thumbnail_path = Some(thumb_path);
        }
    }
    let bytes = match tokio::fs::read(if copied { &cached } else { &item.path }).await {
        Ok(bytes) => bytes,
        Err(error) => {
            tracing::warn!(error = %error, "could not read album item");
            core.error(Some(chat.clone()), "Could not read the file");
            return None;
        }
    };
    let media_type = match item.kind {
        OutgoingMediaKind::Image => MediaType::Image,
        _ => MediaType::Video,
    };
    let uploaded = match tokio::time::timeout(
        UPLOAD_TIMEOUT,
        client.upload(bytes, media_type, UploadOptions::new()),
    )
    .await
    {
        Ok(Ok(uploaded)) => uploaded,
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "album media upload failed");
            core.error(Some(chat.clone()), "Could not upload the album");
            return None;
        }
        Err(_) => {
            core.error(Some(chat.clone()), "Upload timed out");
            return None;
        }
    };
    let media = MediaMeta {
        mime_type: mime.to_owned(),
        size_bytes: Some(size),
        width: dimensions.map(|d| d.0),
        height: dimensions.map(|d| d.1),
        local_path: Some(if copied { cached } else { item.path }),
        thumbnail_path,
        status: MediaStatus::Ready,
        ..MediaMeta::default()
    };
    let kind = build_attachment_kind(
        item.kind,
        media,
        file_name,
        item.caption,
        None,
        item.gif_playback,
        false,
    );
    let inner = media_message_fields(&kind, uploaded.into(), None)?;
    let wrapped = whatsapp_rust::wacore::proto_helpers::wrap_as_album_child(
        inner,
        parent_key.clone(),
    );
    let mut pending_item = pending(core, chat, kind.clone(), None, None);
    pending_item.id = item_id.clone();
    record(core, &pending_item, Some(&wrapped))?;
    Some(PreparedAlbumItem {
        kind,
        wrapped,
        id: pending_item.id,
    })
}
