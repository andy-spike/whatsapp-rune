use super::*;

pub async fn react(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    emoji: String,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core.get_message(&chat, &id) else {
        return;
    };
    let Some(client) = client else {
        return offline(&core, &chat, "react");
    };
    let own_sender = UserId::new(core.own().id());
    let previous = message
        .reactions
        .iter()
        .find(|r| r.sender_id == own_sender)
        .cloned();
    let sent = async {
        let target = Target::of(&core, &message)?;
        client
            .send_reaction(&target.as_ref()?, &emoji)
            .await
            .map_err(|e| e.to_string())
    }
    .await;
    let chat = core.resolve_merged(&chat);
    let res = match sent {
        Ok(res) => res,
        Err(error) => {
            tracing::warn!(error = %error, "could not react");
            return core.error(
                Some(chat),
                errors::friendly_action_error("Couldn't react. Try again.", &error),
            );
        }
    };
    if let Some(code) = core.take_nack_or_register(
        res.message_id.to_string(),
        PendingAction::React {
            chat: chat.clone(),
            id: id.clone(),
            previous,
            own_sender: own_sender.clone(),
        },
    ) {
        tracing::warn!(code = %code, "reaction rejected by server");
        return core.error(
            Some(chat),
            errors::friendly_action_error("Couldn't react. Try again.", &format!("code={code}")),
        );
    }
    let reaction = Reaction {
        emoji,
        sender_id: own_sender,
        sender_name: Some("You".to_owned()),
    };
    if core.checked(core.store.set_reaction(&chat, &id, &reaction)) == Some(true) {
        core.emit_message(&chat, &id);
    }
}

pub fn placeholder_message_info(
    core: &Core,
    chat: &ChatId,
    message: &MessageItem,
) -> Result<MessageInfo, String> {
    let chat_jid = jid_of(chat.as_str())?;
    let is_group = chat_jid.is_group();
    let sender_jid = if message.outgoing {
        let own = core.own();
        own.pn
            .as_deref()
            .or(own.lid.as_deref())
            .and_then(jid::parse)
            .or_else(|| jid::parse(message.sender_id.as_str()))
            .unwrap_or_else(|| chat_jid.clone())
    } else {
        jid::parse(&core.wire_sender(message))
            .or_else(|| jid::parse(message.sender_id.as_str()))
            .unwrap_or_else(|| chat_jid.clone())
    };
    Ok(MessageInfo {
        source: MessageSource {
            chat: chat_jid,
            sender: sender_jid,
            is_from_me: message.outgoing,
            is_group,
            ..MessageSource::default()
        },
        id: message.id.as_str().to_owned().into(),
        push_name: message.sender_name.clone().into(),
        timestamp: whatsapp_rust::time::from_secs_or_now(message.timestamp),
        ..MessageInfo::default()
    })
}

pub async fn retry_placeholder(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core
        .get_message(&chat, &id)
        .filter(|m| m.kind == MessageKind::Unavailable && !m.view_once)
    else {
        return;
    };
    let Some(client) = client else {
        return offline(&core, &chat, "request this message again");
    };
    if !client.is_socket_connected() {
        return offline(&core, &chat, "request this message again");
    }
    let info = match placeholder_message_info(&core, &chat, &message) {
        Ok(info) => Arc::new(info),
        Err(error) => {
            tracing::warn!(error = %error, "could not build placeholder request info");
            return core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't request this message again. Try again.",
                    &error,
                ),
            );
        }
    };
    if let Err(error) = client.retry_pdo_placeholder_resend_request(&info).await {
        tracing::warn!(error = %error, "could not request placeholder message again");
        core.error(
            Some(chat),
            errors::friendly_action_error(
                "Couldn't request this message again. Try again.",
                &error.to_string(),
            ),
        );
    }
}

pub async fn edit(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    text: String,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core
        .get_message(&chat, &id)
        .filter(|m| m.outgoing && !m.deleted)
    else {
        return;
    };
    if message.timestamp > 0 && now().saturating_sub(message.timestamp) > EDIT_WINDOW_SECS {
        return core.error(Some(chat), "Messages can only be edited within 15 minutes");
    }
    let old_body = match &message.kind {
        MessageKind::Text(body) => body.clone(),
        MessageKind::Image { caption, .. } | MessageKind::Video { caption, .. } => {
            caption.clone().unwrap_or_default()
        }
        _ => return core.error(Some(chat), "This message cannot be edited"),
    };
    let old_raw = core
        .checked(core.store.get_raw_message(&chat, &id))
        .flatten();
    let content = match &message.kind {
        MessageKind::Text(_) => Some(wa::Message::text(text.as_str())),
        MessageKind::Image { .. } | MessageKind::Video { .. } => {
            raw_message(&core, &chat, &id).and_then(|raw| raw.media_with_caption(&text))
        }
        _ => None,
    };
    let Some(content) = content else {
        return core.error(Some(chat), "This message cannot be edited");
    };
    let encoded_raw = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&content);
    let Some(client) = client else {
        return offline(&core, &chat, "edit the message");
    };
    let sent = async {
        let target = Target::of(&core, &message)?;
        client
            .edit_message(EditRequest::new(target.as_ref()?, content))
            .await
            .map_err(|e| e.to_string())
    }
    .await;
    let chat = core.resolve_merged(&chat);
    let res = match sent {
        Ok(res) => res,
        Err(error) => {
            tracing::warn!(error = %error, "could not edit the message");
            return core.error(
                Some(chat),
                errors::friendly_action_error("Couldn't edit the message. Try again.", &error),
            );
        }
    };
    if let Some(code) = core.take_nack_or_register(
        res.message_id.to_string(),
        PendingAction::Edit {
            chat: chat.clone(),
            id: id.clone(),
            old_body,
            old_raw,
        },
    ) {
        tracing::warn!(code = %code, "message edit rejected by server");
        return core.error(
            Some(chat),
            errors::friendly_action_error(
                "Couldn't edit the message. Try again.",
                &format!("code={code}"),
            ),
        );
    }
    if core.checked(core.store.update_body(&chat, &id, &text)) == Some(true) {
        let _ = core.checked(core.store.set_raw_message(&chat, &id, &encoded_raw));
        core.emit_message_and_preview(&chat, &id);
    }
}

pub fn delete_message(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    for_everyone: bool,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    let message = core.get_message(&chat, &id);
    let unsent = message.as_ref().is_some_and(|m| {
        m.outgoing
            && match m.receipt {
                ReceiptState::Failed => true,
                ReceiptState::Pending => !lock(&core.sending).contains_key(id.as_str()),
                _ => false,
            }
    });
    if message.is_some() && (unsent || !for_everyone) {
        super::ingest::remove_message(&core, &chat, &id);
    }
    async move {
        if let Some(message) = message.filter(|_| !unsent) {
            delete_remote(core, client, chat, id, message, for_everyone).await;
        }
    }
}

pub async fn delete_remote(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    message: MessageItem,
    for_everyone: bool,
) {
    let chat = core.resolve_merged(&chat);
    if for_everyone
        && message.outgoing
        && message.timestamp > 0
        && now().saturating_sub(message.timestamp) > REVOKE_WINDOW_SECS
    {
        return core.error(
            Some(chat),
            "Messages can only be deleted for everyone within 2 days and 12 hours",
        );
    }
    let Some(client) = client else {
        return offline(&core, &chat, "delete the message");
    };
    if for_everyone {
        let sent = async {
            let target = Target::of(&core, &message)?;
            let target = target.as_ref()?;
            client
                .revoke_message(&target)
                .await
                .map_err(|e| e.to_string())
        }
        .await;
        let chat = core.resolve_merged(&chat);
        let res = match sent {
            Ok(res) => res,
            Err(error) => {
                tracing::warn!(error = %error, "could not delete the message");
                return core.error(
                    Some(chat),
                    errors::friendly_action_error("Couldn't delete the message. Try again.", &error),
                );
            }
        };
        if let Some(code) = core.take_nack_or_register(
            res.message_id.to_string(),
            PendingAction::Revoke {
                chat: chat.clone(),
                id: id.clone(),
                old_item: Box::new(message),
            },
        ) {
            tracing::warn!(code = %code, "message delete rejected by server");
            return core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't delete the message for everyone. Try again.",
                    &format!("code={code}"),
                ),
            );
        }
        if core.checked(core.store.mark_deleted(&chat, &id)) == Some(true) {
            core.emit_message_and_preview(&chat, &id);
        }
    } else {
        run_remote(&core, Some(client), &chat, "delete the message", |client| {
            let core = core.clone();
            let message = message.clone();
            async move {
                let target = Target::of(&core, &message)?;
                let target = target.as_ref()?;
                client
                    .chat_actions()
                    .delete_message_for_me(&target, true, Some(message.timestamp))
                    .await
                    .map_err(|e| e.to_string())
            }
        })
        .await;
    }
}

pub fn set_starred(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    starred: bool,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    let message = core
        .get_message(&chat, &id)
        .filter(|_| core.checked(core.store.set_starred(&chat, &id, starred)) == Some(true));
    if message.is_some() {
        core.emit_message(&chat, &id);
    }
    async move {
        let Some(message) = message else {
            return;
        };
        run_remote(&core, client, &chat, "sync the star", |client| {
            let core = core.clone();
            async move {
                let target = Target::of(&core, &message)?;
                let target = target.as_ref()?;
                let actions = client.chat_actions();
                if starred {
                    actions.star_message(&target).await
                } else {
                    actions.unstar_message(&target).await
                }
                .map_err(|e| e.to_string())
            }
        })
        .await;
    }
}
