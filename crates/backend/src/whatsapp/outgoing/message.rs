use super::*;

pub const SEND_TIMEOUT: Duration = Duration::from_secs(90);
pub const UPLOAD_TIMEOUT: Duration = Duration::from_secs(180);
pub const MAX_UPLOAD_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const NOT_CONNECTED: &str = "Not connected to WhatsApp";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryMode {
    Initial,
    Retry,
}

pub struct Delivery {
    pub chat: ChatId,
    pub id: MessageId,
    pub message: wa::Message,
    pub mode: DeliveryMode,
}
pub fn record(core: &Core, item: &MessageItem, raw: Option<&wa::Message>) -> Option<ChatId> {
    let encoded = raw.map(whatsapp_rust::waproto::protobuf::Message::encode_to_vec);
    let (saved, _) =
        core.insert_message_with_chat(item.clone(), encoded.as_deref(), true, |chat, saved| {
            if saved.timestamp >= chat.last_message_ts {
                set_last(chat, saved);
            }
        })?;
    Some(saved.chat_id)
}
fn view_once_quote_stub(original: &MessageItem) -> &'static str {
    match &original.kind {
        MessageKind::Image { .. } => "Photo",
        MessageKind::Video { .. } => "Video",
        MessageKind::Audio { ptt: true, .. } => "Voice message",
        MessageKind::Audio { .. } => "Audio",
        _ if original.outgoing => crate::domain::VIEW_ONCE_SENT_TEXT,
        _ => crate::domain::VIEW_ONCE_RECEIVED_TEXT,
    }
}

pub fn quoted_reply(
    core: &Core,
    chat: &ChatId,
    reply_to: Option<&MessageId>,
    reply_chat: Option<&ChatId>,
) -> Option<QuotedMessage> {
    let source_chat = reply_chat.unwrap_or(chat);
    let original = core.get_message(source_chat, reply_to?)?;
    let (preview, thumbnail_path) = if original.view_once {
        (view_once_quote_stub(&original).to_owned(), None)
    } else {
        (original.preview(), original.kind.quote_thumbnail())
    };
    Some(QuotedMessage {
        message_id: original.id,
        sender_name: original.sender_name,
        preview,
        thumbnail_path,
        remote_jid: (source_chat != chat).then(|| source_chat.clone()),
        from_me: original.outgoing,
    })
}
pub fn pending(
    core: &Core,
    chat: &ChatId,
    kind: MessageKind,
    reply_to: Option<&MessageId>,
    reply_chat: Option<&ChatId>,
) -> MessageItem {
    let reply_to = quoted_reply(core, chat, reply_to, reply_chat);
    let resolved = core.resolve_merged(chat);
    MessageItem {
        id: new_message_id(),
        chat_id: chat.clone(),
        sender_id: UserId::new(core.own().id()),
        sender_name: "You".to_owned(),
        outgoing: true,
        timestamp: core.effective_now(),
        seq: 0,
        kind,
        reply_to,
        reactions: Vec::new(),
        receipt: ReceiptState::Pending,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: core
            .get_chat(&resolved)
            .map_or(0, |summary| summary.ephemeral_expiration),
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    }
}
pub fn raw_message(core: &Core, chat: &ChatId, id: &MessageId) -> Option<wa::Message> {
    let raw = core
        .checked(core.store.get_raw_message(chat, id))
        .flatten()?;
    codec::message_decode(&raw).ok()
}
pub fn reply_context(
    core: &Core,
    chat: &ChatId,
    reply_to: Option<&MessageId>,
    reply_chat: Option<&ChatId>,
) -> Option<wa::ContextInfo> {
    let source_chat = reply_chat.unwrap_or(chat);
    let original = core.get_message(source_chat, reply_to?)?;
    let quoted = if original.view_once {
        wa::Message::text(view_once_quote_stub(&original))
    } else {
        match raw_message(core, source_chat, &original.id) {
            Some(raw) => *raw.prepare_for_quote(),
            None => wa::Message::text(original.preview()),
        }
    };
    let mut context = wa::ContextInfo::default();
    context.stanza_id = Some(original.id.0.clone());
    context.participant = Some(if original.outgoing {
        core.own().id()
    } else {
        core.wire_sender(&original)
    });
    if source_chat != chat {
        context.remote_jid = Some(
            super::jid::parse(source_chat.as_str())
                .map(|jid| jid.to_non_ad_string())
                .unwrap_or_else(|| source_chat.0.clone()),
        );
    }
    context.quoted_message = MessageField::some(quoted);
    Some(context)
}
pub fn text_message(text: &str, context: Option<wa::ContextInfo>) -> wa::Message {
    match context {
        Some(context) => wa::Message::text_with_context(text, context),
        None => wa::Message::text(text),
    }
}
pub fn text_message_with_preview(
    text: &str,
    context: Option<wa::ContextInfo>,
    preview: Option<&LinkPreview>,
) -> wa::Message {
    let Some(preview) = preview else {
        return text_message(text, context);
    };
    let mut extended = wa::message::ExtendedTextMessage::default();
    extended.text = Some(text.to_owned());
    if let Some(context) = context {
        extended.context_info = MessageField::some(context);
    }
    extended.matched_text = Some(preview.url.clone());
    extended.title = preview.title.clone();
    extended.description = preview.description.clone();
    let mut message = wa::Message::default();
    message.extended_text_message = MessageField::some(extended);
    message
}
pub fn build_text(
    core: &Core,
    chat: &ChatId,
    body: String,
    reply_to: Option<&MessageId>,
    reply_chat: Option<&ChatId>,
    mentions: Vec<Mention>,
    link_preview: Option<LinkPreview>,
) -> Option<Delivery> {
    if body.trim().is_empty() {
        return None;
    }
    let mut context = reply_context(core, chat, reply_to, reply_chat);
    let wires: Vec<String> = mentions.iter().filter_map(|m| m.wire.clone()).collect();
    if !wires.is_empty() {
        context
            .get_or_insert_with(wa::ContextInfo::default)
            .mentioned_jid = wires;
    }
    let message = text_message_with_preview(&body, context, link_preview.as_ref());
    let mut item = pending(core, chat, MessageKind::Text(body), reply_to, reply_chat);
    item.mentions = mentions;
    item.link_preview = link_preview;
    let saved_chat = record(core, &item, Some(&message))?;
    Some(Delivery {
        chat: saved_chat,
        id: item.id,
        message,
        mode: DeliveryMode::Initial,
    })
}

#[cfg(test)]
pub fn text(
    core: &Core,
    chat: &ChatId,
    body: String,
    reply_to: Option<&MessageId>,
    mentions: Vec<Mention>,
) -> Option<Delivery> {
    build_text(core, chat, body, reply_to, None, mentions, None)
}
#[cfg(test)]
pub fn text_replying(
    core: &Core,
    chat: &ChatId,
    body: String,
    reply_to: Option<&MessageId>,
    reply_chat: Option<&ChatId>,
    mentions: Vec<Mention>,
) -> Option<Delivery> {
    build_text(core, chat, body, reply_to, reply_chat, mentions, None)
}
pub fn prepare_text(
    core: &Core,
    chat: &ChatId,
    body: String,
    reply_to: Option<&MessageId>,
    reply_chat: Option<&ChatId>,
    mentions: Vec<Mention>,
) -> Option<Delivery> {
    build_text(core, chat, body, reply_to, reply_chat, mentions, None)
}
pub async fn attach_link_preview(core: &Core, mut delivery: Delivery) -> Delivery {
    let _preparing = core.begin_uploading(&delivery.id);
    if core.settings().disable_link_previews {
        return delivery;
    }
    let Some(text) = delivery.message.text_content().map(str::to_owned) else {
        return delivery;
    };
    let Some(url) = convert::first_https_url(&text) else {
        return delivery;
    };
    let Some(metadata) = fetch_link_metadata(&url).await else {
        return delivery;
    };
    let preview = LinkPreview {
        url: url.clone(),
        title: metadata.title,
        description: metadata.description,
        canonical_url: Some(url),
        thumbnail_path: None,
    };
    let chat = core.resolve_merged(&delivery.chat);
    delivery.chat = chat.clone();
    let context = delivery
        .message
        .extended_text_message
        .as_option()
        .and_then(|ext| ext.context_info.as_option().cloned());
    let updated_message = text_message_with_preview(&text, context, Some(&preview));
    let encoded = updated_message.encode_to_vec();
    let saved = {
        let _guard = lock(&core.writes);
        let Some(mut item) = core.get_message(&chat, &delivery.id) else {
            return delivery;
        };
        if item.deleted
            || item.receipt != ReceiptState::Pending
            || !matches!(&item.kind, MessageKind::Text(current) if current == &text)
        {
            return delivery;
        }
        item.link_preview = Some(preview);
        core.checked(core.store.replace_message(&item)).is_some()
            && core.checked(core.store.set_raw_message(&chat, &delivery.id, &encoded))
                == Some(true)
    };
    if saved {
        delivery.message = updated_message;
        core.emit_message_and_preview(&chat, &delivery.id);
    }
    delivery
}
