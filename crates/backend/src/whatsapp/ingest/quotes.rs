use super::*;

const DELETED_QUOTE_PREVIEW: &str = "This message was deleted";
const LOCKED_CHAT_QUOTE_PREVIEW: &str = "Message from a locked chat";

pub fn quoted(core: &Core, chat: &ChatId, message: &wa::Message) -> Option<QuotedMessage> {
    let wire = convert::quote(message)?;
    let id = MessageId::new(wire.message_id);
    let remote_jid = wire
        .remote_jid
        .as_deref()
        .and_then(jid::parse)
        .map(|parsed| core.resolve_merged(&ChatId::new(core.canonical(&parsed, None))))
        .filter(|origin| origin != chat);
    let origin_chat = remote_jid.as_ref().and_then(|origin| core.get_chat(origin));
    let origin_locked = origin_chat.as_ref().is_some_and(|c| c.locked);
    if origin_locked {
        return Some(QuotedMessage {
            message_id: id,
            sender_name: String::new(),
            preview: LOCKED_CHAT_QUOTE_PREVIEW.to_owned(),
            thumbnail_path: None,
            remote_jid,
            from_me: false,
        });
    }
    let lookup_chat = remote_jid.as_ref().unwrap_or(chat);
    let original = core.get_message(lookup_chat, &id);
    if original.is_none() && core.is_message_expired(lookup_chat, &id) {
        return None;
    }
    let tombstoned_deleted = original.is_none()
        && core
            .checked(core.store.has_deleted_message_tombstone(lookup_chat, &id))
            .unwrap_or(false);
    let allow_local_hydration = match &remote_jid {
        None => true,
        Some(_) => origin_chat
            .as_ref()
            .is_some_and(|c| c.kind == crate::domain::ChatKind::Group),
    };
    let (sender_name, from_me) = match (wire.participant, allow_local_hydration, &original) {
        (Some(participant), _, _) => {
            let participant = core.canonical_str(&participant);
            if core.own().is(&participant) {
                ("You".to_owned(), true)
            } else {
                (core.name_of(&participant), false)
            }
        }
        (None, true, Some(original)) => (original.sender_name.clone(), original.outgoing),
        _ => (String::new(), false),
    };
    let (preview, thumbnail_path) = if tombstoned_deleted || original.as_ref().is_some_and(|o| o.deleted) {
        (DELETED_QUOTE_PREVIEW.to_owned(), None)
    } else if let Some(o) = original.as_ref().filter(|o| o.view_once) {
        (o.preview(), None)
    } else if allow_local_hydration {
        match &original {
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
        }
    } else {
        (wire.preview, None)
    };
    Some(QuotedMessage {
        message_id: id,
        sender_name,
        preview,
        thumbnail_path,
        remote_jid,
        from_me,
    })
}
