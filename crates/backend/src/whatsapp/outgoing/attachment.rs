use super::*;
use async_trait::async_trait;

pub struct Attachment {
    pub chat: ChatId,
    pub path: PathBuf,
    pub kind: OutgoingMediaKind,
    pub caption: Option<String>,
    pub reply_to: Option<MessageId>,
    pub reply_chat: Option<ChatId>,
    pub voice: Option<(u32, Vec<u8>)>,
    pub view_once: bool,
    pub hd: bool,
    pub gif_playback: bool,
    pub video_note: bool,
}

#[async_trait]
pub trait MediaUploader: Send + Sync {
    async fn upload_media(
        &self,
        id: &MessageId,
        bytes: Vec<u8>,
        media_type: MediaType,
    ) -> Result<UploadFields, String>;

    async fn upload_file(
        &self,
        core: &Core,
        id: &MessageId,
        path: &Path,
        media_type: MediaType,
        size_bytes: u64,
    ) -> Result<UploadFields, String> {
        let permits = upload_memory_permits_for(size_bytes);
        let _budget = core
            .upload_memory_permits()
            .acquire_many(permits)
            .await
            .map_err(|_| "Upload canceled".to_owned())?;
        let bytes = tokio::fs::read(path).await.map_err(|error| {
            tracing::warn!(error = %error, "could not read attachment for upload");
            "Could not read the file".to_owned()
        })?;
        self.upload_media(id, bytes, media_type).await
    }
}

pub struct ClientUploader {
    pub client: Option<Arc<Client>>,
}

#[async_trait]
impl MediaUploader for ClientUploader {
    async fn upload_media(
        &self,
        _id: &MessageId,
        bytes: Vec<u8>,
        media_type: MediaType,
    ) -> Result<UploadFields, String> {
        let Some(client) = self.client.as_ref() else {
            return Err(NOT_CONNECTED.to_owned());
        };
        let timeout = upload_timeout_for(bytes.len() as u64);
        match tokio::time::timeout(
            timeout,
            client.upload(bytes, media_type, UploadOptions::new()),
        )
        .await
        {
            Ok(Ok(uploaded)) => Ok(uploaded.into()),
            Ok(Err(error)) => {
                tracing::warn!(error = %error, "media upload failed");
                Err(error.to_string())
            }
            Err(_) => {
                tracing::warn!("media upload timed out");
                Err("Upload timed out".to_owned())
            }
        }
    }

    async fn upload_file(
        &self,
        core: &Core,
        _id: &MessageId,
        path: &Path,
        media_type: MediaType,
        size_bytes: u64,
    ) -> Result<UploadFields, String> {
        let Some(client) = self.client.as_ref() else {
            return Err(NOT_CONNECTED.to_owned());
        };
        upload_file_media(core, client, path, media_type, size_bytes)
            .await
            .map(Into::into)
    }
}

pub async fn validate_attachment(
    path: &Path,
    kind: OutgoingMediaKind,
) -> Result<(u64, &'static str), &'static str> {
    let size = match tokio::fs::metadata(path).await {
        Ok(meta) if meta.is_file() && meta.len() > 0 => meta.len(),
        _ => return Err("Could not read the file"),
    };
    if size > MAX_UPLOAD_BYTES {
        return Err("Files larger than 2 GB cannot be sent");
    }
    let mime = mime_for(path, kind);
    if kind == OutgoingMediaKind::Sticker && mime != "image/webp" {
        return Err("Stickers must be WebP images");
    }
    Ok((size, mime))
}

pub fn build_attachment_kind(
    kind: OutgoingMediaKind,
    media: MediaMeta,
    file_name: String,
    caption: Option<String>,
    voice: Option<(u32, Vec<u8>)>,
    gif_playback: bool,
    video_note: bool,
) -> MessageKind {
    let caption = caption.filter(|c| !c.trim().is_empty());
    match kind {
        OutgoingMediaKind::Image => MessageKind::Image { media, caption },
        OutgoingMediaKind::Video => MessageKind::Video {
            media,
            caption,
            duration_secs: None,
            gif_playback,
            ptv: video_note && !gif_playback,
        },
        OutgoingMediaKind::Audio => {
            let ptt = voice.is_some();
            let (duration_secs, waveform) = voice.unzip();
            MessageKind::Audio {
                media,
                duration_secs,
                ptt,
                waveform: waveform.unwrap_or_default(),
            }
        }
        OutgoingMediaKind::Document => MessageKind::Document {
            media,
            file_name,
            caption,
        },
        OutgoingMediaKind::Sticker => MessageKind::Sticker { media, sound: None },
    }
}

async fn open_private_file(path: &Path) -> std::io::Result<tokio::fs::File> {
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o600);
    options.open(path).await
}

async fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut file = open_private_file(path).await?;
    let result = file.write_all(bytes).await;
    if result.is_ok() {
        return file.flush().await;
    }
    drop(file);
    let _ = tokio::fs::remove_file(path).await;
    result
}

async fn copy_private_file(src: &Path, dst: &Path) -> std::io::Result<u64> {
    let mut reader = tokio::fs::File::open(src).await?;
    let mut writer = open_private_file(dst).await?;
    let result = tokio::io::copy(&mut reader, &mut writer).await;
    if result.is_ok() {
        return match tokio::io::AsyncWriteExt::flush(&mut writer).await {
            Ok(()) => result,
            Err(error) => {
                drop(writer);
                let _ = tokio::fs::remove_file(dst).await;
                Err(error)
            }
        };
    }
    drop(writer);
    let _ = tokio::fs::remove_file(dst).await;
    result
}

pub async fn stage_attachment(core: &Core, attachment: Attachment) -> Option<MessageItem> {
    let Attachment {
        chat,
        path,
        mut kind,
        caption,
        reply_to,
        reply_chat,
        voice,
        view_once,
        hd,
        mut gif_playback,
        video_note,
    } = attachment;
    let (mut size, mut mime) = match validate_attachment(&path, kind).await {
        Ok(info) => info,
        Err(message) => {
            core.error(Some(chat), message);
            return None;
        }
    };
    if video_note && kind != OutgoingMediaKind::Video {
        core.error(Some(chat), "Video notes need a video file");
        return None;
    }
    let is_gif_file = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"));
    let transcode_gif = kind == OutgoingMediaKind::Image && (gif_playback || is_gif_file);
    let file_name = path
        .file_name()
        .map_or_else(|| "file".to_owned(), |n| n.to_string_lossy().into_owned());
    let mut item = pending(
        core,
        &chat,
        MessageKind::System(String::new()),
        reply_to.as_ref(),
        reply_chat.as_ref(),
    );
    let mut extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_owned();
    let prepared = if kind == OutgoingMediaKind::Image && !transcode_gif {
        let source = path.clone();
        match tokio::task::spawn_blocking(move || process_outgoing_image(&source, hd))
            .await
            .ok()
            .flatten()
        {
            Some(image) if image.encoded.is_some() => Some(image),
            _ => {
                core.error(Some(chat), "Couldn't process that image");
                return None;
            }
        }
    } else {
        None
    };
    if transcode_gif {
        kind = OutgoingMediaKind::Video;
        gif_playback = true;
        mime = "video/mp4";
        extension = "mp4".to_owned();
    } else if prepared
        .as_ref()
        .is_some_and(|image| image.encoded.is_some())
    {
        extension = "jpg".to_owned();
        mime = "image/jpeg";
    }
    let cached = core.media_path(&chat, &item.id, &extension);
    let media_dir = core.media_dir.clone();
    let dir_ready = tokio::task::spawn_blocking(move || {
        crate::domain::platform_fs::create_private_dir(&media_dir)
    })
    .await
    .is_ok_and(|res| res.is_ok());
    let view_once_voice = kind == OutgoingMediaKind::Audio && voice.is_some();
    let is_view_once = view_once
        && (matches!(kind, OutgoingMediaKind::Image | OutgoingMediaKind::Video)
            || view_once_voice);
    let mut gif_video = None;
    let copied = if transcode_gif {
        if !dir_ready {
            core.error(Some(chat), "Couldn't prepare the video for sending.");
            return None;
        }
        match transcode_gif_and_inspect(&core.cache_dir, &path, &cached, !is_view_once).await {
            Ok(info) => {
                gif_video = Some(info);
                true
            }
            Err(error) => {
                let _ = tokio::fs::remove_file(&cached).await;
                tracing::warn!(error = %error, "could not transcode outgoing gif");
                core.error(Some(chat), crate::media::video_prep_user_error(&error));
                return None;
            }
        }
    } else if kind == OutgoingMediaKind::Video {
        if !dir_ready {
            core.error(Some(chat), "Couldn't prepare the video for sending.");
            return None;
        }
        if let Err(error) = strip_video_to_path(&path, &cached).await {
            let _ = tokio::fs::remove_file(&cached).await;
            tracing::warn!(error = %error, "could not strip outgoing video metadata");
            core.error(Some(chat), crate::media::video_prep_user_error(&error));
            return None;
        }
        true
    } else {
        dir_ready
            && match prepared.as_ref().and_then(|image| image.encoded.as_ref()) {
                Some(bytes) => write_private_file(&cached, bytes).await.is_ok(),
                None => copy_private_file(&path, &cached).await.is_ok(),
            }
    };
    if kind == OutgoingMediaKind::Image && !copied {
        core.error(Some(chat), "Couldn't process that image");
        return None;
    }
    if copied
        && (kind == OutgoingMediaKind::Video
            || prepared.as_ref().is_some_and(|image| image.encoded.is_some()))
        && let Ok(metadata) = tokio::fs::metadata(&cached).await
    {
        size = metadata.len();
    }
    let mut dimensions = gif_video
        .as_ref()
        .and_then(|info| info.dimensions)
        .or_else(|| prepared.as_ref().map(|image| (image.width, image.height)));
    if dimensions.is_none() && matches!(kind, OutgoingMediaKind::Image | OutgoingMediaKind::Sticker)
    {
        dimensions = image_dimensions(&path);
    }
    if dimensions.is_none() && matches!(kind, OutgoingMediaKind::Image) {
        dimensions = read_head(&path).await.and_then(|bytes| image_size(&bytes));
    }
    let mut thumbnail_path = None;
    if copied
        && !is_view_once
        && let Some(thumbnail) = gif_video
            .as_ref()
            .and_then(|info| info.thumbnail.as_deref())
            .or_else(|| prepared.as_ref().map(|image| image.thumbnail.as_slice()))
    {
        let thumb_path = cached.with_extension("thumb.jpg");
        if write_private_file(&thumb_path, thumbnail).await.is_ok() {
            thumbnail_path = Some(thumb_path);
        }
    }
    let media = MediaMeta {
        mime_type: mime.to_owned(),
        size_bytes: Some(size),
        width: dimensions.map(|d| d.0),
        height: dimensions.map(|d| d.1),
        local_path: Some(if copied {
            cached.clone()
        } else {
            path.clone()
        }),
        thumbnail_path: thumbnail_path.clone(),
        status: MediaStatus::Ready,
        ..MediaMeta::default()
    };
    item.kind =
        build_attachment_kind(kind, media, file_name, caption, voice, gif_playback, video_note);
    if let (Some(info), MessageKind::Video { duration_secs, .. }) = (gif_video, &mut item.kind) {
        *duration_secs = info.duration_secs;
    }
    item.view_once = is_view_once;
    let Some(saved_chat) = record(core, &item, None) else {
        if copied {
            let _ = tokio::fs::remove_file(&cached).await;
            if let Some(thumb) = thumbnail_path {
                let _ = tokio::fs::remove_file(&thumb).await;
            }
        }
        return None;
    };
    if copied && is_app_temp_file(core, &path) {
        let _ = tokio::fs::remove_file(&path).await;
    }
    item.chat_id = saved_chat;
    Some(item)
}

pub async fn attachment(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    attachment: Attachment,
) -> Option<Delivery> {
    let item = stage_attachment(&core, attachment).await?;
    if matches!(item.kind, MessageKind::Sticker { .. }) {
        record_sent_sticker(&core, &item);
    }
    upload(&core, client, &item).await
}

pub fn record_sent_sticker(core: &Core, item: &MessageItem) {
    let MessageKind::Sticker { media, .. } = &item.kind else {
        return;
    };
    let Some(path) = media.local_path.as_deref() else {
        return;
    };
    let timestamp = item.timestamp;
    let (width, height) = (media.width, media.height);
    let path = path.to_path_buf();
    core.update_sticker_catalog(|catalog| {
        catalog.record_sent_file(&path, timestamp, width, height)
    });
}

pub fn image_thumbnail(media: &MediaMeta) -> Option<Vec<u8>> {
    if let Some(path) = media.thumbnail_path.as_deref()
        && let Ok(bytes) = std::fs::read(path)
        && !bytes.is_empty()
    {
        return Some(bytes);
    }
    let path = media.local_path.as_deref()?;
    generate_jpeg_thumbnail(path, THUMBNAIL_MAX_SIDE)
}

pub async fn read_head(path: &std::path::Path) -> Option<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(path).await.ok()?;
    let mut head = Vec::with_capacity(256 * 1024);
    file.take(256 * 1024).read_to_end(&mut head).await.ok()?;
    Some(head)
}

pub fn is_app_temp_file(core: &Core, path: &std::path::Path) -> bool {
    let Some(cache_root) = core.media_dir.parent() else {
        return false;
    };
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let in_paste = path.parent() == Some(cache_root.join("paste").as_path());
    let recorded = path.parent() == Some(cache_root) && name.starts_with("tmp-");
    in_paste || recorded
}

pub fn media_type_for(kind: &MessageKind) -> MediaType {
    match kind {
        MessageKind::Image { .. } => MediaType::Image,
        MessageKind::Video { .. } => MediaType::Video,
        MessageKind::Audio { ptt: true, .. } => MediaType::Ptt,
        MessageKind::Audio { .. } => MediaType::Audio,
        MessageKind::Sticker { .. } => MediaType::Sticker,
        _ => MediaType::Document,
    }
}

pub async fn upload(
    core: &Core,
    client: Option<Arc<Client>>,
    item: &MessageItem,
) -> Option<Delivery> {
    let uploader = ClientUploader { client };
    upload_with(core, &uploader, item).await
}

pub(crate) fn upload_memory_permits_for(size_bytes: u64) -> u32 {
    size_bytes
        .saturating_add(1_048_575)
        .checked_div(1_048_576)
        .unwrap_or(1)
        .clamp(1, 512) as u32
}

pub async fn upload_with(
    core: &Core,
    uploader: &dyn MediaUploader,
    item: &MessageItem,
) -> Option<Delivery> {
    let chat = core.resolve_merged(&item.chat_id);
    let _uploading = core.begin_uploading(&item.id);
    let mut phase = UploadPhase::Preparing;
    let uploaded = async {
        let media = item.kind.media().ok_or("Nothing to upload")?;
        let path = media.local_path.as_ref().ok_or("The file is gone")?;
        let size_bytes = tokio::fs::metadata(path)
            .await
            .map_err(|error| {
                tracing::warn!(error = %error, "could not stat attachment for upload");
                "Could not read the file".to_owned()
            })?
            .len();
        let (next, _) = step_upload(phase, UploadEvent::UploadStarted);
        phase = next;
        match uploader
            .upload_file(core, &item.id, path, media_type_for(&item.kind), size_bytes)
            .await
        {
            Ok(uploaded) => {
                let (next, _) = step_upload(phase, UploadEvent::UploadSucceeded);
                phase = next;
                Ok(uploaded)
            }
            Err(error) => Err(error),
        }
    }
    .await;
    let uploaded = match uploaded {
        Ok(uploaded) => uploaded,
        Err(error) => {
            let (_, effects) = step_upload(phase, UploadEvent::UploadFailed { error });
            report_upload_failure(core, &chat, &item.id, effects);
            return None;
        }
    };
    let chat = core.resolve_merged(&chat);
    let context = reply_context(
        core,
        &chat,
        item.reply_to.as_ref().map(|q| &q.message_id),
        item.reply_to.as_ref().and_then(|q| q.remote_jid.as_ref()),
    );
    let ephemeral = core
        .get_chat(&chat)
        .map_or(0, |s| s.ephemeral_expiration);
    let built = media_message_fields_with_view_once(&item.kind, uploaded, context, item.view_once)
        .ok_or_else(|| "Nothing to upload".to_owned())
        .map(|mut inner| {
            apply_ephemeral_expiration_recursive(&mut inner, ephemeral);
            wrap_view_once(inner, item.view_once)
        });
    match built {
        Ok(message) => {
            let (_, effects) = step_upload(phase, UploadEvent::Built);
            if effects
                .iter()
                .any(|effect| matches!(effect, UploadEffect::RawReady))
            {
                core.checked(
                    core.store
                        .set_raw_message(&chat, &item.id, &message.encode_to_vec()),
                );
                Some(Delivery {
                    chat,
                    id: item.id.clone(),
                    message,
                    mode: DeliveryMode::Initial,
                })
            } else {
                None
            }
        }
        Err(error) => {
            let (_, effects) = step_upload(phase, UploadEvent::BuildFailed { error });
            report_upload_failure(core, &chat, &item.id, effects);
            None
        }
    }
}

fn report_upload_failure(core: &Core, chat: &ChatId, id: &MessageId, effects: Vec<UploadEffect>) {
    for effect in effects {
        if let UploadEffect::ReportFailure { error } = effect {
            fail(core, chat, id, &error);
        }
    }
}
pub fn wrap_view_once(mut inner: wa::Message, view_once: bool) -> wa::Message {
    if !view_once {
        return inner;
    }
    let is_audio = inner.audio_message.is_set();
    if let Some(image) = inner.image_message.as_option_mut() {
        image.view_once = Some(true);
        image.jpeg_thumbnail = None;
    } else if let Some(video) = inner.video_message.as_option_mut() {
        video.view_once = Some(true);
        video.jpeg_thumbnail = None;
    } else if let Some(audio) = inner.audio_message.as_option_mut() {
        audio.view_once = Some(true);
    }
    let mut wrapper = wa::message::FutureProofMessage::default();
    wrapper.message = MessageField::some(inner);
    let mut outer = wa::Message::default();
    if is_audio {
        outer.view_once_message_v2_extension = MessageField::some(wrapper);
    } else {
        outer.view_once_message_v2 = MessageField::some(wrapper);
    }
    outer
}
pub struct UploadFields {
    pub url: String,
    pub direct_path: String,
    pub media_key: [u8; 32],
    pub file_enc_sha256: [u8; 32],
    pub file_sha256: [u8; 32],
    pub file_length: u64,
    pub media_key_timestamp: i64,
    pub streaming_sidecar: Option<Vec<u8>>,
}
impl From<UploadResponse> for UploadFields {
    fn from(up: UploadResponse) -> Self {
        Self {
            url: up.url,
            direct_path: up.direct_path,
            media_key: up.media_key,
            file_enc_sha256: up.file_enc_sha256,
            file_sha256: up.file_sha256,
            file_length: up.file_length,
            media_key_timestamp: up.media_key_timestamp,
            streaming_sidecar: up.streaming_sidecar,
        }
    }
}
pub fn media_message_fields(
    kind: &MessageKind,
    up: UploadFields,
    context: Option<wa::ContextInfo>,
) -> Option<wa::Message> {
    media_message_fields_with_view_once(kind, up, context, false)
}

pub fn media_message_fields_with_view_once(
    kind: &MessageKind,
    up: UploadFields,
    context: Option<wa::ContextInfo>,
    view_once: bool,
) -> Option<wa::Message> {
    let context = context.map_or_else(MessageField::none, MessageField::some);
    let mut message = wa::Message::default();
    macro_rules! upload_fields {
        ($target:ident) => {
            $target.url = Some(up.url);
            $target.direct_path = Some(up.direct_path);
            $target.media_key = Some(up.media_key.to_vec());
            $target.file_enc_sha256 = Some(up.file_enc_sha256.to_vec());
            $target.file_sha256 = Some(up.file_sha256.to_vec());
            $target.file_length = Some(up.file_length);
            $target.media_key_timestamp = Some(up.media_key_timestamp);
            $target.context_info = context;
        };
    }
    match kind {
        MessageKind::Image { media, caption } => {
            let mut image = wa::message::ImageMessage::default();
            upload_fields!(image);
            image.mimetype = Some(media.mime_type.clone());
            image.caption = caption.clone();
            image.width = media.width;
            image.height = media.height;
            image.jpeg_thumbnail = if view_once {
                None
            } else {
                image_thumbnail(media)
            };
            message.image_message = MessageField::some(image);
        }
        MessageKind::Video {
            media,
            caption,
            duration_secs,
            gif_playback,
            ptv,
        } => {
            let mut video = wa::message::VideoMessage::default();
            upload_fields!(video);
            video.mimetype = Some(media.mime_type.clone());
            video.caption = caption.clone();
            video.seconds = *duration_secs;
            video.gif_playback = gif_playback.then_some(true);
            video.streaming_sidecar = up.streaming_sidecar;
            if view_once {
                video.jpeg_thumbnail = None;
            }
            if *ptv {
                message.ptv_message = MessageField::some(video);
            } else {
                message.video_message = MessageField::some(video);
            }
        }
        MessageKind::Audio {
            media,
            duration_secs,
            ptt,
            waveform,
        } => {
            let mut audio = wa::message::AudioMessage::default();
            upload_fields!(audio);
            audio.mimetype = Some(media.mime_type.clone());
            audio.seconds = *duration_secs;
            audio.ptt = Some(*ptt);
            if !waveform.is_empty() {
                audio.waveform = Some(waveform.clone());
            }
            audio.streaming_sidecar = up.streaming_sidecar;
            message.audio_message = MessageField::some(audio);
        }
        MessageKind::Document {
            media,
            file_name,
            caption,
        } => {
            let mut document = wa::message::DocumentMessage::default();
            upload_fields!(document);
            document.mimetype = Some(media.mime_type.clone());
            document.file_name = Some(file_name.clone());
            document.title = Some(file_name.clone());
            document.caption = caption.clone();
            message.document_message = MessageField::some(document);
        }
        MessageKind::Sticker { media, .. } => {
            let mut sticker = wa::message::StickerMessage::default();
            upload_fields!(sticker);
            sticker.mimetype = Some(media.mime_type.clone());
            sticker.width = media.width;
            sticker.height = media.height;
            message.sticker_message = MessageField::some(sticker);
        }
        MessageKind::Text(_)
        | MessageKind::Poll { .. }
        | MessageKind::Event { .. }
        | MessageKind::Location { .. }
        | MessageKind::ContactCard { .. }
        | MessageKind::GroupInvite { .. }
        | MessageKind::System(_)
        | MessageKind::Unavailable
        | MessageKind::Unsupported
        | MessageKind::Call { .. }
        | MessageKind::Interactive { .. }
        | MessageKind::Product(_)
        | MessageKind::Order(_) => return None,
    }
    Some(message)
}

#[cfg(test)]
mod stage_tests {
    use super::*;
    use crate::media::test_dir::TestDir;
    use crate::storage::{ChatStore, SqliteChatStore};

    #[tokio::test]
    async fn stage_attachment_removes_cached_files_when_storage_fails() {
        let dir = TestDir::new();
        let app_db = dir.path().join("app.db");
        let cache_dir = dir.path().join("cache");
        let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
        let (_app, worker) = crate::bridge::channel(None);
        let core = Core::new(store.clone(), worker.sink(), cache_dir);
        let chat = ChatId::new("15550001111@s.whatsapp.net");
        store.upsert_chat(&core.blank_chat(&chat)).unwrap();
        let source = dir.path().join("photo.png");
        image::RgbaImage::from_pixel(20, 10, image::Rgba([20, 140, 90, 255]))
            .save(&source)
            .unwrap();
        let conn = rusqlite::Connection::open(&app_db).unwrap();
        conn.execute(
            "CREATE TRIGGER fail_msg_insert BEFORE INSERT ON messages
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
            [],
        )
        .unwrap();
        drop(conn);

        let staged = stage_attachment(
            &core,
            Attachment {
                chat,
                path: source.clone(),
                kind: OutgoingMediaKind::Image,
                caption: None,
                reply_to: None,
                reply_chat: None,
                voice: None,
                view_once: false,
                hd: false,
                gif_playback: false,
                video_note: false,
            },
        )
        .await;
        assert!(staged.is_none());
        assert!(source.exists());
        let remaining: Vec<_> = std::fs::read_dir(&core.media_dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .collect();
        assert!(remaining.is_empty());
    }
}
