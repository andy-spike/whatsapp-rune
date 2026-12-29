use super::*;
use async_trait::async_trait;

pub struct AlbumRequest {
    pub chat: ChatId,
    pub items: Vec<crate::domain::AlbumItem>,
    pub reply_to: Option<MessageId>,
    pub reply_chat: Option<ChatId>,
}

#[async_trait]
pub trait AlbumTransport: MediaUploader + Send + Sync {
    async fn send_message(
        &self,
        chat: ChatId,
        id: MessageId,
        message: wa::Message,
        ephemeral: u32,
    ) -> Result<(), String>;

    fn is_logged_in(&self) -> bool {
        false
    }
}

struct ClientTransport {
    uploader: ClientUploader,
    client: Option<Arc<Client>>,
}

#[async_trait]
impl MediaUploader for ClientTransport {
    async fn upload_media(
        &self,
        id: &MessageId,
        bytes: Vec<u8>,
        media_type: MediaType,
    ) -> Result<UploadFields, String> {
        self.uploader.upload_media(id, bytes, media_type).await
    }

    async fn upload_file(
        &self,
        core: &Core,
        id: &MessageId,
        path: &Path,
        media_type: MediaType,
        size_bytes: u64,
    ) -> Result<UploadFields, String> {
        self.uploader
            .upload_file(core, id, path, media_type, size_bytes)
            .await
    }
}

#[async_trait]
impl AlbumTransport for ClientTransport {
    async fn send_message(
        &self,
        chat: ChatId,
        id: MessageId,
        message: wa::Message,
        ephemeral: u32,
    ) -> Result<(), String> {
        send(self.client.as_deref(), &chat, &id, message, ephemeral).await
    }

    fn is_logged_in(&self) -> bool {
        self.client.as_ref().is_some_and(|c| c.is_logged_in())
    }
}

pub async fn album(core: Arc<Core>, client: Option<Arc<Client>>, request: AlbumRequest) {
    let transport = Arc::new(ClientTransport {
        uploader: ClientUploader {
            client: client.clone(),
        },
        client,
    });
    album_with(core, transport, request).await;
}

pub async fn album_with(
    core: Arc<Core>,
    transport: Arc<dyn AlbumTransport>,
    request: AlbumRequest,
) {
    let AlbumRequest {
        chat,
        items,
        reply_to,
        reply_chat,
    } = request;
    let chat = core.resolve_merged(&chat);
    if items.len() < 2 {
        core.error(Some(chat), "An album needs at least two photos or videos");
        return;
    }
    if items.iter().any(|item| {
        !matches!(
            item.kind,
            OutgoingMediaKind::Image | OutgoingMediaKind::Video
        )
    }) {
        core.error(Some(chat), "Albums can only contain photos and videos");
        return;
    }
    if jid_of(chat.as_str()).is_err() {
        core.error(Some(chat), "Invalid chat address");
        return;
    }
    let mut staged: Vec<MessageItem> = Vec::new();
    for item in items {
        let attachment = Attachment {
            chat: chat.clone(),
            path: item.path,
            kind: item.kind,
            caption: item.caption,
            reply_to: None,
            reply_chat: None,
            voice: None,
            view_once: false,
            hd: item.hd,
            gif_playback: item.gif_playback,
            video_note: false,
        };
        if let Some(staged_item) = stage_attachment(&core, attachment).await {
            staged.push(staged_item);
        }
    }
    if staged.is_empty() {
        return;
    }
    if staged.len() == 1 {
        let mut item = staged.remove(0);
        apply_reply_to_item(&core, &chat, &mut item, reply_to.as_ref(), reply_chat.as_ref());
        let uploader: &dyn MediaUploader = transport.as_ref();
        if let Some(delivery) = upload_with(&core, uploader, &item).await {
            deliver_transport(core.clone(), transport.clone(), delivery).await;
        }
        return;
    }
    let epoch = core.wipe_epoch();
    let _upload_guards: Vec<_> = staged
        .iter()
        .map(|item| core.begin_uploading(&item.id))
        .collect();
    let semaphore = Arc::new(tokio::sync::Semaphore::new(2));
    let mut jobs = tokio::task::JoinSet::new();
    for (position, item) in staged.iter().enumerate() {
        let core = core.clone();
        let transport = transport.clone();
        let semaphore = semaphore.clone();
        let media = item.kind.media().cloned();
        let media_type = media_type_for(&item.kind);
        let item_id = item.id.clone();
        jobs.spawn(async move {
            let _permit = semaphore.acquire_owned().await;
            let _ = _permit;
            let Some(media) = media else {
                return (position, Err("Nothing to upload".to_owned()));
            };
            let Some(path) = media.local_path else {
                return (position, Err("The file is gone".to_owned()));
            };
            let size_bytes = match tokio::fs::metadata(&path).await {
                Ok(meta) => meta.len(),
                Err(error) => {
                    tracing::warn!(error = %error, "could not stat album attachment for upload");
                    return (position, Err("Could not read the file".to_owned()));
                }
            };
            (
                position,
                transport
                    .upload_file(&core, &item_id, &path, media_type, size_bytes)
                    .await,
            )
        });
    }
    let mut results: Vec<Option<Result<UploadFields, String>>> =
        (0..staged.len()).map(|_| None).collect();
    while let Some(joined) = jobs.join_next().await {
        if let Ok((position, result)) = joined {
            results[position] = Some(result);
        }
    }
    if core.is_fenced(epoch) {
        return;
    }
    let chat = core.resolve_merged(&chat);
    let mut successes: Vec<(MessageItem, wa::Message)> = Vec::new();
    for (position, item) in staged.into_iter().enumerate() {
        let result = results[position]
            .take()
            .unwrap_or_else(|| Err("Upload failed".to_owned()));
        match result {
            Ok(uploaded) => match media_message_fields(&item.kind, uploaded, None) {
                Some(inner) => successes.push((item, inner)),
                None => fail(&core, &chat, &item.id, "Nothing to upload"),
            },
            Err(error) => fail(&core, &chat, &item.id, &error),
        }
    }
    successes.retain(|(item, _)| child_sendable(&core, &chat, &item.id));
    if successes.is_empty() {
        return;
    }
    if successes.len() == 1 {
        let (mut item, mut inner) = successes.remove(0);
        apply_reply_to_item(&core, &chat, &mut item, reply_to.as_ref(), reply_chat.as_ref());
        if let Some(context) =
            reply_context(&core, &chat, reply_to.as_ref(), reply_chat.as_ref())
        {
            set_single_context(&mut inner, context);
        }
        let ephemeral = core.get_chat(&chat).map_or(0, |s| s.ephemeral_expiration);
        apply_ephemeral_expiration_recursive(&mut inner, ephemeral);
        if core.is_fenced(epoch) || !child_sendable(&core, &chat, &item.id) {
            return;
        }
        let _ = core.checked(
            core.store
                .set_raw_message(&chat, &item.id, &inner.encode_to_vec()),
        );
        drop(_upload_guards);
        deliver_transport(
            core.clone(),
            transport.clone(),
            Delivery {
                chat: chat.clone(),
                id: item.id,
                message: inner,
                mode: DeliveryMode::Initial,
            },
        )
        .await;
        return;
    }
    if core.is_fenced(epoch) {
        return;
    }
    let images = successes
        .iter()
        .filter(|(item, _)| matches!(item.kind, MessageKind::Image { .. }))
        .count() as u32;
    let videos = successes
        .iter()
        .filter(|(item, _)| matches!(item.kind, MessageKind::Video { .. }))
        .count() as u32;
    let Ok(address) = jid_of(chat.as_str()) else {
        for (item, _) in &successes {
            fail(&core, &chat, &item.id, "Invalid chat address");
        }
        return;
    };
    let parent_id = new_message_id();
    let mut parent_key = wa::MessageKey::default();
    parent_key.remote_jid = Some(address.to_non_ad_string());
    parent_key.from_me = Some(true);
    parent_key.id = Some(parent_id.0.clone());
    let mut album_message = wa::message::AlbumMessage::default();
    album_message.expected_image_count = Some(images);
    album_message.expected_video_count = Some(videos);
    if let Some(context) = reply_context(&core, &chat, reply_to.as_ref(), reply_chat.as_ref()) {
        album_message.context_info = MessageField::some(context);
    }
    let mut parent = wa::Message::default();
    parent.album_message = MessageField::some(album_message);
    let ephemeral = core.get_chat(&chat).map_or(0, |c| c.ephemeral_expiration);
    if let Err(error) = transport
        .send_message(chat.clone(), parent_id, parent, ephemeral)
        .await
    {
        for (item, _) in &successes {
            fail(&core, &chat, &item.id, &error);
        }
        return;
    }
    if core.is_fenced(epoch) {
        return;
    }
    let chat = core.resolve_merged(&chat);
    let ephemeral = core.get_chat(&chat).map_or(0, |s| s.ephemeral_expiration);
    let mut deliveries: Vec<Delivery> = Vec::with_capacity(successes.len());
    for (item, mut inner) in successes {
        if !child_sendable(&core, &chat, &item.id) {
            continue;
        }
        apply_ephemeral_expiration_recursive(&mut inner, ephemeral);
        let wrapped =
            whatsapp_rust::wacore::proto_helpers::wrap_as_album_child(inner, parent_key.clone());
        let _ = core.checked(
            core.store
                .set_raw_message(&chat, &item.id, &wrapped.encode_to_vec()),
        );
        deliveries.push(Delivery {
            chat: chat.clone(),
            id: item.id,
            message: wrapped,
            mode: DeliveryMode::Initial,
        });
    }
    drop(_upload_guards);
    for delivery in deliveries {
        deliver_transport(core.clone(), transport.clone(), delivery).await;
    }
}

fn child_sendable(core: &Core, chat: &ChatId, id: &MessageId) -> bool {
    core.checked(core.store.get_message(chat, id))
        .flatten()
        .is_some_and(|m| !m.deleted && m.receipt == ReceiptState::Pending)
}

fn apply_reply_to_item(
    core: &Core,
    chat: &ChatId,
    item: &mut MessageItem,
    reply_to: Option<&MessageId>,
    reply_chat: Option<&ChatId>,
) {
    let quote = quoted_reply(core, chat, reply_to, reply_chat);
    if quote.is_none() {
        return;
    }
    item.reply_to = quote;
    let _ = core.checked(core.store.replace_message(item));
}

fn set_single_context(message: &mut wa::Message, context: wa::ContextInfo) {
    if let Some(image) = message.image_message.as_option_mut() {
        image.context_info = MessageField::some(context);
    } else if let Some(video) = message.video_message.as_option_mut() {
        video.context_info = MessageField::some(context);
    } else if let Some(video) = message.ptv_message.as_option_mut() {
        video.context_info = MessageField::some(context);
    }
}

async fn deliver_transport(
    core: Arc<Core>,
    transport: Arc<dyn AlbumTransport>,
    delivery: Delivery,
) {
    let retry_core = core.clone();
    let retry_transport = transport.clone();
    let phase = deliver_with(core, delivery, move |chat, id, message, ephemeral| {
        let transport = transport.clone();
        async move {
            transport
                .send_message(chat, id, message, ephemeral)
                .await
        }
    })
    .await;
    if phase == DeliveryPhase::QueuedOffline && retry_transport.is_logged_in() {
        retry_core.schedule_offline_flush();
    }
}
