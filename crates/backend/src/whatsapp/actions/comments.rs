use super::*;

pub fn load_message_comments(core: &Core, chat: ChatId, parent_message_id: MessageId) {
    let chat = core.resolve_merged(&chat);
    let comments = core.comments(&chat, &parent_message_id);
    core.emit(BackendEvent::MessageCommentsLoaded {
        chat,
        parent_message_id,
        comments,
    });
}

pub fn load_comment_counts(core: &Core, chat: ChatId) {
    let chat = core.resolve_merged(&chat);
    let counts = core.comment_counts(&chat);
    core.emit(BackendEvent::CommentCountsUpdated { chat, counts });
}

pub(crate) fn build_comment_message(text: &str, ephemeral: u32) -> wa::Message {
    let mut extended = wa::message::ExtendedTextMessage::default();
    extended.text = Some(text.to_owned());
    if ephemeral > 0 {
        let mut context = wa::ContextInfo::default();
        context.expiration = Some(ephemeral);
        extended.context_info = MessageField::some(context);
    }
    let mut body = wa::Message::default();
    body.extended_text_message = MessageField::some(extended);
    body
}

pub async fn send_message_comment(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    parent_message_id: MessageId,
    text: String,
) {
    let text = text.trim().to_owned();
    if text.is_empty() {
        return;
    }
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        core.error(
            Some(chat),
            errors::friendly_action_error("Couldn't comment. Try again.", NOT_CONNECTED),
        );
        return;
    };
    let Some(parent) = core.get_message(&chat, &parent_message_id) else {
        core.error(Some(chat), "That post is no longer available");
        return;
    };
    let chat_jid = match jid_of(chat.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            tracing::warn!(error = %error, "could not resolve chat for comment");
            core.error(
                Some(chat),
                errors::friendly_action_error("Couldn't comment. Try again.", &error),
            );
            return;
        }
    };
    if !chat_jid.is_group() {
        core.error(
            Some(chat),
            "Comments are only available on community announcement posts",
        );
        return;
    }
    let parent_id = match whatsapp_rust::MessageId::new(parent_message_id.as_str()) {
        Ok(id) => id,
        Err(error) => {
            tracing::warn!(error = %error, "could not parse comment parent message id");
            core.error(
                Some(chat),
                errors::friendly_action_error("Couldn't comment. Try again.", &error.to_string()),
            );
            return;
        }
    };
    let sender = if parent.outgoing {
        None
    } else {
        jid::parse(&core.wire_sender(&parent))
    };
    let parent_ref = match MessageRef::new(&chat_jid, parent_id, sender.as_ref(), parent.outgoing) {
        Ok(parent_ref) => parent_ref,
        Err(error) => {
            tracing::warn!(error = %error, "could not build comment reference");
            core.error(
                Some(chat),
                errors::friendly_action_error("Couldn't comment. Try again.", &error.to_string()),
            );
            return;
        }
    };
    let ephemeral = core
        .get_chat(&chat)
        .map_or(0, |summary| summary.ephemeral_expiration);
    let comments = client.comments();
    let sent = if ephemeral > 0 {
        comments
            .send_message(&parent_ref, build_comment_message(&text, ephemeral))
            .await
    } else {
        comments.send_text(&parent_ref, &text).await
    };
    match sent {
        Ok(result) => {
            let current = core.effective_now();
            let comment = CommentItem {
                id: MessageId::new(result.message_id.as_str()),
                chat_id: chat.clone(),
                parent_message_id: parent_message_id.clone(),
                sender_id: UserId::new(core.own().id()),
                sender_name: "You".to_owned(),
                outgoing: true,
                timestamp: current,
                text,
                ephemeral_expiration: ephemeral,
                ephemeral_start: if ephemeral > 0 { current } else { 0 },
            };
            core.upsert_comment(comment);
            if ephemeral > 0 {
                core.wake_expiry();
            }
            load_message_comments(&core, chat.clone(), parent_message_id);
            load_comment_counts(&core, chat);
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not send comment");
            let detail = error.to_string();
            let lower = detail.to_ascii_lowercase();
            let message = if lower.contains("messagesecret") || lower.contains("message secret") {
                "This post can't be commented on because its key is missing".to_owned()
            } else {
                errors::friendly_action_error("Couldn't comment. Try again.", &detail)
            };
            core.error(Some(chat), message);
        }
    }
}
