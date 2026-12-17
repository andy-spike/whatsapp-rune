use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use image::GenericImageView;

use whatsapp_rust::download::MediaType;
use whatsapp_rust::prelude::{Client, MessageBuilderExt, MessageExt, wa};
use whatsapp_rust::upload::{UploadOptions, UploadResponse};
use whatsapp_rust::waproto::codec;
use whatsapp_rust::waproto::protobuf::{Message as _, MessageField};
use whatsapp_rust::{SendOptions, SendRequest};

use super::core::{Core, jid_of, lock, new_message_id, now, set_last};
use crate::bridge::{BackendEvent, OutgoingMediaKind};
use crate::domain::{
    ChatId, MediaMeta, MediaStatus, Mention, MessageId, MessageItem, MessageKind, QuotedMessage,
    ReceiptState, UserId,
};

const SEND_TIMEOUT: Duration = Duration::from_secs(90);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_UPLOAD_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const NOT_CONNECTED: &str = "Not connected to WhatsApp";

pub struct Delivery {
    pub chat: ChatId,
    pub id: MessageId,
    pub message: wa::Message,
}

fn record(core: &Core, item: &MessageItem, raw: Option<&wa::Message>) -> Option<ChatId> {
    let encoded = raw.map(whatsapp_rust::waproto::protobuf::Message::encode_to_vec);
    let (saved, _) = core.insert_message_with_chat(
        item.clone(),
        encoded.as_deref(),
        true,
        |chat, saved| {
            if saved.timestamp >= chat.last_message_ts {
                set_last(chat, saved);
            }
            chat.unread_count = 0;
        },
    )?;
    Some(saved.chat_id)
}

fn pending(
    core: &Core,
    chat: &ChatId,
    kind: MessageKind,
    reply_to: Option<&MessageId>,
) -> MessageItem {
    let reply_to = reply_to.and_then(|id| {
        let original = core.get_message(chat, id)?;
        let preview = original.kind.preview();
        let thumbnail_path = original.kind.quote_thumbnail();
        Some(QuotedMessage {
            message_id: original.id,
            sender_name: original.sender_name,
            preview,
            thumbnail_path,
        })
    });
    MessageItem {
        id: new_message_id(),
        chat_id: chat.clone(),
        sender_id: UserId::new(core.own().id()),
        sender_name: "You".to_owned(),
        outgoing: true,
        timestamp: now(),
        kind,
        reply_to,
        reactions: Vec::new(),
        receipt: ReceiptState::Pending,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
    }
}

pub fn raw_message(core: &Core, chat: &ChatId, id: &MessageId) -> Option<wa::Message> {
    let raw = core
        .checked(core.store.get_raw_message(chat, id))
        .flatten()?;
    codec::message_decode(&raw).ok()
}

fn reply_context(
    core: &Core,
    chat: &ChatId,
    reply_to: Option<&MessageId>,
) -> Option<wa::ContextInfo> {
    let original = core.get_message(chat, reply_to?)?;
    let quoted = match raw_message(core, chat, &original.id) {
        Some(raw) => *raw.prepare_for_quote(),
        None => wa::Message::text(original.kind.preview()),
    };
    let mut context = wa::ContextInfo::default();
    context.stanza_id = Some(original.id.0.clone());
    context.participant = Some(if original.outgoing {
        core.own().id()
    } else {
        core.wire_sender(&original)
    });
    context.quoted_message = MessageField::some(quoted);
    Some(context)
}

fn text_message(text: &str, context: Option<wa::ContextInfo>) -> wa::Message {
    match context {
        Some(context) => wa::Message::text_with_context(text, context),
        None => wa::Message::text(text),
    }
}

pub fn text(
    core: &Core,
    chat: &ChatId,
    body: String,
    reply_to: Option<&MessageId>,
    mentions: Vec<Mention>,
) -> Option<Delivery> {
    if body.trim().is_empty() {
        return None;
    }
    let mut context = reply_context(core, chat, reply_to);
    let wires: Vec<String> = mentions.iter().filter_map(|m| m.wire.clone()).collect();
    if !wires.is_empty() {
        context.get_or_insert_with(wa::ContextInfo::default).mentioned_jid = wires;
    }
    let message = text_message(&body, context);
    let mut item = pending(core, chat, MessageKind::Text(body), reply_to);
    item.mentions = mentions;
    let saved_chat = record(core, &item, Some(&message))?;
    Some(Delivery {
        chat: saved_chat,
        id: item.id,
        message,
    })
}

pub async fn deliver(core: Arc<Core>, client: Option<Arc<Client>>, delivery: Delivery) {
    let Delivery { chat, id, message } = delivery;
    let chat = core.resolve_merged(&chat);
    if core.checked(core.store.get_message(&chat, &id)) == Some(None) {
        lock(&core.sending).remove(id.as_str());
        return;
    }
    let result = send(client.as_deref(), &chat, &id, message).await;
    lock(&core.sending).remove(id.as_str());
    let chat = core.resolve_merged(&chat);
    match result {
        Ok(()) => {
            if core
                .get_message(&chat, &id)
                .is_some_and(|m| m.receipt == ReceiptState::Pending)
            {
                core.receipts(&chat, &[id], ReceiptState::Sent);
            }
        }
        Err(error) => fail(&core, &chat, &id, &error),
    }
}

fn fail(core: &Core, chat: &ChatId, id: &MessageId, error: &str) {
    lock(&core.sending).remove(id.as_str());
    core.receipts(chat, std::slice::from_ref(id), ReceiptState::Failed);
    core.error(Some(chat.clone()), format!("Message not sent: {error}"));
}

async fn send(
    client: Option<&Client>,
    chat: &ChatId,
    id: &MessageId,
    message: wa::Message,
) -> Result<(), String> {
    let client = client.ok_or(NOT_CONNECTED)?;
    let to = jid_of(chat.as_str())?;
    let id = whatsapp_rust::MessageId::new(id.as_str()).map_err(|e| e.to_string())?;
    let request =
        SendRequest::new(&to, message).with_options(SendOptions::default().with_message_id(id));
    tokio::time::timeout(SEND_TIMEOUT, client.send(request))
        .await
        .map_err(|_| "timed out".to_owned())?
        .map(drop)
        .map_err(|e| e.to_string())
}

pub fn mime_for(path: &Path, kind: OutgoingMediaKind) -> &'static str {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp4" | "m4v" => "video/mp4",
        "3gp" => "video/3gpp",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "ogg" | "opus" => "audio/ogg; codecs=opus",
        "amr" => "audio/amr",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "pdf" => "application/pdf",
        "txt" | "log" | "md" => "text/plain",
        "csv" => "text/csv",
        "json" => "application/json",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => match kind {
            OutgoingMediaKind::Image => "image/jpeg",
            OutgoingMediaKind::Video => "video/mp4",
            OutgoingMediaKind::Audio => "audio/ogg; codecs=opus",
            OutgoingMediaKind::Sticker => "image/webp",
            OutgoingMediaKind::Document => "application/octet-stream",
        },
    }
}

pub const THUMBNAIL_MAX_SIDE: u32 = 320;
pub const STANDARD_IMAGE_MAX_SIDE: u32 = 1600;
pub const HD_IMAGE_MAX_SIDE: u32 = 4096;
const THUMBNAIL_JPEG_QUALITY: u8 = 78;
const STANDARD_JPEG_QUALITY: u8 = 84;
const HD_JPEG_QUALITY: u8 = 90;

pub struct OutgoingImage {
    pub width: u32,
    pub height: u32,
    pub thumbnail: Vec<u8>,
    pub encoded: Option<Vec<u8>>,
}

fn decode_image(path: &Path) -> Option<image::DynamicImage> {
    image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()
}

fn fit_within(image: &image::DynamicImage, max_side: u32) -> image::DynamicImage {
    let (w, h) = (image.width(), image.height());
    let longest = w.max(h);
    if longest <= max_side || longest == 0 {
        return image.clone();
    }
    let scale = max_side as f32 / longest as f32;
    let new_w = ((w as f32 * scale).round() as u32).max(1);
    let new_h = ((h as f32 * scale).round() as u32).max(1);
    image.resize_exact(new_w, new_h, image::imageops::FilterType::Triangle)
}

fn encode_jpeg(image: &image::DynamicImage, quality: u8) -> Option<Vec<u8>> {
    let rgb = image.to_rgb8();
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
    encoder.encode_image(&rgb).ok()?;
    Some(out)
}

pub fn encode_jpeg_thumbnail(image: &image::DynamicImage, max_side: u32) -> Option<Vec<u8>> {
    let resized = fit_within(image, max_side);
    encode_jpeg(&resized, THUMBNAIL_JPEG_QUALITY)
}

pub fn generate_jpeg_thumbnail(path: &Path, max_side: u32) -> Option<Vec<u8>> {
    let decoded = decode_image(path)?;
    encode_jpeg_thumbnail(&decoded, max_side)
}

pub fn image_dimensions(path: &Path) -> Option<(u32, u32)> {
    use image::ImageDecoder;
    use image::metadata::Orientation;
    let mut decoder = image::ImageReader::open(path)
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
    (w > 0 && h > 0).then_some(if turned { (h, w) } else { (w, h) })
}

pub fn process_outgoing_image(path: &Path, hd: bool) -> Option<OutgoingImage> {
    let decoded = decode_image(path)?;
    let (width, height) = (decoded.width(), decoded.height());
    if width == 0 || height == 0 {
        return None;
    }
    let thumbnail = encode_jpeg_thumbnail(&decoded, THUMBNAIL_MAX_SIDE)?;
    let max_side = if hd {
        HD_IMAGE_MAX_SIDE
    } else {
        STANDARD_IMAGE_MAX_SIDE
    };
    if hd && width.max(height) <= max_side {
        return Some(OutgoingImage {
            width,
            height,
            thumbnail,
            encoded: None,
        });
    }
    let resized = fit_within(&decoded, max_side);
    let quality = if hd {
        HD_JPEG_QUALITY
    } else {
        STANDARD_JPEG_QUALITY
    };
    let encoded = encode_jpeg(&resized, quality)?;
    let (out_w, out_h) = resized.dimensions();
    Some(OutgoingImage {
        width: out_w,
        height: out_h,
        thumbnail,
        encoded: Some(encoded),
    })
}

pub fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let be16 = |i: usize| {
        Some(u32::from(u16::from_be_bytes(
            bytes.get(i..i + 2)?.try_into().ok()?,
        )))
    };
    let le16 = |i: usize| {
        Some(u32::from(u16::from_le_bytes(
            bytes.get(i..i + 2)?.try_into().ok()?,
        )))
    };
    let be32 = |i: usize| Some(u32::from_be_bytes(bytes.get(i..i + 4)?.try_into().ok()?));
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some((be32(16)?, be32(20)?));
    }
    if bytes.starts_with(b"GIF8") {
        return Some((le16(6)?, le16(8)?));
    }
    if !bytes.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut at = 2;
    loop {
        if *bytes.get(at)? != 0xff {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        if (0xc0..=0xcf).contains(&marker) && ![0xc4, 0xc8, 0xcc].contains(&marker) {
            return Some((be16(at + 7)?, be16(at + 5)?));
        }
        at += 2 + be16(at + 2)? as usize;
    }
}

pub struct Attachment {
    pub chat: ChatId,
    pub path: PathBuf,
    pub kind: OutgoingMediaKind,
    pub caption: Option<String>,
    pub reply_to: Option<MessageId>,
    pub voice: Option<(u32, Vec<u8>)>,
    pub hd: bool,
    pub gif_playback: bool,
}

async fn validate_attachment(path: &Path, kind: OutgoingMediaKind) -> Result<(u64, &'static str), &'static str> {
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

fn build_attachment_kind(
    kind: OutgoingMediaKind,
    media: MediaMeta,
    file_name: String,
    caption: Option<String>,
    voice: Option<(u32, Vec<u8>)>,
    gif_playback: bool,
) -> MessageKind {
    let caption = caption.filter(|c| !c.trim().is_empty());
    match kind {
        OutgoingMediaKind::Image => MessageKind::Image { media, caption },
        OutgoingMediaKind::Video => MessageKind::Video {
            media,
            caption,
            duration_secs: None,
            gif_playback,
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

pub async fn attachment(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    attachment: Attachment,
) -> Option<Delivery> {
    let Attachment {
        chat,
        path,
        kind,
        caption,
        reply_to,
        voice,
        hd,
        gif_playback,
    } = attachment;
    let (mut size, mut mime) = match validate_attachment(&path, kind).await {
        Ok(info) => info,
        Err(message) => {
            core.error(Some(chat), message);
            return None;
        }
    };
    let file_name = path
        .file_name()
        .map_or_else(|| "file".to_owned(), |n| n.to_string_lossy().into_owned());

    let mut item = pending(
        &core,
        &chat,
        MessageKind::System(String::new()),
        reply_to.as_ref(),
    );
    let prepared = if kind == OutgoingMediaKind::Image {
        process_outgoing_image(&path, hd)
    } else {
        None
    };
    let mut extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_owned();
    if prepared.as_ref().is_some_and(|image| image.encoded.is_some()) {
        extension = "jpg".to_owned();
        mime = "image/jpeg";
    }
    let cached = core.media_path(&chat, &item.id, &extension);
    let copied = tokio::fs::create_dir_all(&core.media_dir).await.is_ok()
        && match prepared.as_ref().and_then(|image| image.encoded.as_ref()) {
            Some(bytes) => tokio::fs::write(&cached, bytes).await.is_ok(),
            None => tokio::fs::copy(&path, &cached).await.is_ok(),
        };
    if let Some(prepared) = &prepared
        && prepared.encoded.is_some()
        && copied
        && let Ok(metadata) = tokio::fs::metadata(&cached).await
    {
        size = metadata.len();
    }
    let mut dimensions = prepared.as_ref().map(|image| (image.width, image.height));
    if dimensions.is_none()
        && matches!(kind, OutgoingMediaKind::Image | OutgoingMediaKind::Sticker)
    {
        dimensions = image_dimensions(&path);
    }
    if dimensions.is_none() && matches!(kind, OutgoingMediaKind::Image) {
        dimensions = read_head(&path).await.and_then(|bytes| image_size(&bytes));
    }
    let mut thumbnail_path = None;
    if copied
        && let Some(thumbnail) = prepared.as_ref().map(|image| image.thumbnail.as_slice())
    {
        let thumb_path = cached.with_extension("thumb.jpg");
        if tokio::fs::write(&thumb_path, thumbnail).await.is_ok() {
            thumbnail_path = Some(thumb_path);
        }
    }
    if copied && is_app_temp_file(&core, &path) {
        let _ = tokio::fs::remove_file(&path).await;
    }
    let media = MediaMeta {
        mime_type: mime.to_owned(),
        size_bytes: Some(size),
        width: dimensions.map(|d| d.0),
        height: dimensions.map(|d| d.1),
        local_path: Some(if copied { cached } else { path }),
        thumbnail_path,
        status: MediaStatus::Ready,
        ..MediaMeta::default()
    };
    item.kind = build_attachment_kind(kind, media, file_name, caption, voice, gif_playback);
    let saved_chat = record(&core, &item, None)?;
    item.chat_id = saved_chat;
    if matches!(item.kind, MessageKind::Sticker { .. }) {
        record_sent_sticker(&core, &item);
    }
    upload(&core, client.as_deref(), &item).await
}

fn record_sent_sticker(core: &Core, item: &MessageItem) {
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

fn image_thumbnail(media: &MediaMeta) -> Option<Vec<u8>> {
    if let Some(path) = media.thumbnail_path.as_deref()
        && let Ok(bytes) = std::fs::read(path)
        && !bytes.is_empty()
    {
        return Some(bytes);
    }
    let path = media.local_path.as_deref()?;
    generate_jpeg_thumbnail(path, THUMBNAIL_MAX_SIDE)
}

async fn read_head(path: &std::path::Path) -> Option<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(path).await.ok()?;
    let mut head = Vec::with_capacity(256 * 1024);
    file.take(256 * 1024).read_to_end(&mut head).await.ok()?;
    Some(head)
}

fn is_app_temp_file(core: &Core, path: &std::path::Path) -> bool {
    let Some(cache_root) = core.media_dir.parent() else {
        return false;
    };
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let in_paste = path.parent() == Some(cache_root.join("paste").as_path());
    let recorded = path.parent() == Some(cache_root) && name.starts_with("tmp-");
    in_paste || recorded
}

async fn upload(core: &Core, client: Option<&Client>, item: &MessageItem) -> Option<Delivery> {
    let built = async {
        let client = client.ok_or(NOT_CONNECTED)?;
        let media = item.kind.media().ok_or("Nothing to upload")?;
        let path = media.local_path.as_ref().ok_or("The file is gone")?;
        let bytes = tokio::fs::read(path)
            .await
            .map_err(|_| "Could not read the file")?;
        let media_type = match item.kind {
            MessageKind::Image { .. } => MediaType::Image,
            MessageKind::Video { .. } => MediaType::Video,
            MessageKind::Audio { ptt: true, .. } => MediaType::Ptt,
            MessageKind::Audio { .. } => MediaType::Audio,
            MessageKind::Sticker { .. } => MediaType::Sticker,
            _ => MediaType::Document,
        };
        let uploaded = tokio::time::timeout(
            UPLOAD_TIMEOUT,
            client.upload(bytes, media_type, UploadOptions::new()),
        )
        .await
        .map_err(|_| "Upload timed out".to_owned())?
        .map_err(|e| e.to_string())?;
        let chat = core.resolve_merged(&item.chat_id);
        let context = reply_context(
            core,
            &chat,
            item.reply_to.as_ref().map(|q| &q.message_id),
        );
        media_message(&item.kind, uploaded, context).ok_or_else(|| "Nothing to upload".to_owned())
    };
    let chat = core.resolve_merged(&item.chat_id);
    match built.await {
        Ok(message) => {
            core.checked(core.store.set_raw_message(
                &chat,
                &item.id,
                &message.encode_to_vec(),
            ));
            Some(Delivery {
                chat,
                id: item.id.clone(),
                message,
            })
        }
        Err(error) => {
            fail(core, &chat, &item.id, &error);
            None
        }
    }
}

struct UploadFields {
    url: String,
    direct_path: String,
    media_key: [u8; 32],
    file_enc_sha256: [u8; 32],
    file_sha256: [u8; 32],
    file_length: u64,
    media_key_timestamp: i64,
    streaming_sidecar: Option<Vec<u8>>,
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

fn media_message(
    kind: &MessageKind,
    up: UploadResponse,
    context: Option<wa::ContextInfo>,
) -> Option<wa::Message> {
    media_message_fields(kind, up.into(), context)
}

fn media_message_fields(
    kind: &MessageKind,
    up: UploadFields,
    context: Option<wa::ContextInfo>,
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
            image.jpeg_thumbnail = image_thumbnail(media);
            message.image_message = MessageField::some(image);
        }
        MessageKind::Video {
            media,
            caption,
            duration_secs,
            gif_playback,
        } => {
            let mut video = wa::message::VideoMessage::default();
            upload_fields!(video);
            video.mimetype = Some(media.mime_type.clone());
            video.caption = caption.clone();
            video.seconds = *duration_secs;
            video.gif_playback = gif_playback.then_some(true);
            video.streaming_sidecar = up.streaming_sidecar;
            message.video_message = MessageField::some(video);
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
        MessageKind::Text(_) | MessageKind::System(_) | MessageKind::Unavailable => return None,
    }
    Some(message)
}

pub async fn retry(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
) -> Option<Delivery> {
    let chat = core.resolve_merged(&chat);
    let item = core.get_message(&chat, &id)?;
    let stuck = item.receipt == ReceiptState::Pending && !lock(&core.sending).contains_key(&id.0);
    if !item.outgoing || !(item.receipt == ReceiptState::Failed || stuck) {
        return None;
    }
    core.checked(core.store.update_receipt(&chat, &id, ReceiptState::Pending))?;
    lock(&core.sending).insert(id.0.clone(), chat.clone());
    core.emit(BackendEvent::ReceiptChanged {
        chat: chat.clone(),
        message_ids: vec![id.clone()],
        receipt: ReceiptState::Pending,
    });
    core.refresh_preview(&chat);
    match raw_message(&core, &chat, &id) {
        Some(message) => Some(Delivery { chat, id, message }),
        None => upload(&core, client.as_deref(), &item).await,
    }
}

pub fn forward(
    core: &Core,
    from: &ChatId,
    message_ids: &[MessageId],
    to: &[ChatId],
) -> Vec<Delivery> {
    let from = core.resolve_merged(from);
    let mut deliveries = Vec::new();
    for id in message_ids {
        let original = core.get_message(&from, id);
        let (Some(original), Some(raw)) = (original, raw_message(core, &from, id)) else {
            core.error(Some(from.clone()), "That message cannot be forwarded");
            continue;
        };
        if original.deleted {
            continue;
        }
        let message = raw.get_base_message().prepare_for_forward();
        for chat in to {
            let mut item = pending(core, chat, original.kind.clone(), None);
            item.forwarded = true;
            if let Some(saved_chat) = record(core, &item, Some(&message)) {
                deliveries.push(Delivery {
                    chat: saved_chat,
                    id: item.id,
                    message: message.clone(),
                });
            }
        }
    }
    deliveries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ogg_voice_notes_advertise_ogg_opus_mime() {
        assert_eq!(
            mime_for(Path::new("note.ogg"), OutgoingMediaKind::Audio),
            "audio/ogg; codecs=opus"
        );
        assert_eq!(
            mime_for(Path::new("note.ogg"), OutgoingMediaKind::Document),
            "audio/ogg; codecs=opus"
        );
    }

    #[test]
    fn image_processing_generates_thumbnails_and_scales_standard_quality() {
        use crate::media::test_dir::TestDir;
        let dir = TestDir::new();
        let big = dir.path().join("big.png");
        image::RgbaImage::from_pixel(2000, 1000, image::Rgba([20, 140, 90, 255]))
            .save(&big)
            .unwrap();
        assert_eq!(image_dimensions(&big), Some((2000, 1000)));
        let thumbnail = generate_jpeg_thumbnail(&big, THUMBNAIL_MAX_SIDE).unwrap();
        assert!(thumbnail.starts_with(&[0xff, 0xd8]));
        let decoded = image::load_from_memory(&thumbnail).unwrap();
        assert_eq!(decoded.dimensions(), (320, 160));

        let standard = process_outgoing_image(&big, false).unwrap();
        assert_eq!((standard.width, standard.height), (1600, 800));
        assert!(standard.thumbnail.starts_with(&[0xff, 0xd8]));
        let encoded = standard.encoded.unwrap();
        let decoded = image::load_from_memory(&encoded).unwrap();
        assert_eq!(decoded.dimensions(), (1600, 800));

        let hd = process_outgoing_image(&big, true).unwrap();
        assert_eq!((hd.width, hd.height), (2000, 1000));
        assert!(hd.encoded.is_none());
        assert!(hd.thumbnail.starts_with(&[0xff, 0xd8]));

        let huge = dir.path().join("huge.png");
        image::RgbaImage::from_pixel(5000, 100, image::Rgba([1, 2, 3, 255]))
            .save(&huge)
            .unwrap();
        let hd = process_outgoing_image(&huge, true).unwrap();
        assert_eq!((hd.width, hd.height), (4096, 82));
        assert!(hd.encoded.is_some());
    }

    #[test]
    fn image_dimensions_read_webp_png_and_jpeg() {
        use crate::media::test_dir::TestDir;
        let dir = TestDir::new();
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            32,
            18,
            image::Rgba([7, 8, 9, 255]),
        ));
        let png = dir.path().join("a.png");
        image.save(&png).unwrap();
        assert_eq!(image_dimensions(&png), Some((32, 18)));
        let jpeg = dir.path().join("a.jpg");
        image.save(&jpeg).unwrap();
        assert_eq!(image_dimensions(&jpeg), Some((32, 18)));
        let mut cursor = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut cursor, image::ImageFormat::WebP)
            .unwrap();
        let webp = dir.path().join("a.webp");
        std::fs::write(&webp, cursor.into_inner()).unwrap();
        assert_eq!(image_dimensions(&webp), Some((32, 18)));
        assert_eq!(image_dimensions(&dir.path().join("missing.png")), None);
    }

    #[test]
    fn outgoing_media_wire_sets_gif_playback_and_image_thumbnail() {
        use crate::media::test_dir::TestDir;
        let dir = TestDir::new();
        let photo = dir.path().join("photo.png");
        image::RgbaImage::from_pixel(20, 10, image::Rgba([5, 20, 30, 255]))
            .save(&photo)
            .unwrap();
        let thumbnail_bytes = generate_jpeg_thumbnail(&photo, THUMBNAIL_MAX_SIDE).unwrap();
        let thumbnail = dir.path().join("photo.thumb.jpg");
        std::fs::write(&thumbnail, &thumbnail_bytes).unwrap();
        let upload = || UploadFields {
            url: "https://example.invalid/upload".into(),
            direct_path: "/v/upload".into(),
            media_key: [1; 32],
            file_enc_sha256: [2; 32],
            file_sha256: [3; 32],
            file_length: 10,
            media_key_timestamp: 0,
            streaming_sidecar: None,
        };
        let image_kind = MessageKind::Image {
            media: MediaMeta {
                mime_type: "image/png".into(),
                width: Some(20),
                height: Some(10),
                local_path: Some(photo),
                thumbnail_path: Some(thumbnail),
                status: MediaStatus::Ready,
                ..MediaMeta::default()
            },
            caption: None,
        };
        let wire = media_message_fields(&image_kind, upload(), None).unwrap();
        let image = wire.image_message.as_option().unwrap();
        assert_eq!(image.jpeg_thumbnail.as_deref(), Some(thumbnail_bytes.as_slice()));
        assert_eq!((image.width, image.height), (Some(20), Some(10)));

        let video_kind = build_attachment_kind(
            OutgoingMediaKind::Video,
            MediaMeta {
                mime_type: "video/mp4".into(),
                ..MediaMeta::default()
            },
            "clip.mp4".into(),
            None,
            None,
            true,
        );
        assert!(matches!(
            video_kind,
            MessageKind::Video {
                gif_playback: true,
                ..
            }
        ));
        let wire = media_message_fields(&video_kind, upload(), None).unwrap();
        assert_eq!(
            wire.video_message.as_option().unwrap().gif_playback,
            Some(true)
        );
    }

    #[test]
    fn reads_image_sizes() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        assert_eq!(image_size(&png), Some((640, 480)));
        let jpeg = [
            0xff, 0xd8, 0xff, 0xe0, 0x00, 0x02, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0x20, 0x00,
            0x40,
        ];
        assert_eq!(image_size(&jpeg), Some((64, 32)));
        assert_eq!(image_size(b"nope"), None);
        assert_eq!(image_size(&[0xff, 0xd8, 0xff]), None);
    }
}
