use crate::domain::{
    CallOutcome, EventRsvp, MediaMeta, MessageKind, PollOption, PollVote, SharedContact,
    StatusContent, StickerSound, extract_vcard_phones,
};
use whatsapp_rust::prelude::{MessageExt, wa};
use whatsapp_rust::waproto::protobuf::MessageField;

mod interactive;
mod meta;

pub use meta::{first_https_url, history_muted_until, link_preview, muted_until};

#[derive(Debug, PartialEq)]
pub enum Content {
    Message {
        kind: MessageKind,
        view_once: bool,
    },
    Edit {
        target: String,
        body: String,
        edited_kind: Option<MessageKind>,
    },
    EventEdit {
        target: String,
        kind: MessageKind,
    },
    ScheduledEnvelope {
        reveal_key_id: String,
    },
    Revoke {
        target: String,
    },
    Reaction {
        target: String,
        emoji: String,
    },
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
    LiveLocationUpdate {
        target: String,
        latitude: f64,
        longitude: f64,
    },
    LiveLocationEnded {
        target: String,
    },
    Ignore,
}
pub const DEFAULT_PIN_DURATION_SECS: u32 = 7 * 86_400;
pub const UNSUPPORTED_MESSAGE_TEXT: &str =
    "This message isn't supported here. Open it on your phone.";
pub const DEFAULT_STATUS_BACKGROUND: u32 = 0xFF1E6E4F;
pub fn status_content(message: &wa::Message) -> Option<StatusContent> {
    let base = message.get_base_message();
    if let Some(m) = base.image_message.as_option() {
        return Some(StatusContent::Image {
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
        return Some(StatusContent::Video {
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
    if let Some(ext) = base.extended_text_message.as_option()
        && let Some(text) = non_empty(&ext.text)
    {
        return Some(StatusContent::Text {
            text,
            background_argb: ext.background_argb.unwrap_or(DEFAULT_STATUS_BACKGROUND),
            font: ext.font.map_or(0, |font| font as i32),
        });
    }
    if let Some(text) = base.conversation.as_deref().filter(|text| !text.is_empty()) {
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
            (Some(Type::MESSAGE_EDIT), Some(target)) => {
                let Some(edited) = protocol.edited_message.as_option() else {
                    return Content::Ignore;
                };
                let edited_base = edited.get_base_message();
                if let Some(location) = edited_base.live_location_message.as_option() {
                    return Content::LiveLocationUpdate {
                        target,
                        latitude: location.degrees_latitude.unwrap_or(0.0),
                        longitude: location.degrees_longitude.unwrap_or(0.0),
                    };
                }
                if edited_base.event_message.as_option().is_some()
                    && let Some(kind @ MessageKind::Event { .. }) = kind_of(edited_base)
                {
                    return Content::EventEdit { target, kind };
                }
                match kind_of(edited_base) {
                    Some(MessageKind::Text(body)) => Content::Edit {
                        target,
                        body,
                        edited_kind: None,
                    },
                    Some(
                        kind @ (MessageKind::Image { .. }
                        | MessageKind::Video { .. }
                        | MessageKind::Document { .. }),
                    ) => {
                        let body = match &kind {
                            MessageKind::Image { caption, .. }
                            | MessageKind::Video { caption, .. }
                            | MessageKind::Document { caption, .. } => {
                                caption.clone().unwrap_or_default()
                            }
                            _ => String::new(),
                        };
                        Content::Edit {
                            target,
                            body,
                            edited_kind: Some(kind),
                        }
                    }
                    _ => edited_body(edited).map_or(Content::Ignore, |body| Content::Edit {
                        target,
                        body,
                        edited_kind: None,
                    }),
                }
            }
            (Some(Type::EPHEMERAL_SETTING), _) => Content::EphemeralSetting {
                duration_secs: protocol.ephemeral_expiration.unwrap_or(0),
            },
            _ => Content::Ignore,
        };
    }
    if let Some(update) = base.request_location_update_message.as_option() {
        let target = update.key.as_option().and_then(|key| key.id.clone());
        if let (Some(target), Some(wa::message::request_location_update_message::UpdateType::Cancel)) =
            (target, update.update_type)
        {
            return Content::LiveLocationEnded { target };
        }
        return Content::Ignore;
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
    if let Some(env) = whatsapp_rust::wacore::scheduled::ScheduledMessage::from_message(message) {
        return Content::ScheduledEnvelope {
            reveal_key_id: env.reveal_key_id().to_owned(),
        };
    }
    match kind_of(base) {
        Some(kind) => Content::Message { kind, view_once },
        None => {
            if has_unrecognized_user_payload(base) {
                tracing::debug!("retained unrecognized WhatsApp message payload as unsupported");
                Content::Message {
                    kind: MessageKind::Unsupported,
                    view_once,
                }
            } else {
                Content::Ignore
            }
        }
    }
}
fn has_unrecognized_user_payload(base: &wa::Message) -> bool {
    let mut stripped = base.clone();
    stripped.message_context_info = MessageField::none();
    stripped.sender_key_distribution_message = MessageField::none();
    stripped.fast_ratchet_key_sender_key_distribution_message = MessageField::none();
    stripped.protocol_message = MessageField::none();
    stripped.reaction_message = MessageField::none();
    stripped.enc_reaction_message = MessageField::none();
    stripped.poll_update_message = MessageField::none();
    stripped.enc_event_response_message = MessageField::none();
    stripped.pin_in_chat_message = MessageField::none();
    stripped.keep_in_chat_message = MessageField::none();
    stripped.request_location_update_message = MessageField::none();
    stripped.chat = MessageField::none();
    stripped.call = MessageField::none();
    whatsapp_rust::waproto::protobuf::Message::encoded_len(&stripped) > 0
}
fn edited_body(message: &wa::Message) -> Option<String> {
    let base = message.get_base_message();
    message
        .text_content()
        .or_else(|| message.get_caption())
        .map(str::to_owned)
        .or_else(|| {
            (base.conversation.as_deref() == Some("")
                || base
                    .extended_text_message
                    .as_option()
                    .and_then(|ext| ext.text.as_deref())
                    == Some(""))
            .then(String::new)
        })
}
pub(super) fn non_empty(text: &Option<String>) -> Option<String> {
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
    if let Some(m) = base
        .image_message
        .as_option()
        .or_else(|| base.instant_image_message.as_option())
    {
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
        .or_else(|| base.instant_video_message.as_option())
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
            ptv: false,
        });
    }
    if let Some(m) = base.ptv_message.as_option() {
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
            gif_playback: false,
            ptv: true,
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
            live: m.is_live.unwrap_or(false),
            live_ended: false,
            live_updated_at: None,
            live_expires_at: None,
        });
    }
    if let Some(m) = base.live_location_message.as_option() {
        return Some(MessageKind::Location {
            latitude: m.degrees_latitude.unwrap_or(0.0),
            longitude: m.degrees_longitude.unwrap_or(0.0),
            name: None,
            address: None,
            live: true,
            live_ended: false,
            live_updated_at: None,
            live_expires_at: None,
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
    if let Some(m) = base.call_log_messsage.as_option() {
        return Some(call_log_kind(m));
    }
    if let Some(kind) = interactive::kind_of(base) {
        return Some(kind);
    }
    placeholder(base).map(MessageKind::System)
}
fn call_log_kind(m: &wa::message::CallLogMessage) -> MessageKind {
    use wa::message::call_log_message::CallOutcome as ProtoOutcome;
    let outcome = match m.call_outcome {
        Some(ProtoOutcome::CONNECTED) => CallOutcome::Connected,
        Some(ProtoOutcome::MISSED) => CallOutcome::Missed,
        Some(ProtoOutcome::FAILED) => CallOutcome::Unavailable,
        Some(ProtoOutcome::REJECTED) => CallOutcome::Declined,
        Some(ProtoOutcome::ACCEPTED_ELSEWHERE) => CallOutcome::AcceptedElsewhere,
        Some(ProtoOutcome::ONGOING) => CallOutcome::Ongoing,
        Some(ProtoOutcome::SILENCED_BY_DND)
        | Some(ProtoOutcome::SILENCED_UNKNOWN_CALLER) => CallOutcome::Silenced,
        None => CallOutcome::Missed,
        _ => CallOutcome::Missed,
    };
    let duration_secs = m
        .duration_secs
        .and_then(|d| (d > 0 && d <= i64::from(u32::MAX)).then_some(d as u32));
    MessageKind::Call {
        call_id: None,
        is_video: m.is_video.unwrap_or(false),
        is_group: m.participants.len() > 2,
        outcome,
        duration_secs,
    }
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
    let is_quiz = m.poll_type == Some(wa::message::PollType::QUIZ) || correct_option.is_some();
    let selectable_count = m.selectable_options_count.unwrap_or(0);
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
        .or_else(|| {
            fallback_name
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
        })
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
    } else if base.request_phone_number_message.is_set() {
        Some("Asked for your phone number".to_owned())
    } else if base.request_payment_message.is_set()
        || base.payment_invite_message.is_set()
        || base.payment_reminder_message.is_set()
    {
        Some("Payment request".to_owned())
    } else if base.send_payment_message.is_set()
        || base.decline_payment_request_message.is_set()
        || base.cancel_payment_request_message.is_set()
        || base.split_payment_message.is_set()
        || base.split_payment_update_message.is_set()
        || base.payment_details_message.is_set()
        || base.invoice_message.is_set()
    {
        Some("Payment".to_owned())
    } else if unsupported_visible(base) {
        Some(UNSUPPORTED_MESSAGE_TEXT.to_owned())
    } else {
        None
    }
}

fn unsupported_visible(base: &wa::Message) -> bool {
    base.highly_structured_message.is_set()
        || base.enc_reaction_message.is_set()
        || base.enc_comment_message.is_set()
        || base.secret_encrypted_message.is_set()
        || base.comment_message.is_set()
        || base.bcall_message.is_set()
        || base.newsletter_admin_invite_message.is_set()
        || base.newsletter_follower_invite_message_v2.is_set()
        || base.newsletter_admin_profile_status_message.is_set()
        || base.question_response_message.is_set()
        || base.music_message.is_set()
        || base.sticker_pack_message.is_set()
        || base.poll_result_snapshot_message.is_set()
        || base.poll_result_snapshot_message_v3.is_set()
        || base.poll_add_option_message.is_set()
        || base.rich_response_message.is_set()
        || base.status_notification_message.is_set()
        || base.status_question_answer_message.is_set()
        || base.status_quoted_message.is_set()
        || base.status_sticker_interaction_message.is_set()
        || base.request_location_message.is_set()
        || base.request_location_update_message.is_set()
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
        interactive::thumbnail(base)
    };
    bytes.filter(|b| !b.is_empty())
}
pub fn quote(message: &wa::Message) -> Option<(String, Option<String>, String)> {
    let context = message.context_info()?;
    let id = context.stanza_id.clone().filter(|id| !id.is_empty())?;
    let preview = context
        .quoted_message
        .as_option()
        .map(|quoted| {
            let view_once = is_view_once_quoted(quoted);
            let kind = kind_of(quoted.get_base_message());
            if view_once {
                match kind {
                    Some(MessageKind::Image { .. }) => "Photo".to_owned(),
                    Some(MessageKind::Video { .. }) => "Video".to_owned(),
                    Some(MessageKind::Audio { .. }) => "Voice message".to_owned(),
                    _ => "View once message".to_owned(),
                }
            } else {
                kind.map(|kind| kind.preview()).unwrap_or_default()
            }
        })
        .unwrap_or_default();
    Some((id, context.participant.clone(), preview))
}
fn is_view_once_quoted(message: &wa::Message) -> bool {
    let base = message.get_base_message();
    message.is_view_once()
        || message.view_once_message.is_set()
        || message.view_once_message_v2.is_set()
        || message.view_once_message_v2_extension.is_set()
        || message
            .ephemeral_message
            .as_option()
            .and_then(|wrapper| wrapper.message.as_option())
            .is_some_and(is_view_once_quoted)
        || base.image_message.as_option().and_then(|m| m.view_once) == Some(true)
        || base.video_message.as_option().and_then(|m| m.view_once) == Some(true)
        || base.audio_message.as_option().and_then(|m| m.view_once) == Some(true)
}
pub fn mentioned(message: &wa::Message) -> (Vec<String>, bool) {
    message
        .context_info()
        .map_or((Vec::new(), false), |context| {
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
#[cfg(test)]
mod location_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_interactive;
#[cfg(test)]
mod tests_wave22;
#[cfg(test)]
mod tests_wave3;
