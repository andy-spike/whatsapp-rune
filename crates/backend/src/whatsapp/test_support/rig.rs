#![allow(unused_imports)]
use std::path::PathBuf;
use std::sync::Arc;

use whatsapp_rust::prelude::{MessageBuilderExt, MessageExt, wa};
use whatsapp_rust::types::events::Event;
use whatsapp_rust::types::message::{MessageInfo, MessageSource};
use whatsapp_rust::waproto::protobuf::MessageField;

use crate::bridge::{self, AppBridge, BackendEvent};
use crate::domain::*;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::core::Core;
use crate::whatsapp::{ingest, jid};

pub(crate) const ANA: &str = "15550001111@s.whatsapp.net";

pub(crate) const BOB: &str = "15550002222@s.whatsapp.net";

pub(crate) const GROUP: &str = "1203630000@g.us";

pub(crate) struct Rig {
    pub(crate) core: Arc<Core>,
    pub(crate) store: Arc<SqliteChatStore>,
    pub(crate) app: AppBridge,
    media_dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.media_dir);
    }
}

impl Rig {
    pub(crate) fn new() -> Self {
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (app, worker) = bridge::channel(None);
        static NEXT_DIR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "whatsapp-rune-test-media-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::create_dir_all(&dir);
        let core = Arc::new(Core::new(store.clone(), worker.sink(), dir.clone()));
        core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
        Self {
            core,
            store,
            app,
            media_dir: dir,
        }
    }

    pub(crate) fn events(&self) -> Vec<BackendEvent> {
        let mut out = Vec::new();
        self.app.drain_events(&mut out);
        out
    }

    pub(crate) fn receive(&self, from: Incoming<'_>, message: wa::Message) {
        let source = MessageSource {
            chat: jid::parse(from.chat).unwrap(),
            sender: jid::parse(from.sender).unwrap(),
            sender_alt: from.sender_alt.and_then(jid::parse),
            is_from_me: from.from_me,
            is_group: from.chat.ends_with("@g.us"),
            ..MessageSource::default()
        };
        let info = MessageInfo {
            source,
            id: from.id.into(),
            push_name: "Ana".into(),
            ..MessageInfo::default()
        };
        let event = batch(message, info);
        ingest::handle(&self.core, &event);
    }

    pub(crate) fn receive_at(&self, from: Incoming<'_>, at: i64, message: wa::Message) {
        let source = MessageSource {
            chat: jid::parse(from.chat).unwrap(),
            sender: jid::parse(from.sender).unwrap(),
            sender_alt: from.sender_alt.and_then(jid::parse),
            is_from_me: from.from_me,
            is_group: from.chat.ends_with("@g.us"),
            ..MessageSource::default()
        };
        let info = MessageInfo {
            source,
            id: from.id.into(),
            push_name: "Ana".into(),
            timestamp: whatsapp_rust::Timestamp::from_secs(at)
                .unwrap_or(whatsapp_rust::Timestamp::UNIX_EPOCH),
            ..MessageInfo::default()
        };
        let event = batch(message, info);
        ingest::handle(&self.core, &event);
    }

    pub(crate) fn stored(&self, chat: &str, id: &str) -> Option<MessageItem> {
        self.store
            .get_message(&ChatId::new(chat), &MessageId::new(id))
            .unwrap()
    }

    pub(crate) fn chat(&self, id: &str) -> ChatSummary {
        self.store.get_chat(&ChatId::new(id)).unwrap().unwrap()
    }
}

pub(crate) fn batch(message: wa::Message, info: MessageInfo) -> Event {
    use whatsapp_rust::types::events::{BatchOrigin, InboundMessage, MessageBatch};
    let inbound = InboundMessage::builder()
        .message(Arc::new(message))
        .info(Arc::new(info))
        .build();
    Event::Messages(
        MessageBatch::builder()
            .messages(Arc::from(vec![inbound]))
            .origin(BatchOrigin::Live)
            .build(),
    )
}

#[derive(Clone, Copy)]
pub(crate) struct Incoming<'a> {
    pub(crate) id: &'a str,
    pub(crate) chat: &'a str,
    pub(crate) sender: &'a str,
    pub(crate) sender_alt: Option<&'a str>,
    pub(crate) from_me: bool,
}

pub(crate) fn dm(id: &str) -> Incoming<'_> {
    Incoming {
        id,
        chat: ANA,
        sender: ANA,
        sender_alt: None,
        from_me: false,
    }
}

pub(crate) fn key(id: &str) -> MessageField<wa::MessageKey> {
    let mut key = wa::MessageKey::default();
    key.id = Some(id.into());
    MessageField::some(key)
}

pub(crate) fn revoke(id: &str) -> wa::Message {
    let mut protocol = wa::message::ProtocolMessage::default();
    protocol.key = key(id);
    protocol.r#type = Some(wa::message::protocol_message::Type::REVOKE);
    let mut message = wa::Message::default();
    message.protocol_message = MessageField::some(protocol);
    message
}

pub(crate) fn edit(id: &str, body: &str) -> wa::Message {
    let mut protocol = wa::message::ProtocolMessage::default();
    protocol.key = key(id);
    protocol.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
    protocol.edited_message = MessageField::some(wa::Message::text(body));
    let mut message = wa::Message::default();
    message.protocol_message = MessageField::some(protocol);
    message
}

pub(crate) fn reaction(id: &str, emoji: &str) -> wa::Message {
    let mut reaction = wa::message::ReactionMessage::default();
    reaction.key = key(id);
    reaction.text = Some(emoji.into());
    let mut message = wa::Message::default();
    message.reaction_message = MessageField::some(reaction);
    message
}

pub(crate) fn from<'a>(id: &'a str, chat: &'a str, sender: &'a str) -> Incoming<'a> {
    Incoming {
        id,
        chat,
        sender,
        sender_alt: None,
        from_me: false,
    }
}

pub(crate) fn receipt_event(
    chat: &str,
    sender: &str,
    sender_alt: Option<&str>,
    from_me: bool,
    kind: whatsapp_rust::types::presence::ReceiptType,
    ids: &[&str],
    ts: i64,
) -> Event {
    let source = MessageSource {
        chat: jid::parse(chat).unwrap(),
        sender: jid::parse(sender).unwrap(),
        sender_alt: sender_alt.and_then(jid::parse),
        is_from_me: from_me,
        is_group: chat.ends_with("@g.us"),
        ..MessageSource::default()
    };
    let message_ids: Vec<whatsapp_rust::wacore_binary::MessageId> =
        ids.iter().map(|id| (*id).into()).collect();
    Event::Receipt(
        whatsapp_rust::types::events::Receipt::builder()
            .source(source)
            .message_ids(message_ids)
            .timestamp(whatsapp_rust::Timestamp::from_secs(ts).unwrap())
            .r#type(kind)
            .offline(false)
            .build(),
    )
}

pub(crate) fn poll_message(secret: &[u8; 32]) -> wa::Message {
    let mut option_yes = wa::message::poll_creation_message::Option::default();
    option_yes.option_name = Some("Yes".into());
    let mut option_no = wa::message::poll_creation_message::Option::default();
    option_no.option_name = Some("No".into());
    let mut poll = wa::message::PollCreationMessage::default();
    poll.name = Some("Lunch?".into());
    poll.options = vec![option_yes, option_no];
    poll.selectable_options_count = Some(1);
    let mut message = wa::Message::default();
    message.poll_creation_message_v3 = MessageField::some(poll);
    let mut context = wa::MessageContextInfo::default();
    context.message_secret = Some(secret.to_vec());
    message.message_context_info = MessageField::some(context);
    message
}

pub(crate) fn poll_update(
    target: &str,
    secret: &[u8; 32],
    creator: &str,
    voter: &str,
    selected: &[&str],
) -> wa::Message {
    let hashes: Vec<Vec<u8>> = selected
        .iter()
        .map(|name| whatsapp_rust::wacore::poll::compute_option_hash(name).to_vec())
        .collect();
    let (enc, iv) = whatsapp_rust::wacore::poll::encrypt_poll_vote_with_secret(
        &hashes, secret, target, creator, voter,
    )
    .unwrap();
    let mut update = wa::message::PollUpdateMessage::default();
    update.poll_creation_message_key = key(target);
    let mut vote = wa::message::PollEncValue::default();
    vote.enc_payload = Some(enc);
    vote.enc_iv = Some(iv.to_vec());
    update.vote = MessageField::some(vote);
    let mut message = wa::Message::default();
    message.poll_update_message = MessageField::some(update);
    message
}

pub(crate) fn event_message(secret: &[u8; 32]) -> wa::Message {
    let mut event = wa::message::EventMessage::default();
    event.name = Some("Launch".into());
    event.start_time = Some(1_700_000_000);
    let mut message = wa::Message::default();
    message.event_message = MessageField::some(event);
    let mut context = wa::MessageContextInfo::default();
    context.message_secret = Some(secret.to_vec());
    message.message_context_info = MessageField::some(context);
    message
}

pub(crate) fn event_response(
    target: &str,
    secret: &[u8; 32],
    creator: &str,
    responder: &str,
    response: wa::message::event_response_message::EventResponseType,
    timestamp_ms: i64,
    guests: i32,
) -> wa::Message {
    let mut payload = wa::message::EventResponseMessage::default();
    payload.response = Some(response);
    payload.timestamp_ms = Some(timestamp_ms);
    payload.extra_guest_count = Some(guests);
    let (enc, iv) = whatsapp_rust::wacore::event::encrypt_event_response_with_secret(
        &payload, secret, target, creator, responder,
    )
    .unwrap();
    let mut outer = wa::message::EncEventResponseMessage::default();
    outer.event_creation_message_key = key(target);
    outer.enc_payload = Some(enc);
    outer.enc_iv = Some(iv.to_vec());
    let mut message = wa::Message::default();
    message.enc_event_response_message = MessageField::some(outer);
    message
}
