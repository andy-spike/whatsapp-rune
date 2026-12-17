use whatsapp_rust::prelude::{MessageExt, wa};

use crate::domain::{
    AppSettings, ChatSummary, LinkPreview, MUTED_FOREVER, MediaMeta, MessageKind, StickerSound,
};

#[derive(Debug, PartialEq)]
pub enum Content {
    Message { kind: MessageKind, view_once: bool },
    Edit { target: String, body: String },
    Revoke { target: String },
    Reaction { target: String, emoji: String },
    Pin { target: String, pin: bool, duration_secs: u32 },
    Keep { target: String, keep: bool },
    EphemeralSetting { duration_secs: u32 },
    Ignore,
}

pub const DEFAULT_PIN_DURATION_SECS: u32 = 7 * 86_400;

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
    placeholder(base).map(MessageKind::System)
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
    if base.location_message.is_set() || base.live_location_message.is_set() {
        Some("Location".to_owned())
    } else if base.contact_message.is_set() || base.contacts_array_message.is_set() {
        Some("Contact card".to_owned())
    } else if base.poll_creation_message.is_set()
        || base.poll_creation_message_v2.is_set()
        || base.poll_creation_message_v3.is_set()
        || base.poll_creation_message_v4.is_set()
        || base.poll_creation_message_v5.is_set()
        || base.poll_creation_message_v6.is_set()
    {
        Some("Poll".to_owned())
    } else if base.group_invite_message.is_set() {
        Some("Group invite".to_owned())
    } else if base.event_message.is_set() || base.event_invite_message.is_set() {
        Some("Event".to_owned())
    } else if base.scheduled_call_creation_message.is_set() {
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
}
