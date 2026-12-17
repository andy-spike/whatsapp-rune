use whatsapp_rust::prelude::{MessageExt, wa};

use crate::domain::{
    AppSettings, ChatSummary, EventRsvp, LinkPreview, MUTED_FOREVER, MediaMeta, MessageKind,
    PollOption, PollVote, SharedContact, StatusContent, StickerSound, extract_vcard_phones,
};

#[derive(Debug, PartialEq)]
pub enum Content {
    Message { kind: MessageKind, view_once: bool },
    Edit { target: String, body: String },
    Revoke { target: String },
    Reaction { target: String, emoji: String },
    PollVote {
        target: String,
        enc_payload: Vec<u8>,
        enc_iv: Vec<u8>,
    },
    EventResponse {
        target: String,
        enc_payload: Vec<u8>,
        enc_iv: Vec<u8>,
    },
    Pin {
        target: String,
        pin: bool,
        duration_secs: u32,
    },
    Keep {
        target: String,
        keep: bool,
    },
    EphemeralSetting {
        duration_secs: u32,
    },
    Ignore,
}

pub const DEFAULT_PIN_DURATION_SECS: u32 = 7 * 86_400;
pub const DEFAULT_STATUS_BACKGROUND: u32 = 0xFF1E6E4F;

pub fn status_content(message: &wa::Message) -> Option<StatusContent> {
    let base = message.get_base_message();
    if let Some(m) = base.image_message.as_option() {
        return Some(StatusContent::Image {
            media: media(&m.mimetype, m.file_length, m.width, m.height, &m.direct_path),
            caption: non_empty(&m.caption),
        });
    }
    if let Some(m) = base
        .video_message
        .as_option()
        .or_else(|| base.ptv_message.as_option())
    {
        return Some(StatusContent::Video {
            media: media(&m.mimetype, m.file_length, m.width, m.height, &m.direct_path),
            caption: non_empty(&m.caption),
            duration_secs: m.seconds,
        });
    }
    if let Some(ext) = base.extended_text_message.as_option()
        && let Some(text) = non_empty(&ext.text)
    {
        return Some(StatusContent::Text {
            text,
            background_argb: ext.background_argb.unwrap_or(DEFAULT_STATUS_BACKGROUND),
            font: ext.font.map_or(0, |font| font as i32),
        });
    }
    if let Some(text) = base
        .conversation
        .as_deref()
        .filter(|text| !text.is_empty())
    {
        return Some(StatusContent::Text {
            text: text.to_owned(),
            background_argb: DEFAULT_STATUS_BACKGROUND,
            font: 0,
        });
    }
    None
}

pub fn classify(message: &wa::Message) -> Content {
    use wa::message::protocol_message::Type;

    let view_once = message.is_view_once();
    let base = message.get_base_message();
    if let Some(protocol) = base.protocol_message.as_option() {
        let target = protocol.key.as_option().and_then(|key| key.id.clone());
        return match (protocol.r#type, target) {
            (Some(Type::REVOKE), Some(target)) => Content::Revoke { target },
            (Some(Type::MESSAGE_EDIT), Some(target)) => protocol
                .edited_message
                .as_option()
                .and_then(edited_body)
                .map_or(Content::Ignore, |body| Content::Edit { target, body }),
            (Some(Type::EPHEMERAL_SETTING), _) => Content::EphemeralSetting {
                duration_secs: protocol.ephemeral_expiration.unwrap_or(0),
            },
            _ => Content::Ignore,
        };
    }
    if let Some(reaction) = base.reaction_message.as_option() {
        return match reaction.key.as_option().and_then(|key| key.id.clone()) {
            Some(target) => Content::Reaction {
                target,
                emoji: reaction.text.clone().unwrap_or_default(),
            },
            None => Content::Ignore,
        };
    }
    if let Some(update) = base.poll_update_message.as_option() {
        let Some(target) = update
            .poll_creation_message_key
            .as_option()
            .and_then(|key| key.id.clone())
            .filter(|id| !id.is_empty())
        else {
            return Content::Ignore;
        };
        let (enc_payload, enc_iv) = update
            .vote
            .as_option()
            .map(|vote| {
                (
                    vote.enc_payload.clone().unwrap_or_default(),
                    vote.enc_iv.clone().unwrap_or_default(),
                )
            })
            .unwrap_or_default();
        return Content::PollVote {
            target,
            enc_payload,
            enc_iv,
        };
    }
    if let Some(response) = base.enc_event_response_message.as_option() {
        let Some(target) = response
            .event_creation_message_key
            .as_option()
            .and_then(|key| key.id.clone())
            .filter(|id| !id.is_empty())
        else {
            return Content::Ignore;
        };
        return Content::EventResponse {
            target,
            enc_payload: response.enc_payload.clone().unwrap_or_default(),
            enc_iv: response.enc_iv.clone().unwrap_or_default(),
        };
    }
    if let Some(pin) = base.pin_in_chat_message.as_option() {
        let target = pin.key.as_option().and_then(|key| key.id.clone());
        let pin = match pin.r#type {
            Some(wa::message::pin_in_chat_message::Type::PinForAll) => Some(true),
            Some(wa::message::pin_in_chat_message::Type::UnpinForAll) => Some(false),
            _ => None,
        };
        if let (Some(target), Some(pin)) = (target, pin) {
            let duration_secs = message
                .message_context_info
                .as_option()
                .or_else(|| base.message_context_info.as_option())
                .and_then(|info| info.message_add_on_duration_in_secs)
                .filter(|secs| *secs > 0)
                .unwrap_or(DEFAULT_PIN_DURATION_SECS);
            return Content::Pin {
                target,
                pin,
                duration_secs,
            };
        }
        return Content::Ignore;
    }
    if let Some(keep) = base.keep_in_chat_message.as_option() {
        let target = keep.key.as_option().and_then(|key| key.id.clone());
        let keep = match keep.keep_type {
            Some(wa::KeepType::KeepForAll) => Some(true),
            Some(wa::KeepType::UndoKeepForAll) => Some(false),
            _ => None,
        };
        if let (Some(target), Some(keep)) = (target, keep) {
            return Content::Keep { target, keep };
        }
        return Content::Ignore;
    }
    kind_of(base).map_or(Content::Ignore, |kind| Content::Message { kind, view_once })
}

fn edited_body(message: &wa::Message) -> Option<String> {
    message
        .text_content()
        .or_else(|| message.get_caption())
        .map(str::to_owned)
}

fn non_empty(text: &Option<String>) -> Option<String> {
    text.as_ref().filter(|t| !t.is_empty()).cloned()
}

fn media(
    mime: &Option<String>,
    size: Option<u64>,
    width: Option<u32>,
    height: Option<u32>,
    direct_path: &Option<String>,
) -> MediaMeta {
    MediaMeta {
        mime_type: mime
            .clone()
            .unwrap_or_else(|| "application/octet-stream".to_owned()),
        size_bytes: size,
        width: width.filter(|w| *w > 0),
        height: height.filter(|h| *h > 0),
        remote_ref: direct_path.clone(),
        ..MediaMeta::default()
    }
}

pub fn kind_of(base: &wa::Message) -> Option<MessageKind> {
    if let Some(text) = base.text_content() {
        return Some(MessageKind::Text(text.to_owned()));
    }
    if let Some(m) = base.image_message.as_option() {
        return Some(MessageKind::Image {
            media: media(
                &m.mimetype,
                m.file_length,
                m.width,
                m.height,
                &m.direct_path,
            ),
            caption: non_empty(&m.caption),
        });
    }
    if let Some(m) = base
        .video_message
        .as_option()
        .or_else(|| base.ptv_message.as_option())
    {
        return Some(MessageKind::Video {
            media: media(
                &m.mimetype,
                m.file_length,
                m.width,
                m.height,
                &m.direct_path,
            ),
            caption: non_empty(&m.caption),
            duration_secs: m.seconds,
            gif_playback: m.gif_playback.unwrap_or(false),
        });
    }
    if let Some(m) = base.audio_message.as_option() {
        return Some(MessageKind::Audio {
            media: media(&m.mimetype, m.file_length, None, None, &m.direct_path),
            duration_secs: m.seconds,
            ptt: m.ptt.unwrap_or(false),
            waveform: m
                .waveform
                .as_ref()
                .map(|w| w.iter().map(|v| (*v).min(100)).collect())
                .unwrap_or_default(),
        });
    }
    if let Some(m) = base.document_message.as_option() {
        return Some(MessageKind::Document {
            media: media(&m.mimetype, m.file_length, None, None, &m.direct_path),
            file_name: non_empty(&m.file_name)
                .or_else(|| non_empty(&m.title))
                .unwrap_or_else(|| "Document".to_owned()),
            caption: non_empty(&m.caption),
        });
    }
    if let Some(m) = base.sticker_message.as_option() {
        return Some(MessageKind::Sticker {
            media: media(
                &m.mimetype,
                m.file_length,
                m.width,
                m.height,
                &m.direct_path,
            ),
            sound: sticker_sound(m),
        });
    }
    if let Some(m) = poll_creation(base) {
        return Some(poll_kind(m));
    }
    if let Some(m) = base.event_message.as_option() {
        return Some(event_kind(m));
    }
    if let Some(m) = base.event_invite_message.as_option() {
        return Some(event_invite_kind(m));
    }
    if let Some(m) = base.location_message.as_option() {
        return Some(MessageKind::Location {
            latitude: m.degrees_latitude.unwrap_or(0.0),
            longitude: m.degrees_longitude.unwrap_or(0.0),
            name: non_empty(&m.name),
            address: non_empty(&m.address),
            live: false,
        });
    }
    if let Some(m) = base.live_location_message.as_option() {
        return Some(MessageKind::Location {
            latitude: m.degrees_latitude.unwrap_or(0.0),
            longitude: m.degrees_longitude.unwrap_or(0.0),
            name: None,
            address: None,
            live: true,
        });
    }
    if let Some(m) = base.contact_message.as_option() {
        return Some(MessageKind::ContactCard {
            contacts: vec![shared_contact(m, None)],
        });
    }
    if let Some(m) = base.contacts_array_message.as_option() {
        let fallback = non_empty(&m.display_name);
        return Some(MessageKind::ContactCard {
            contacts: m
                .contacts
                .iter()
                .map(|contact| shared_contact(contact, fallback.as_deref()))
                .collect(),
        });
    }
    if let Some(m) = base.group_invite_message.as_option() {
        return Some(MessageKind::GroupInvite {
            group_jid: m.group_jid.clone().unwrap_or_default(),
            group_name: m.group_name.clone().unwrap_or_default(),
            invite_code: m.invite_code.clone().unwrap_or_default(),
            expiration: m.invite_expiration.filter(|expiration| *expiration > 0),
            caption: non_empty(&m.caption),
        });
    }
    placeholder(base).map(MessageKind::System)
}

fn poll_creation(base: &wa::Message) -> Option<&wa::message::PollCreationMessage> {
    if let Some(m) = base.poll_creation_message.as_option() {
        return Some(m);
    }
    if let Some(m) = base.poll_creation_message_v2.as_option() {
        return Some(m);
    }
    if let Some(m) = base.poll_creation_message_v3.as_option() {
        return Some(m);
    }
    if let Some(inner) = base
        .poll_creation_message_v4
        .as_option()
        .and_then(|wrapper| wrapper.message.as_option())
    {
        let inner = inner.get_base_message();
        if let Some(m) = inner.poll_creation_message_v3.as_option() {
            return Some(m);
        }
        if let Some(m) = inner.poll_creation_message.as_option() {
            return Some(m);
        }
    }
    if let Some(m) = base.poll_creation_message_v5.as_option() {
        return Some(m);
    }
    if let Some(m) = base.poll_creation_message_v6.as_option() {
        return Some(m);
    }
    None
}

fn poll_kind(m: &wa::message::PollCreationMessage) -> MessageKind {
    let options: Vec<PollOption> = m
        .options
        .iter()
        .filter_map(|option| non_empty(&option.option_name))
        .map(|name| PollOption { name })
        .collect();
    let correct_option = m
        .correct_answer
        .as_option()
        .and_then(|answer| non_empty(&answer.option_name));
    let is_quiz =
        m.poll_type == Some(wa::message::PollType::QUIZ) || correct_option.is_some();
    let selectable_count = match m.selectable_options_count.unwrap_or(1) {
        0 => 1,
        count => count,
    };
    MessageKind::Poll {
        question: m.name.clone().unwrap_or_default(),
        options,
        selectable_count,
        is_quiz,
        correct_option,
        votes: Vec::<PollVote>::new(),
    }
}

fn event_kind(m: &wa::message::EventMessage) -> MessageKind {
    let (location_name, location_address) = m
        .location
        .as_option()
        .map(|location| (non_empty(&location.name), non_empty(&location.address)))
        .unwrap_or((None, None));
    MessageKind::Event {
        name: m.name.clone().unwrap_or_default(),
        description: non_empty(&m.description),
        start_time: m.start_time.unwrap_or(0),
        end_time: m.end_time.filter(|time| *time > 0),
        location_name,
        location_address,
        join_link: non_empty(&m.join_link),
        canceled: m.is_canceled.unwrap_or(false),
        extra_guests_allowed: m.extra_guests_allowed.unwrap_or(false),
        responses: Vec::<EventRsvp>::new(),
    }
}

fn event_invite_kind(m: &wa::message::EventInviteMessage) -> MessageKind {
    MessageKind::Event {
        name: m.event_title.clone().unwrap_or_default(),
        description: non_empty(&m.caption),
        start_time: m.start_time.unwrap_or(0),
        end_time: m.end_time.filter(|time| *time > 0),
        location_name: non_empty(&m.location_name),
        location_address: None,
        join_link: non_empty(&m.call_link),
        canceled: m.is_canceled.unwrap_or(false),
        extra_guests_allowed: false,
        responses: Vec::<EventRsvp>::new(),
    }
}

fn shared_contact(
    contact: &wa::message::ContactMessage,
    fallback_name: Option<&str>,
) -> SharedContact {
    let vcard = contact.vcard.clone().unwrap_or_default();
    let display_name = non_empty(&contact.display_name)
        .or_else(|| fallback_name.filter(|name| !name.is_empty()).map(str::to_owned))
        .unwrap_or_default();
    let phones = extract_vcard_phones(&vcard);
    SharedContact {
        display_name,
        vcard,
        phones,
    }
}

fn sticker_sound(sticker: &wa::message::StickerMessage) -> Option<StickerSound> {
    let Some(wa::message::sticker_message::Audio::AudioMessage(audio)) = sticker.audio.as_ref()
    else {
        return None;
    };
    Some(StickerSound {
        mime_type: non_empty(&audio.mimetype)
            .unwrap_or_else(|| "audio/ogg; codecs=opus".to_owned()),
        duration_secs: audio.seconds,
    })
}

fn placeholder(base: &wa::Message) -> Option<String> {
    if base.scheduled_call_creation_message.is_set() {
        Some("Scheduled call".to_owned())
    } else if base.buttons_message.is_set()
        || base.interactive_message.is_set()
        || base.list_message.is_set()
        || base.template_message.is_set()
    {
        Some("Interactive message (open on your phone)".to_owned())
    } else if base.buttons_response_message.is_set()
        || base.interactive_response_message.is_set()
        || base.list_response_message.is_set()
        || base.template_button_reply_message.is_set()
    {
        Some("Selected an option".to_owned())
    } else if base.product_message.is_set() {
        Some("Product".to_owned())
    } else if base.order_message.is_set() {
        Some("Order".to_owned())
    } else if base.request_phone_number_message.is_set() {
        Some("Asked for your phone number".to_owned())
    } else {
        None
    }
}

pub fn thumbnail(message: &wa::Message) -> Option<&[u8]> {
    let base = message.get_base_message();
    let bytes = if let Some(m) = base.image_message.as_option() {
        m.jpeg_thumbnail.as_deref()
    } else if let Some(m) = base.video_message.as_option() {
        m.jpeg_thumbnail.as_deref()
    } else if let Some(m) = base.document_message.as_option() {
        m.jpeg_thumbnail.as_deref()
    } else {
        None
    };
    bytes.filter(|b| !b.is_empty())
}

pub fn quote(message: &wa::Message) -> Option<(String, Option<String>, String)> {
    let context = message.context_info()?;
    let id = context.stanza_id.clone().filter(|id| !id.is_empty())?;
    let preview = context
        .quoted_message
        .as_option()
        .and_then(|quoted| kind_of(quoted.get_base_message()))
        .map(|kind| kind.preview())
        .unwrap_or_default();
    Some((id, context.participant.clone(), preview))
}

pub fn mentioned(message: &wa::Message) -> (Vec<String>, bool) {
    message.context_info().map_or((Vec::new(), false), |context| {
        (
            context.mentioned_jid.clone(),
            context.non_jid_mentions.unwrap_or(0) > 0,
        )
    })
}

pub fn is_forwarded(message: &wa::Message) -> bool {
    message.context_info().is_some_and(|context| {
        context.is_forwarded.unwrap_or(false) || context.forwarding_score.unwrap_or(0) > 0
    })
}

pub fn message_secret(message: &wa::Message) -> Option<Vec<u8>> {
    let base = message.get_base_message();
    [message, base].into_iter().find_map(|message| {
        message
            .message_context_info
            .as_option()
            .and_then(|context| context.message_secret.as_ref())
            .filter(|secret| secret.len() == 32)
            .cloned()
    })
}

#[derive(Debug, PartialEq)]
pub struct ParsedLinkPreview {
    pub preview: LinkPreview,
    pub thumbnail: Option<Vec<u8>>,
}

pub fn first_url(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let (start, scheme_len) = if let Some(at) = lower.find("https://") {
        (at, "https://".len())
    } else {
        let at = lower.find("http://")?;
        (at, "http://".len())
    };
    let tail = &text[start..];
    let end = tail
        .char_indices()
        .find(|(_, c)| {
            c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | ')' | ']' | '}')
        })
        .map_or(tail.len(), |(at, _)| at);
    let mut url = &tail[..end];
    while url.ends_with(['.', ',', ';', ':', '!', '?']) {
        url = &url[..url.len() - 1];
    }
    (url.len() > scheme_len).then(|| url.to_owned())
}

pub fn first_https_url(text: &str) -> Option<String> {
    first_url(text).filter(|url| url.to_ascii_lowercase().starts_with("https://"))
}

pub fn link_preview(message: &wa::Message) -> Option<ParsedLinkPreview> {
    let base = message.get_base_message();
    let ext = base.extended_text_message.as_option()?;
    let matched = non_empty(&ext.matched_text)
        .or_else(|| first_url(base.text_content().unwrap_or_default()));
    let title = non_empty(&ext.title)
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    let description = non_empty(&ext.description)
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    let thumbnail = ext
        .jpeg_thumbnail
        .as_deref()
        .filter(|bytes| !bytes.is_empty())
        .map(<[u8]>::to_vec);
    let url = matched?;
    if title.is_none() && description.is_none() && thumbnail.is_none() {
        return None;
    }
    Some(ParsedLinkPreview {
        preview: LinkPreview {
            url,
            title,
            description,
            canonical_url: None,
            thumbnail_path: None,
        },
        thumbnail,
    })
}

pub fn muted_until(muted: Option<bool>, end_ms: Option<i64>) -> Option<i64> {
    if !muted.unwrap_or(false) {
        return None;
    }
    match end_ms {
        Some(ms) if ms > 0 => Some(ms / 1000),
        _ => Some(MUTED_FOREVER),
    }
}

pub fn history_muted_until(end: Option<u64>) -> Option<i64> {
    match end? {
        0 => None,
        end if end >= i64::MAX as u64 => Some(MUTED_FOREVER),
        end if end >= 100_000_000_000 => Some((end / 1000) as i64),
        end => Some(end as i64),
    }
}

pub fn notification_body(
    settings: &AppSettings,
    chat: &ChatSummary,
    sender: Option<&str>,
    kind: &MessageKind,
    now: i64,
) -> Option<String> {
    if !settings.notifications_enabled || chat.is_muted(now) {
        return None;
    }
    Some(match (settings.notification_preview, sender) {
        (false, _) => "New message".to_owned(),
        (true, Some(sender)) => format!("{sender}: {}", kind.preview()),
        (true, None) => kind.preview(),
    })
}

#[cfg(test)]
mod tests {
    use whatsapp_rust::prelude::MessageBuilderExt;
    use whatsapp_rust::waproto::protobuf::MessageField;

    use super::*;
    use crate::domain::{ChatId, ChatKind};

    fn key(id: &str) -> MessageField<wa::MessageKey> {
        let mut key = wa::MessageKey::default();
        key.id = Some(id.into());
        MessageField::some(key)
    }

    #[test]
    fn converts_text_and_unwraps_ephemeral() {
        let inner = wa::Message::text("hello");
        assert_eq!(
            classify(&inner),
            Content::Message {
                kind: MessageKind::Text("hello".into()),
                view_once: false
            }
        );
        let mut wrapper = wa::message::FutureProofMessage::default();
        wrapper.message = MessageField::some(inner);
        let mut outer = wa::Message::default();
        outer.ephemeral_message = MessageField::some(wrapper);
        assert_eq!(
            classify(&outer),
            Content::Message {
                kind: MessageKind::Text("hello".into()),
                view_once: false
            }
        );
        assert_eq!(classify(&wa::Message::default()), Content::Ignore);
    }

    #[test]
    fn converts_media_metadata_and_caption() {
        let mut image = wa::message::ImageMessage::default();
        image.mimetype = Some("image/jpeg".into());
        image.caption = Some("sunset".into());
        image.file_length = Some(42);
        image.width = Some(640);
        image.height = Some(480);
        image.direct_path = Some("/v/path".into());
        image.jpeg_thumbnail = Some(vec![1, 2, 3]);
        let mut message = wa::Message::default();
        message.image_message = MessageField::some(image);

        let Content::Message {
            kind: MessageKind::Image { media, caption },
            ..
        } = classify(&message)
        else {
            panic!("expected image");
        };
        assert_eq!(caption.as_deref(), Some("sunset"));
        assert_eq!(media.mime_type, "image/jpeg");
        assert_eq!(media.size_bytes, Some(42));
        assert_eq!((media.width, media.height), (Some(640), Some(480)));
        assert_eq!(media.remote_ref.as_deref(), Some("/v/path"));
        assert_eq!(thumbnail(&message), Some(&[1u8, 2, 3][..]));
    }

    #[test]
    fn converts_sound_stickers_inside_the_audio_sticker_wrapper() {
        let mut audio = wa::message::AudioMessage::default();
        audio.mimetype = Some("audio/mp4".into());
        audio.seconds = Some(4);
        let mut sticker = wa::message::StickerMessage::default();
        sticker.mimetype = Some("image/webp".into());
        sticker.audio = Some(wa::message::sticker_message::Audio::AudioMessage(Box::new(
            audio,
        )));
        let mut inner = wa::Message::default();
        inner.sticker_message = MessageField::some(sticker);
        let mut wrapper = wa::message::FutureProofMessage::default();
        wrapper.message = MessageField::some(inner);
        let mut outer = wa::Message::default();
        outer.audio_sticker_message = MessageField::some(wrapper);

        let Content::Message {
            kind: MessageKind::Sticker { media, sound },
            ..
        } = classify(&outer)
        else {
            panic!("expected sticker");
        };
        assert_eq!(media.mime_type, "image/webp");
        assert_eq!(
            sound,
            Some(StickerSound {
                mime_type: "audio/mp4".into(),
                duration_secs: Some(4),
            })
        );

        let mut silent = wa::Message::default();
        silent.sticker_message = MessageField::some(wa::message::StickerMessage::default());
        assert!(matches!(
            classify(&silent),
            Content::Message {
                kind: MessageKind::Sticker { sound: None, .. },
                ..
            }
        ));
    }

    #[test]
    fn converts_voice_notes_and_documents() {
        let mut audio = wa::message::AudioMessage::default();
        audio.ptt = Some(true);
        audio.seconds = Some(7);
        audio.waveform = Some(vec![0, 50, 200]);
        let mut message = wa::Message::default();
        message.audio_message = MessageField::some(audio);
        let Content::Message {
            kind:
                MessageKind::Audio {
                    ptt,
                    duration_secs,
                    waveform,
                    ..
                },
            ..
        } = classify(&message)
        else {
            panic!("expected audio");
        };
        assert!(ptt);
        assert_eq!(duration_secs, Some(7));
        assert_eq!(waveform, [0, 50, 100]);

        let mut document = wa::message::DocumentMessage::default();
        document.file_name = Some("a.pdf".into());
        document.caption = Some("the report".into());
        let mut message = wa::Message::default();
        message.document_message = MessageField::some(document);
        let Content::Message {
            kind: MessageKind::Document {
                file_name, caption, ..
            },
            ..
        } = classify(&message)
        else {
            panic!("expected document");
        };
        assert_eq!(file_name, "a.pdf");
        assert_eq!(caption.as_deref(), Some("the report"));
    }

    #[test]
    fn detects_view_once_before_unwrapping() {
        let mut image = wa::message::ImageMessage::default();
        image.mimetype = Some("image/jpeg".into());
        image.view_once = Some(true);
        let mut inner = wa::Message::default();
        inner.image_message = MessageField::some(image);
        let mut wrapper = wa::message::FutureProofMessage::default();
        wrapper.message = MessageField::some(inner);
        let mut outer = wa::Message::default();
        outer.view_once_message_v2 = MessageField::some(wrapper);
        assert!(matches!(
            classify(&outer),
            Content::Message {
                kind: MessageKind::Image { .. },
                view_once: true
            }
        ));
        let plain = wa::Message::text("hi");
        assert!(matches!(
            classify(&plain),
            Content::Message {
                view_once: false,
                ..
            }
        ));
    }

    #[test]
    fn classifies_pin_keep_and_ephemeral_setting() {
        let mut pin = wa::message::PinInChatMessage::default();
        pin.key = key("T1");
        pin.r#type = Some(wa::message::pin_in_chat_message::Type::PinForAll);
        let mut message = wa::Message::default();
        message.pin_in_chat_message = MessageField::some(pin);
        let mut info = wa::MessageContextInfo::default();
        info.message_add_on_duration_in_secs = Some(86_400);
        message.message_context_info = MessageField::some(info);
        assert_eq!(
            classify(&message),
            Content::Pin {
                target: "T1".into(),
                pin: true,
                duration_secs: 86_400
            }
        );

        let mut unpin = wa::message::PinInChatMessage::default();
        unpin.key = key("T1");
        unpin.r#type = Some(wa::message::pin_in_chat_message::Type::UnpinForAll);
        let mut message = wa::Message::default();
        message.pin_in_chat_message = MessageField::some(unpin);
        assert_eq!(
            classify(&message),
            Content::Pin {
                target: "T1".into(),
                pin: false,
                duration_secs: DEFAULT_PIN_DURATION_SECS
            }
        );

        let mut keep = wa::message::KeepInChatMessage::default();
        keep.key = key("T1");
        keep.keep_type = Some(wa::KeepType::KeepForAll);
        let mut message = wa::Message::default();
        message.keep_in_chat_message = MessageField::some(keep);
        assert_eq!(
            classify(&message),
            Content::Keep {
                target: "T1".into(),
                keep: true
            }
        );

        let mut undo = wa::message::KeepInChatMessage::default();
        undo.key = key("T1");
        undo.keep_type = Some(wa::KeepType::UndoKeepForAll);
        let mut message = wa::Message::default();
        message.keep_in_chat_message = MessageField::some(undo);
        assert_eq!(
            classify(&message),
            Content::Keep {
                target: "T1".into(),
                keep: false
            }
        );

        let mut protocol = wa::message::ProtocolMessage::default();
        protocol.r#type = Some(wa::message::protocol_message::Type::EPHEMERAL_SETTING);
        protocol.ephemeral_expiration = Some(604_800);
        let mut message = wa::Message::default();
        message.protocol_message = MessageField::some(protocol);
        assert_eq!(
            classify(&message),
            Content::EphemeralSetting {
                duration_secs: 604_800
            }
        );
    }

    #[test]
    fn parses_extended_text_link_previews() {
        let mut extended = wa::message::ExtendedTextMessage::default();
        extended.text = Some("see https://example.com".into());
        extended.matched_text = Some("https://example.com".into());
        extended.title = Some("Example".into());
        extended.description = Some("An example page".into());
        extended.jpeg_thumbnail = Some(vec![9, 8, 7]);
        let mut message = wa::Message::default();
        message.extended_text_message = MessageField::some(extended);
        let parsed = link_preview(&message).unwrap();
        assert_eq!(parsed.preview.url, "https://example.com");
        assert_eq!(parsed.preview.title.as_deref(), Some("Example"));
        assert_eq!(parsed.preview.description.as_deref(), Some("An example page"));
        assert_eq!(parsed.thumbnail, Some(vec![9, 8, 7]));
        assert_eq!(link_preview(&wa::Message::text("plain")), None);
    }

    #[test]
    fn reads_quotes() {
        let mut context = wa::ContextInfo::default();
        context.stanza_id = Some("ORIG".into());
        context.participant = Some("15551234567@s.whatsapp.net".into());
        context.quoted_message = MessageField::some(wa::Message::text("the  original\ntext"));
        let reply = wa::Message::text_with_context("reply", context);
        assert_eq!(
            quote(&reply),
            Some((
                "ORIG".into(),
                Some("15551234567@s.whatsapp.net".into()),
                "the original text".into()
            ))
        );
        assert_eq!(quote(&wa::Message::text("plain")), None);
    }

    #[test]
    fn classifies_reactions_edits_and_revokes() {
        let mut reaction = wa::message::ReactionMessage::default();
        reaction.key = key("T1");
        reaction.text = Some("👍".into());
        let mut message = wa::Message::default();
        message.reaction_message = MessageField::some(reaction);
        assert_eq!(
            classify(&message),
            Content::Reaction {
                target: "T1".into(),
                emoji: "👍".into()
            }
        );

        let mut edit = wa::message::ProtocolMessage::default();
        edit.key = key("T2");
        edit.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
        edit.edited_message = MessageField::some(wa::Message::text("fixed"));
        let mut message = wa::Message::default();
        message.protocol_message = MessageField::some(edit);
        assert_eq!(
            classify(&message),
            Content::Edit {
                target: "T2".into(),
                body: "fixed".into()
            }
        );

        let mut revoke = wa::message::ProtocolMessage::default();
        revoke.key = key("T3");
        revoke.r#type = Some(wa::message::protocol_message::Type::REVOKE);
        let mut message = wa::Message::default();
        message.protocol_message = MessageField::some(revoke);
        assert_eq!(
            classify(&message),
            Content::Revoke {
                target: "T3".into()
            }
        );
    }

    #[test]
    fn converts_mute_timestamps() {
        assert_eq!(muted_until(Some(false), Some(5_000)), None);
        assert_eq!(muted_until(None, None), None);
        assert_eq!(
            muted_until(Some(true), Some(1_700_000_000_999)),
            Some(1_700_000_000)
        );
        assert_eq!(muted_until(Some(true), Some(-1)), Some(MUTED_FOREVER));
        assert_eq!(muted_until(Some(true), None), Some(MUTED_FOREVER));
        assert_eq!(history_muted_until(Some(0)), None);
        assert_eq!(history_muted_until(Some(u64::MAX)), Some(MUTED_FOREVER));
        assert_eq!(
            history_muted_until(Some(1_700_000_000)),
            Some(1_700_000_000)
        );
        assert_eq!(
            history_muted_until(Some(1_700_000_000_000)),
            Some(1_700_000_000)
        );
    }

    #[test]
    fn redacts_and_suppresses_notifications() {
        let mut chat = ChatSummary {
            id: ChatId::new("1@s.whatsapp.net"),
            kind: ChatKind::Direct,
            title: "Ana".into(),
            avatar_path: None,
            initials: "A".into(),
            last_message_preview: String::new(),
            last_sender: None,
            last_media: None,
            last_message_ts: 0,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
            ephemeral_expiration: 0,
            pinned_message_id: None,
            pinned_until: None,
            favorite: false,
            locked: false,
            label_ids: Vec::new(),
        };
        let kind = MessageKind::Text("secret".into());
        let mut settings = AppSettings::default();
        let body = |s: &AppSettings, c: &ChatSummary, who| notification_body(s, c, who, &kind, 100);

        assert_eq!(body(&settings, &chat, None).as_deref(), Some("secret"));
        assert_eq!(
            body(&settings, &chat, Some("Bo")).as_deref(),
            Some("Bo: secret")
        );
        settings.notification_preview = false;
        assert_eq!(
            body(&settings, &chat, Some("Bo")).as_deref(),
            Some("New message")
        );
        chat.muted_until = Some(MUTED_FOREVER);
        assert_eq!(body(&settings, &chat, None), None);
        chat.muted_until = Some(50);
        assert!(body(&settings, &chat, None).is_some(), "mute expired");
        settings.notifications_enabled = false;
        assert_eq!(body(&settings, &chat, None), None);
    }

    #[test]
    fn converts_poll_creation_variants_and_quizzes() {
        let mut option_yes = wa::message::poll_creation_message::Option::default();
        option_yes.option_name = Some("Yes".into());
        let mut option_no = wa::message::poll_creation_message::Option::default();
        option_no.option_name = Some("No".into());
        let mut poll = wa::message::PollCreationMessage::default();
        poll.name = Some("Lunch?".into());
        poll.options = vec![option_yes.clone(), option_no.clone()];
        poll.selectable_options_count = Some(2);
        let mut message = wa::Message::default();
        message.poll_creation_message = MessageField::some(poll.clone());
        let Content::Message {
            kind:
                MessageKind::Poll {
                    question,
                    options,
                    selectable_count,
                    is_quiz,
                    correct_option,
                    votes,
                },
            ..
        } = classify(&message)
        else {
            panic!("expected poll");
        };
        assert_eq!(question, "Lunch?");
        assert_eq!(
            options,
            vec![
                crate::domain::PollOption { name: "Yes".into() },
                crate::domain::PollOption { name: "No".into() },
            ]
        );
        assert_eq!(selectable_count, 2);
        assert!(!is_quiz);
        assert_eq!(correct_option, None);
        assert!(votes.is_empty());

        poll.poll_type = Some(wa::message::PollType::QUIZ);
        poll.correct_answer = MessageField::some(option_yes.clone());
        poll.selectable_options_count = Some(1);
        let mut v3 = wa::Message::default();
        v3.poll_creation_message_v3 = MessageField::some(poll.clone());
        let Content::Message {
            kind:
                MessageKind::Poll {
                    is_quiz,
                    correct_option,
                    selectable_count,
                    ..
                },
            ..
        } = classify(&v3)
        else {
            panic!("expected quiz");
        };
        assert!(is_quiz);
        assert_eq!(correct_option.as_deref(), Some("Yes"));
        assert_eq!(selectable_count, 1);

        let mut inner = wa::Message::default();
        inner.poll_creation_message_v3 = MessageField::some(poll.clone());
        let mut wrapper = wa::message::FutureProofMessage::default();
        wrapper.message = MessageField::some(inner);
        let mut v4 = wa::Message::default();
        v4.poll_creation_message_v4 = MessageField::some(wrapper);
        assert!(matches!(
            classify(&v4),
            Content::Message {
                kind: MessageKind::Poll { is_quiz: true, .. },
                ..
            }
        ));
        let mut v6 = wa::Message::default();
        v6.poll_creation_message_v6 = MessageField::some(poll);
        assert!(matches!(
            classify(&v6),
            Content::Message {
                kind: MessageKind::Poll { is_quiz: true, .. },
                ..
            }
        ));
    }

    #[test]
    fn classifies_poll_updates_and_event_responses() {
        let mut poll_update = wa::message::PollUpdateMessage::default();
        poll_update.poll_creation_message_key = key("POLL1");
        let mut vote = wa::message::PollEncValue::default();
        vote.enc_payload = Some(vec![1, 2, 3]);
        vote.enc_iv = Some(vec![4; 12]);
        poll_update.vote = MessageField::some(vote);
        let mut message = wa::Message::default();
        message.poll_update_message = MessageField::some(poll_update);
        assert_eq!(
            classify(&message),
            Content::PollVote {
                target: "POLL1".into(),
                enc_payload: vec![1, 2, 3],
                enc_iv: vec![4; 12],
            }
        );

        let mut response = wa::message::EncEventResponseMessage::default();
        response.event_creation_message_key = key("EVT1");
        response.enc_payload = Some(vec![5, 6]);
        response.enc_iv = Some(vec![7; 12]);
        let mut message = wa::Message::default();
        message.enc_event_response_message = MessageField::some(response);
        assert_eq!(
            classify(&message),
            Content::EventResponse {
                target: "EVT1".into(),
                enc_payload: vec![5, 6],
                enc_iv: vec![7; 12],
            }
        );
    }

    #[test]
    fn converts_events_locations_contacts_and_group_invites() {
        let mut location = wa::message::LocationMessage::default();
        location.degrees_latitude = Some(4.711);
        location.degrees_longitude = Some(-74.0721);
        location.name = Some("Bogotá".into());
        let mut event = wa::message::EventMessage::default();
        event.name = Some("Launch".into());
        event.description = Some("Demo day".into());
        event.start_time = Some(1_700_000_000);
        event.end_time = Some(1_700_003_600);
        event.extra_guests_allowed = Some(true);
        event.location = MessageField::some(location.clone());
        let mut message = wa::Message::default();
        message.event_message = MessageField::some(event);
        let Content::Message {
            kind:
                MessageKind::Event {
                    name,
                    description,
                    start_time,
                    end_time,
                    location_name,
                    extra_guests_allowed,
                    ..
                },
            ..
        } = classify(&message)
        else {
            panic!("expected event");
        };
        assert_eq!(name, "Launch");
        assert_eq!(description.as_deref(), Some("Demo day"));
        assert_eq!(start_time, 1_700_000_000);
        assert_eq!(end_time, Some(1_700_003_600));
        assert_eq!(location_name.as_deref(), Some("Bogotá"));
        assert!(extra_guests_allowed);

        let mut invite = wa::message::EventInviteMessage::default();
        invite.event_title = Some("Picnic".into());
        invite.start_time = Some(1_700_000_000);
        invite.caption = Some("Bring snacks".into());
        invite.location_name = Some("Park".into());
        invite.call_link = Some("https://meet.example/picnic".into());
        let mut message = wa::Message::default();
        message.event_invite_message = MessageField::some(invite);
        let Content::Message {
            kind:
                MessageKind::Event {
                    name,
                    description,
                    location_name,
                    join_link,
                    ..
                },
            ..
        } = classify(&message)
        else {
            panic!("expected event invite");
        };
        assert_eq!(name, "Picnic");
        assert_eq!(description.as_deref(), Some("Bring snacks"));
        assert_eq!(location_name.as_deref(), Some("Park"));
        assert_eq!(join_link.as_deref(), Some("https://meet.example/picnic"));

        let mut message = wa::Message::default();
        message.location_message = MessageField::some(location);
        assert!(matches!(
            classify(&message),
            Content::Message {
                kind: MessageKind::Location {
                    latitude,
                    longitude,
                    name: Some(name),
                    live: false,
                    ..
                },
                ..
            } if (latitude - 4.711).abs() < 1e-9
                && (longitude + 74.0721).abs() < 1e-9
                && name == "Bogotá"
        ));
        let mut live = wa::message::LiveLocationMessage::default();
        live.degrees_latitude = Some(1.0);
        live.degrees_longitude = Some(2.0);
        let mut message = wa::Message::default();
        message.live_location_message = MessageField::some(live);
        assert!(matches!(
            classify(&message),
            Content::Message {
                kind: MessageKind::Location { live: true, .. },
                ..
            }
        ));

        let mut contact = wa::message::ContactMessage::default();
        contact.display_name = Some("Ada".into());
        contact.vcard = Some(
            "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ada\r\nTEL;TYPE=CELL:+1 555 123 4567\r\nEND:VCARD\r\n"
                .into(),
        );
        let mut message = wa::Message::default();
        message.contact_message = MessageField::some(contact.clone());
        let Content::Message {
            kind: MessageKind::ContactCard { contacts },
            ..
        } = classify(&message)
        else {
            panic!("expected contact");
        };
        assert_eq!(contacts.len(), 1);
        assert_eq!(contacts[0].display_name, "Ada");
        assert_eq!(contacts[0].phones, vec!["15551234567"]);

        let mut array = wa::message::ContactsArrayMessage::default();
        array.display_name = Some("Team".into());
        array.contacts = vec![contact];
        let mut message = wa::Message::default();
        message.contacts_array_message = MessageField::some(array);
        assert!(matches!(
            classify(&message),
            Content::Message {
                kind: MessageKind::ContactCard { contacts },
                ..
            } if contacts.len() == 1
        ));

        let mut group = wa::message::GroupInviteMessage::default();
        group.group_jid = Some("123@g.us".into());
        group.group_name = Some("Team".into());
        group.invite_code = Some("CODE".into());
        group.invite_expiration = Some(1_700_000_000);
        group.caption = Some("Join us".into());
        let mut message = wa::Message::default();
        message.group_invite_message = MessageField::some(group);
        assert_eq!(
            classify(&message),
            Content::Message {
                kind: MessageKind::GroupInvite {
                    group_jid: "123@g.us".into(),
                    group_name: "Team".into(),
                    invite_code: "CODE".into(),
                    expiration: Some(1_700_000_000),
                    caption: Some("Join us".into()),
                },
                view_once: false,
            }
        );
    }

    #[test]
    fn reads_message_secret_only_when_thirty_two_bytes() {
        let mut context = wa::MessageContextInfo::default();
        context.message_secret = Some(vec![3u8; 32]);
        let mut message = wa::Message::text("hi");
        message.message_context_info = MessageField::some(context.clone());
        assert_eq!(message_secret(&message), Some(vec![3u8; 32]));
        context.message_secret = Some(vec![3u8; 16]);
        let mut bad = wa::Message::text("hi");
        bad.message_context_info = MessageField::some(context);
        assert_eq!(message_secret(&bad), None);
    }
}
