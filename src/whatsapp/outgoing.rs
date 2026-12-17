use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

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
    ReceiptState, SharedContact, UserId, extract_vcard_phones,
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
        Some(QuotedMessage {
            message_id: original.id,
            sender_name: original.sender_name,
            preview: original.kind.preview(),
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

fn escape_vcard(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' | '\r' => out.push_str("\\n"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn contact_vcard(display_name: &str, digits: &str) -> String {
    let name = display_name.trim();
    let words: Vec<&str> = name.split_whitespace().collect();
    let first = words.first().copied().unwrap_or(name);
    let last = if words.len() > 1 {
        words[1..].join(" ")
    } else {
        String::new()
    };
    let full = escape_vcard(name);
    let family = escape_vcard(if last.is_empty() { name } else { last.as_str() });
    let given = escape_vcard(if last.is_empty() { "" } else { first });
    format!(
        "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:{full}\r\nN:{family};{given};;;\r\nTEL;TYPE=CELL:+{digits}\r\nEND:VCARD\r\n"
    )
}

pub fn contact_card(
    core: &Core,
    chat: &ChatId,
    display_name: String,
    phone: String,
) -> Option<Delivery> {
    let display_name = display_name.trim().to_owned();
    if display_name.is_empty() {
        core.error(Some(chat.clone()), "Enter a name for the contact");
        return None;
    }
    let digits: String = phone.chars().filter(char::is_ascii_digit).collect();
    if !(7..=15).contains(&digits.len()) {
        core.error(
            Some(chat.clone()),
            "Enter the phone number with its country code",
        );
        return None;
    }
    let vcard = contact_vcard(&display_name, &digits);
    let phones = extract_vcard_phones(&vcard);
    let mut contact = wa::message::ContactMessage::default();
    contact.display_name = Some(display_name.clone());
    contact.vcard = Some(vcard.clone());
    let mut message = wa::Message::default();
    message.contact_message = MessageField::some(contact);
    let item = pending(
        core,
        chat,
        MessageKind::ContactCard {
            contacts: vec![SharedContact {
                display_name,
                vcard,
                phones,
            }],
        },
        None,
    );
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
) -> MessageKind {
    let caption = caption.filter(|c| !c.trim().is_empty());
    match kind {
        OutgoingMediaKind::Image => MessageKind::Image { media, caption },
        OutgoingMediaKind::Video => MessageKind::Video {
            media,
            caption,
            duration_secs: None,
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
    } = attachment;
    let (size, mime) = match validate_attachment(&path, kind).await {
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
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let cached = core.media_path(&chat, &item.id, extension);
    let copied = tokio::fs::create_dir_all(&core.media_dir)
        .await
        .is_ok()
        && tokio::fs::copy(&path, &cached).await.is_ok();
    let dimensions = match kind {
        OutgoingMediaKind::Image => read_head(&path).await.and_then(|bytes| image_size(&bytes)),
        _ => None,
    };
    if copied && is_app_temp_file(&core, &path) {
        let _ = tokio::fs::remove_file(&path).await;
    }
    let media = MediaMeta {
        mime_type: mime.to_owned(),
        size_bytes: Some(size),
        width: dimensions.map(|d| d.0),
        height: dimensions.map(|d| d.1),
        local_path: Some(if copied { cached } else { path }),
        status: MediaStatus::Ready,
        ..MediaMeta::default()
    };
    item.kind = build_attachment_kind(kind, media, file_name, caption, voice);
    let saved_chat = record(&core, &item, None)?;
    item.chat_id = saved_chat;
    upload(&core, client.as_deref(), &item).await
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

fn media_message(
    kind: &MessageKind,
    up: UploadResponse,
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
            message.image_message = MessageField::some(image);
        }
        MessageKind::Video {
            media,
            caption,
            duration_secs,
        } => {
            let mut video = wa::message::VideoMessage::default();
            upload_fields!(video);
            video.mimetype = Some(media.mime_type.clone());
            video.caption = caption.clone();
            video.seconds = *duration_secs;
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
            message.sticker_message = MessageField::some(sticker);
        }
        MessageKind::Text(_)
        | MessageKind::Poll { .. }
        | MessageKind::Event { .. }
        | MessageKind::Location { .. }
        | MessageKind::ContactCard { .. }
        | MessageKind::GroupInvite { .. }
        | MessageKind::System(_)
        | MessageKind::Unavailable => return None,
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
    fn contact_vcards_round_trip_through_phone_extraction() {
        let vcard = contact_vcard("Ada Lovelace", "15551234567");
        assert!(vcard.starts_with("BEGIN:VCARD\r\nVERSION:3.0\r\n"));
        assert!(vcard.contains("FN:Ada Lovelace\r\n"));
        assert!(vcard.contains("TEL;TYPE=CELL:+15551234567\r\n"));
        assert_eq!(extract_vcard_phones(&vcard), vec!["15551234567"]);
        let escaped = contact_vcard("Ana; María, López", "573001234567");
        assert!(escaped.contains("FN:Ana\\; María\\, López"));
        assert_eq!(extract_vcard_phones(&escaped), vec!["573001234567"]);
    }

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
