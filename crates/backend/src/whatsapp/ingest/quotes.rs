use super::*;

const DELETED_QUOTE_PREVIEW: &str = "This message was deleted";

pub fn quoted(core: &Core, chat: &ChatId, message: &wa::Message) -> Option<QuotedMessage> {
    let wire = convert::quote(message)?;
    let id = MessageId::new(wire.message_id);
    let remote_jid = wire
        .remote_jid
        .as_deref()
        .and_then(jid::parse)
        .map(|parsed| core.resolve_merged(&ChatId::new(core.canonical(&parsed, None))))
        .filter(|origin| origin != chat);
    let lookup_chat = remote_jid.as_ref().unwrap_or(chat);
    let original = core.get_message(lookup_chat, &id);
    if original.is_none() && core.is_message_expired(lookup_chat, &id) {
        return None;
    }
    let sender_name = match (wire.participant, &original) {
        (Some(participant), _) => {
            let participant = core.canonical_str(&participant);
            if core.own().is(&participant) {
                "You".to_owned()
            } else {
                core.name_of(&participant)
            }
        }
        (None, Some(original)) => original.sender_name.clone(),
        (None, None) => String::new(),
    };
    let (preview, thumbnail_path) = match &original {
        Some(o) if o.deleted => (DELETED_QUOTE_PREVIEW.to_owned(), None),
        Some(o) if o.view_once => (o.preview(), None),
        Some(o) => {
            let local_preview = o.preview();
            let preview = if local_preview.is_empty() {
                wire.preview
            } else {
                local_preview
            };
            (preview, o.kind.quote_thumbnail())
        }
        None => (wire.preview, None),
    };
    Some(QuotedMessage {
        message_id: id,
        sender_name,
        preview,
        thumbnail_path,
        remote_jid,
    })
}
