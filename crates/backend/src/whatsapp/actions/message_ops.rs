use super::*;
use crate::whatsapp::core::ActionAckState;

pub(crate) fn commit_confirmed_action(core: &Core, action: PendingAction) {
    match action {
        PendingAction::Edit { chat, id, new_body, new_mentions, new_raw, edited_at } => {
            let (chat, updated) = {
                let _guard = lock(&core.writes);
                let chat = core.resolve_merged(&chat);
                let updated = core.checked(core.store.update_body_and_mentions_at(&chat, &id, &new_body, &new_mentions, edited_at)) == Some(true);
                if updated {
                    let _ = core.checked(core.store.set_raw_message(&chat, &id, &new_raw));
                }
                (chat, updated)
            };
            if updated {
                core.emit_message_and_preview(&chat, &id);
            }
        }
        PendingAction::Revoke { chat, id } => {
            let (chat, updated, scrubbed, redacted_quotes) = {
                let _guard = lock(&core.writes);
                let chat = core.resolve_merged(&chat);
                let updated = core.checked(core.store.mark_deleted(&chat, &id)) == Some(true);
                let (scrubbed, redacted_quotes) = core
                    .checked(core.store.scrub_deleted_message_collecting_quotes(&chat, &id))
                    .unwrap_or((false, Vec::new()));
                let _ = core.checked(core.store.delete_offline_send_for_message(&chat, &id));
                (chat, updated, scrubbed, redacted_quotes)
            };
            if scrubbed {
                super::retry_pending_file_deletes(core);
            }
            if updated || scrubbed {
                core.emit_message_and_preview(&chat, &id);
            }
            for (q_chat, q_id) in redacted_quotes {
                core.emit_message(&q_chat, &q_id);
            }
        }
        PendingAction::React { chat, id, reaction } => {
            let (chat, updated) = {
                let _guard = lock(&core.writes);
                let chat = core.resolve_merged(&chat);
                let updated = core.checked(core.store.set_reaction_at(
                    &chat,
                    &id,
                    &reaction,
                    core.effective_now(),
                )) == Some(true);
                (chat, updated)
            };
            if updated {
                core.emit_message(&chat, &id);
            }
        }
        PendingAction::PinChange { .. } => {}
        PendingAction::Keep { chat, target, target_kept, .. } if !target_kept => {
            let (chat, changed, visible) = {
                let _guard = lock(&core.writes);
                let chat = core.resolve_merged(&chat);
                let changed = core.checked(core.store.set_message_kept(&chat, &target, false)) == Some(true);
                let visible = core.get_message(&chat, &target).is_some();
                (chat, changed, visible)
            };
            if changed {
                if visible {
                    core.emit_message(&chat, &target);
                } else {
                    core.emit(BackendEvent::MessageRemoved { chat, message_id: target });
                }
            }
            core.wake_expiry();
        }
        PendingAction::Keep { .. } => {}
    }
}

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
    apply_react_result(
        &core,
        &chat,
        &id,
        res.message_id.to_string(),
        emoji,
        own_sender,
    );
}

pub(crate) fn apply_react_result(
    core: &Core,
    chat: &ChatId,
    id: &MessageId,
    stanza_id: String,
    emoji: String,
    own_sender: UserId,
) {
    let (rejected, confirmed) = {
        let _guard = lock(&core.writes);
        let chat = core.resolve_merged(chat);
        let action = PendingAction::React {
            chat: chat.clone(),
            id: id.clone(),
            reaction: Reaction {
                emoji,
                sender_id: own_sender,
                sender_name: Some("You".to_owned()),
            },
        };
        match core.take_ack_or_nack_or_register(stanza_id, action.clone()) {
            ActionAckState::Nacked(code) => (Some((chat, code)), None),
            ActionAckState::Pending => (None, None),
            ActionAckState::Acked => (None, Some(action)),
        }
    };
    if let Some((chat, code)) = rejected {
        tracing::warn!(code = %code, "reaction rejected by server");
        return core.error(
            Some(chat),
            errors::friendly_action_error("Couldn't react. Try again.", &format!("code={code}")),
        );
    }
    if let Some(action) = confirmed {
        commit_confirmed_action(core, action);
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

fn apply_context_mentions(context_info: &mut MessageField<wa::ContextInfo>, wires: &[String]) {
    if let Some(context) = context_info.as_option_mut() {
        context.mentioned_jid = wires.to_vec();
    } else if !wires.is_empty() {
        let mut context = wa::ContextInfo::default();
        context.mentioned_jid = wires.to_vec();
        *context_info = MessageField::some(context);
    }
}

#[cfg(test)]
pub(crate) fn edited_message_content(kind: &MessageKind, raw: Option<wa::Message>, text: &str) -> Option<wa::Message> {
    edited_message_content_with_mentions(kind, raw, text, &[])
}

pub(crate) fn edited_message_content_with_mentions(
    kind: &MessageKind,
    raw: Option<wa::Message>,
    text: &str,
    mentions: &[Mention],
) -> Option<wa::Message> {
    let wires: Vec<String> = mentions.iter().filter_map(|m| m.wire.clone()).collect();
    match kind {
        MessageKind::Text(_) if wires.is_empty() => Some(wa::Message::text(text)),
        MessageKind::Text(_) => {
            let mut context = wa::ContextInfo::default();
            context.mentioned_jid = wires;
            Some(wa::Message::text_with_context(text, context))
        }
        MessageKind::Image { .. } | MessageKind::Video { .. } => {
            let mut message = raw.and_then(|raw| raw.media_with_caption(text))?;
            if let Some(image) = message.image_message.as_option_mut() {
                apply_context_mentions(&mut image.context_info, &wires);
            } else if let Some(video) = message.video_message.as_option_mut() {
                apply_context_mentions(&mut video.context_info, &wires);
            }
            Some(message)
        }
        MessageKind::Document { .. } => {
            let mut document = raw?.get_base_message().document_message.as_option()?.clone();
            document.caption = Some(text.to_owned());
            apply_context_mentions(&mut document.context_info, &wires);
            let mut message = wa::Message::default();
            message.document_message = MessageField::some(document);
            Some(message)
        }
        _ => None,
    }
}

#[cfg(test)]
pub(crate) fn apply_edit_result(core: &Core, chat: &ChatId, id: &MessageId, stanza_id: String, text: &str, encoded_raw: &[u8]) {
    apply_edit_result_with_mentions(core, chat, id, stanza_id, text, Vec::new(), encoded_raw);
}

pub(crate) fn apply_edit_result_with_mentions(
    core: &Core,
    chat: &ChatId,
    id: &MessageId,
    stanza_id: String,
    text: &str,
    mentions: Vec<Mention>,
    encoded_raw: &[u8],
) {
    let (rejected, confirmed) = {
        let _guard = lock(&core.writes);
        let chat = core.resolve_merged(chat);
        let action = PendingAction::Edit {
            chat: chat.clone(),
            id: id.clone(),
            new_body: text.to_owned(),
            new_mentions: mentions,
            new_raw: encoded_raw.to_vec(),
            edited_at: core.effective_now(),
        };
        match core.take_ack_or_nack_or_register(stanza_id, action.clone()) {
            ActionAckState::Nacked(code) => (Some((chat, code)), None),
            ActionAckState::Pending => (None, None),
            ActionAckState::Acked => (None, Some(action)),
        }
    };
    if let Some((chat, code)) = rejected {
        tracing::warn!(code = %code, "message edit rejected by server");
        return core.error(
            Some(chat),
            errors::friendly_action_error("Couldn't edit the message. Try again.", &format!("code={code}")),
        );
    }
    if let Some(action) = confirmed {
        commit_confirmed_action(core, action);
    }
}

#[cfg(test)]
pub async fn edit(core: Arc<Core>, client: Option<Arc<Client>>, chat: ChatId, id: MessageId, text: String) {
    edit_with_mentions(core, client, chat, id, text, Vec::new()).await;
}

pub async fn edit_with_mentions(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    text: String,
    mentions: Vec<Mention>,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core
        .get_message(&chat, &id)
        .filter(|m| m.outgoing && !m.deleted)
    else {
        return;
    };
    if message.view_once {
        return core.error(Some(chat), "View-once messages cannot be edited");
    }
    if message.timestamp > 0
        && core.effective_now().saturating_sub(message.timestamp) > EDIT_WINDOW_SECS
    {
        return core.error(Some(chat), "Messages can only be edited within 15 minutes");
    }
    if !matches!(
        message.kind,
        MessageKind::Text(_)
            | MessageKind::Image { .. }
            | MessageKind::Video { .. }
            | MessageKind::Document { .. }
    ) {
        return core.error(Some(chat), "This message cannot be edited");
    }
    let old_raw = core
        .checked(core.store.get_raw_message(&chat, &id))
        .flatten();
    let decoded_raw = old_raw
        .as_deref()
        .and_then(|bytes| whatsapp_rust::waproto::codec::message_decode(bytes).ok());
    let Some(content) =
        edited_message_content_with_mentions(&message.kind, decoded_raw, &text, &mentions)
    else {
        return core.error(Some(chat), "This message cannot be edited");
    };
    let encoded_raw = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&content);
    let Some(client) = client else {
        return offline(&core, &chat, "edit the message");
    };
    let is_announcement = core
        .get_group(&chat)
        .is_some_and(|group| group.is_announcement_group);
    let stored_secret = if jid::parse(chat.as_str()).is_some_and(|j| j.is_group()) {
        core.checked(core.store.get_message_secret(&chat, &id))
            .flatten()
            .and_then(|bytes| whatsapp_rust::MessageSecret::try_from(bytes).ok())
    } else {
        None
    };
    let creator = stored_secret
        .as_ref()
        .and_then(|_| message_creator_jid(&core, &message).ok());
    let sent = async {
        let target = Target::of(&core, &message)?;
        if is_announcement
            && let (Some(creator), Some(secret)) = (creator.as_ref(), stored_secret.as_ref())
        {
            return client
                .edit_message(
                    EditRequest::new(target.as_ref()?, content).with_secret(creator, secret),
                )
                .await
                .map_err(|e| e.to_string());
        }
        let fallback_content =
            (target.chat.is_group() && creator.is_some() && stored_secret.is_some())
                .then(|| content.clone());
        match client
            .edit_message(EditRequest::new(target.as_ref()?, content))
            .await
        {
            Ok(res) => Ok(res),
            Err(err)
                if err.to_string().contains("with_secret")
                    && let (Some(fallback), Some(creator), Some(secret)) =
                        (fallback_content, creator.as_ref(), stored_secret.as_ref()) =>
            {
                client
                    .edit_message(
                        EditRequest::new(target.as_ref()?, fallback).with_secret(creator, secret),
                    )
                    .await
                    .map_err(|e| e.to_string())
            }
            Err(err) => Err(err.to_string()),
        }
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
    apply_edit_result_with_mentions(
        &core,
        &chat,
        &id,
        res.message_id.to_string(),
        &text,
        mentions,
        &encoded_raw,
    );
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
    let in_flight = lock(&core.sending).contains_key(id.as_str());
    let queued_state = message.as_ref().and_then(|_| {
        core.checked(core.store.queued_offline_send_state(&chat, &id))
            .flatten()
    });
    let unsent = message.as_ref().is_some_and(|m| {
        if for_everyone {
            queued_state == Some(false) && !in_flight
        } else {
            (queued_state.is_some() && !in_flight)
                || (m.outgoing
                    && match m.receipt {
                        ReceiptState::Failed => true,
                        ReceiptState::Pending => !in_flight,
                        _ => false,
                    })
        }
    });
    let delete_for_me_kind = message
        .as_ref()
        .filter(|_| !unsent && !for_everyone)
        .map(|msg| crate::storage::OfflineActionKind::DeleteMessageForMe {
            message_id: id.clone(),
            timestamp: msg.timestamp,
            from_me: msg.outgoing,
            wire_sender: (!msg.outgoing).then(|| core.wire_sender(msg)),
        });
    if message.is_some() && (unsent || !for_everyone) {
        let _ = core.checked(core.store.delete_offline_send_for_message(&chat, &id));
        super::remove_message_locally(&core, &chat, &id);
    }
    let persisted = delete_for_me_kind
        .as_ref()
        .map(|kind| persist_claimed_offline_action(&core, &chat, kind, None));
    async move {
        if let Some(message) = message.filter(|_| !unsent) {
            if for_everyone {
                delete_remote(core, client, chat, id, message, true).await;
            } else {
                let (queue_id, claim) = persisted.unwrap_or((None, None));
                delete_remote_for_me(core, client, chat, message, queue_id, claim).await;
            }
        }
    }
}

pub(crate) fn apply_revoke_result(
    core: &Core,
    chat: &ChatId,
    id: &MessageId,
    stanza_id: String,
) {
    let (rejected, confirmed) = {
        let _guard = lock(&core.writes);
        let chat = core.resolve_merged(chat);
        let action = PendingAction::Revoke {
            chat: chat.clone(),
            id: id.clone(),
        };
        match core.take_ack_or_nack_or_register(stanza_id, action.clone()) {
            ActionAckState::Nacked(code) => (Some((chat, code)), None),
            ActionAckState::Pending => (None, None),
            ActionAckState::Acked => (None, Some(action)),
        }
    };
    if let Some((chat, code)) = rejected {
        tracing::warn!(code = %code, "message delete rejected by server");
        return core.error(
            Some(chat),
            errors::friendly_action_error(
                "Couldn't delete the message for everyone. Try again.",
                &format!("code={code}"),
            ),
        );
    }
    if let Some(action) = confirmed {
        commit_confirmed_action(core, action);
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
        && core.effective_now().saturating_sub(message.timestamp) > REVOKE_WINDOW_SECS
    {
        return core.error(
            Some(chat),
            "Messages can only be deleted for everyone within 2 days and 12 hours",
        );
    }
    if for_everyone {
        let cancelled_locally = {
            let _guard = lock(&core.writes);
            let fresh_chat = core.resolve_merged(&chat);
            let handed = core
                .checked(core.store.queued_offline_send_state(&fresh_chat, &id))
                .flatten()
                == Some(true);
            let uploading = core.is_uploading(id.as_str());
            let in_flight = lock(&core.sending).contains_key(id.as_str());
            let fresh_pending = core
                .get_message(&fresh_chat, &id)
                .is_some_and(|m| m.outgoing && !m.deleted && m.receipt == ReceiptState::Pending);
            if !handed && (uploading || (!in_flight && fresh_pending)) {
                let updated =
                    core.checked(core.store.mark_deleted(&fresh_chat, &id)) == Some(true);
                let (scrubbed, redacted_quotes) = core
                    .checked(
                        core.store
                            .scrub_deleted_message_collecting_quotes(&fresh_chat, &id),
                    )
                    .unwrap_or((false, Vec::new()));
                let _ = core.checked(
                    core.store
                        .delete_offline_send_for_message(&fresh_chat, &id),
                );
                lock(&core.sending).remove(id.as_str());
                Some((fresh_chat, updated, scrubbed, redacted_quotes))
            } else {
                None
            }
        };
        if let Some((fresh_chat, updated, scrubbed, redacted_quotes)) = cancelled_locally {
            if scrubbed {
                super::retry_pending_file_deletes(&core);
            }
            if updated || scrubbed {
                core.emit_message_and_preview(&fresh_chat, &id);
            }
            for (q_chat, q_id) in redacted_quotes {
                core.emit_message(&q_chat, &q_id);
            }
            return;
        }
        let Some(client) = client else {
            return offline(&core, &chat, "delete the message");
        };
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
        apply_revoke_result(&core, &chat, &id, res.message_id.to_string());
    } else {
        let wire_sender = (!message.outgoing).then(|| core.wire_sender(&message));
        let kind = crate::storage::OfflineActionKind::DeleteMessageForMe {
            message_id: id,
            timestamp: message.timestamp,
            from_me: message.outgoing,
            wire_sender,
        };
        let (queue_id, claim) = persist_claimed_offline_action(&core, &chat, &kind, None);
        delete_remote_for_me(core, client, chat, message, queue_id, claim).await;
    }
}

async fn delete_remote_for_me(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    message: MessageItem,
    queue_id: Option<i64>,
    claim: Option<crate::whatsapp::core::OfflineClaimGuard>,
) {
    let chat = core.resolve_merged(&chat);
    let toast = "Deleted locally — will sync when connected";
    let Some(client) = client.filter(|c| c.is_socket_connected()) else {
        if queue_id.is_some() {
            core.emit(BackendEvent::Toast {
                message: toast.to_owned(),
                is_error: false,
            });
        } else {
            offline(&core, &chat, "delete the message");
        }
        return;
    };
    let result = async {
        let target = Target::of(&core, &message)?;
        let target = target.as_ref()?;
        client
            .chat_actions()
            .delete_message_for_me(&target, true, Some(message.timestamp))
            .await
            .map_err(|e| e.to_string())
    }
    .await;
    let chat = core.resolve_merged(&chat);
    finish_claimed_offline_action(
        &core,
        &chat,
        queue_id,
        result,
        toast,
        "Couldn't delete the message. Try again.",
    );
    drop(claim);
}

pub fn set_starred(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    starred: bool,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    let original = core
        .get_message(&chat, &id)
        .filter(|m| !starred || !m.view_once);
    let previous = original.as_ref().map(|m| m.starred);
    let changed = original
        .as_ref()
        .is_some_and(|_| core.checked(core.store.set_starred(&chat, &id, starred)) == Some(true));
    let message = original.filter(|_| changed);
    let persisted = message.as_ref().map(|msg| {
        core.emit_message(&chat, &id);
        let wire_sender = (!msg.outgoing).then(|| core.wire_sender(msg));
        let kind = crate::storage::OfflineActionKind::SetStarred {
            message_id: id.clone(),
            starred,
            from_me: msg.outgoing,
            wire_sender,
        };
        persist_claimed_offline_action(&core, &chat, &kind, None)
    });
    async move {
        let (Some(message), Some(previous)) = (message, previous) else {
            return;
        };
        let (queue_id, claim) = persisted.unwrap_or((None, None));
        let toast = "Saved locally — will sync when connected";
        let rollback = |core: &Core| {
            let chat = core.resolve_merged(&chat);
            if core.checked(core.store.set_starred(&chat, &id, previous)) == Some(true) {
                core.emit_message(&chat, &id);
            }
        };
        let Some(client) = client.filter(|c| c.is_socket_connected()) else {
            if queue_id.is_some() {
                core.emit(BackendEvent::Toast {
                    message: toast.to_owned(),
                    is_error: false,
                });
            } else {
                rollback(&core);
                offline(&core, &chat, "sync the star");
            }
            return;
        };
        let result = async {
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
        .await;
        let chat = core.resolve_merged(&chat);
        match result {
            Ok(()) => {
                if let Some(qid) = queue_id {
                    let _ = core.checked(core.store.delete_offline_action(qid));
                }
            }
            Err(error) => {
                if is_transient_offline_error(&error) && queue_id.is_some() {
                    core.emit(BackendEvent::Toast {
                        message: toast.to_owned(),
                        is_error: false,
                    });
                    return;
                }
                if let Some(qid) = queue_id {
                    let _ = core.checked(core.store.delete_offline_action(qid));
                }
                rollback(&core);
                tracing::warn!(error = %error, "remote action failed");
                core.error(
                    Some(chat),
                    errors::friendly_action_error("Couldn't sync the star. Try again.", &error),
                );
            }
        }
        drop(claim);
    }
}
