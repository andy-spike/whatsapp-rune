use super::*;

pub fn status_quote_message(content: &StatusContent) -> wa::Message {
    match content {
        StatusContent::Text { text, .. } => wa::Message::text(text.clone()),
        StatusContent::Image { caption, .. } => {
            wa::Message::text(caption.clone().unwrap_or_else(|| "Photo".to_owned()))
        }
        StatusContent::Video { caption, .. } => {
            wa::Message::text(caption.clone().unwrap_or_else(|| "Video".to_owned()))
        }
    }
}
pub fn status_reply(
    core: &Core,
    author: &UserId,
    status: &StatusItem,
    body: String,
) -> Option<Delivery> {
    if body.trim().is_empty() {
        return None;
    }
    let parsed = super::jid::parse(author.as_str())?;
    if parsed.is_group()
        || parsed.is_status_broadcast()
        || parsed.is_broadcast_list()
        || parsed.is_newsletter()
    {
        return None;
    }
    let chat = core.resolve_merged(&ChatId::new(core.canonical_str(author.as_str())));
    let mut context = wa::ContextInfo::default();
    context.stanza_id = Some(status.id.0.clone());
    context.participant = Some(
        status
            .wire_author
            .clone()
            .unwrap_or_else(|| author.0.clone()),
    );
    context.remote_jid = Some("status@broadcast".to_owned());
    context.quoted_message = MessageField::some(status_quote_message(&status.content));
    let message = text_message(&body, Some(context));
    let mut item = pending(core, &chat, MessageKind::Text(body), None, None);
    item.reply_to = Some(QuotedMessage {
        message_id: status.id.clone(),
        sender_name: status.author_name.clone(),
        preview: status.content.preview(),
        thumbnail_path: status
            .content
            .media()
            .and_then(|media| media.thumbnail_path.clone()),
        remote_jid: Some(ChatId::new("status@broadcast")),
        from_me: status.outgoing,
    });
    let saved_chat = record(core, &item, Some(&message))?;
    Some(Delivery {
        chat: saved_chat,
        id: item.id,
        message,
        mode: DeliveryMode::Initial,
    })
}
