use super::*;

pub async fn deliver(core: Arc<Core>, client: Option<Arc<Client>>, delivery: Delivery) {
    let retry_client = client.clone();
    let retry_core = core.clone();
    let phase = deliver_with(core, delivery, move |chat, id, message, ephemeral| async move {
        send(client.as_deref(), &chat, &id, message, ephemeral).await
    })
    .await;
    if phase == DeliveryPhase::QueuedOffline
        && retry_client.is_some_and(|c| c.is_logged_in())
    {
        retry_core.schedule_offline_flush();
    }
}

pub async fn deliver_with<F, Fut>(core: Arc<Core>, delivery: Delivery, sender: F) -> DeliveryPhase
where
    F: FnOnce(ChatId, MessageId, wa::Message, u32) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let epoch = core.wipe_epoch();
    let Delivery {
        chat,
        id,
        message,
        mode,
    } = delivery;
    let chat = core.resolve_merged(&chat);
    let phase = DeliveryPhase::Queued;
    let (msg_sendable, already_handed) = {
        let _guard = lock(&core.writes);
        let msg_sendable = matches!(
            core.checked(core.store.get_message(&chat, &id)),
            Some(Some(msg)) if !msg.deleted && msg.receipt == ReceiptState::Pending
        );
        let handed = core
            .checked(core.store.queued_offline_send_state(&chat, &id))
            .flatten()
            == Some(true);
        (msg_sendable, handed)
    };
    if !msg_sendable {
        core.finish_interactive_response(&id, false);
        let (phase, effects) = step_delivery(phase, DeliveryEvent::MessageMissing);
        apply_delivery_effects(&core, &chat, &id, effects, false);
        return phase;
    }
    if already_handed && mode == DeliveryMode::Initial {
        return DeliveryPhase::AwaitingAck;
    }
    let (phase, _) = step_delivery(phase, DeliveryEvent::BeginSend);
    let ephemeral_expiration = core
        .get_chat(&chat)
        .map_or(0, |summary| summary.ephemeral_expiration);
    let ephemeral_changed = {
        let _guard = lock(&core.writes);
        core.get_message(&chat, &id)
            .is_some_and(|msg| msg.ephemeral_expiration != ephemeral_expiration)
            && core.checked(core.store.set_message_ephemeral_expiration(
                &chat,
                &id,
                ephemeral_expiration,
            )) == Some(true)
    };
    if ephemeral_changed {
        core.emit_message(&chat, &id);
    }
    let result = sender(chat.clone(), id.clone(), message, ephemeral_expiration).await;
    if core.is_fenced(epoch) {
        lock(&core.sending).remove(id.as_str());
        return DeliveryPhase::Failed {
            error: NOT_CONNECTED.to_owned(),
        };
    }
    let chat = core.resolve_merged(&chat);
    let (event, handed_to_socket) = match result {
        Ok(()) => (DeliveryEvent::SendSucceeded, true),
        Err(error) => {
            let can_queue = crate::whatsapp::actions::is_transient_offline_error(&error)
                && core
                    .checked(core.store.get_raw_message(&chat, &id))
                    .flatten()
                    .is_some();
            if can_queue {
                let handed = already_handed || error.to_ascii_lowercase().contains("timed out");
                (DeliveryEvent::SendDeferredOffline, handed)
            } else {
                (DeliveryEvent::SendFailed { error }, false)
            }
        }
    };
    match &event {
        DeliveryEvent::SendSucceeded => core.finish_interactive_response(&id, true),
        DeliveryEvent::SendFailed { .. } => core.finish_interactive_response(&id, false),
        DeliveryEvent::SendDeferredOffline
        | DeliveryEvent::MessageMissing
        | DeliveryEvent::BeginSend => {}
    }
    let (phase, effects) = step_delivery(phase, event);
    apply_delivery_effects(&core, &chat, &id, effects, handed_to_socket);
    phase
}

fn apply_delivery_effects(
    core: &Core,
    chat: &ChatId,
    id: &MessageId,
    effects: Vec<DeliveryEffect>,
    handed_to_socket: bool,
) {
    for effect in effects {
        match effect {
            DeliveryEffect::ClearSending => {
                lock(&core.sending).remove(id.as_str());
            }
            DeliveryEffect::AwaitServerAck => {
                let _guard = lock(&core.writes);
                let still_pending = core
                    .get_message(chat, id)
                    .is_some_and(|m| !m.deleted && m.receipt == ReceiptState::Pending);
                if still_pending {
                    lock(&core.sending).insert(id.0.clone(), chat.clone());
                    if core
                        .checked(core.store.get_raw_message(chat, id))
                        .flatten()
                        .is_some()
                    {
                        let kind = crate::storage::OfflineActionKind::SendMessage {
                            message_id: id.clone(),
                            handed_to_socket: true,
                        };
                        let _ = core.checked(core.store.enqueue_offline_action(chat, &kind, now()));
                    }
                } else {
                    lock(&core.sending).remove(id.as_str());
                }
            }
            DeliveryEffect::QueueOffline => {
                let kind = crate::storage::OfflineActionKind::SendMessage {
                    message_id: id.clone(),
                    handed_to_socket,
                };
                if core
                    .checked(core.store.enqueue_offline_action(chat, &kind, now()))
                    .is_some()
                {
                    core.emit(BackendEvent::Toast {
                        message: "Message queued — will send when connected".to_owned(),
                        is_error: false,
                    });
                } else {
                    fail(core, chat, id, NOT_CONNECTED);
                }
            }
            DeliveryEffect::Fail { error } => fail(core, chat, id, &error),
        }
    }
}
pub fn fail(core: &Core, chat: &ChatId, id: &MessageId, error: &str) {
    tracing::warn!(error = %crate::diagnostics::redact(error), "message send failed");
    core.finish_interactive_response(id, false);
    lock(&core.sending).remove(id.as_str());
    let _ = core.checked(core.store.delete_offline_send_for_message(chat, id));
    core.receipts(chat, std::slice::from_ref(id), ReceiptState::Failed);
    core.error(Some(chat.clone()), errors::friendly_send_error(error));
}
pub fn send_options(id: whatsapp_rust::MessageId, ephemeral_expiration: u32) -> SendOptions {
    let options = SendOptions::default().with_message_id(id);
    if ephemeral_expiration > 0 {
        options.with_ephemeral_expiration(ephemeral_expiration)
    } else {
        options
    }
}
pub(crate) fn apply_ephemeral_expiration_recursive(message: &mut wa::Message, expiration: u32) {
    if expiration == 0 {
        return;
    }
    apply_ephemeral_expiration_bounded(message, expiration, 0);
}

fn apply_ephemeral_expiration_bounded(message: &mut wa::Message, expiration: u32, depth: usize) {
    if depth >= 32 {
        return;
    }
    if message.set_ephemeral_expiration(expiration) {
        return;
    }
    macro_rules! try_wrapper {
        ($field:ident) => {
            if let Some(wrapper) = message.$field.as_option_mut()
                && let Some(inner) = wrapper.message.as_option_mut()
            {
                apply_ephemeral_expiration_bounded(inner, expiration, depth + 1);
                return;
            }
        };
    }
    try_wrapper!(associated_child_message);
    try_wrapper!(view_once_message);
    try_wrapper!(view_once_message_v2);
    try_wrapper!(view_once_message_v2_extension);
    try_wrapper!(document_with_caption_message);
    try_wrapper!(ephemeral_message);
    try_wrapper!(group_mentioned_message);
    try_wrapper!(edited_message);
    try_wrapper!(lottie_sticker_message);
}

pub async fn send(
    client: Option<&Client>,
    chat: &ChatId,
    id: &MessageId,
    mut message: wa::Message,
    ephemeral_expiration: u32,
) -> Result<(), String> {
    let client = client.ok_or(NOT_CONNECTED)?;
    let to = jid_of(chat.as_str())?;
    let id = whatsapp_rust::MessageId::new(id.as_str()).map_err(|e| e.to_string())?;
    apply_ephemeral_expiration_recursive(&mut message, ephemeral_expiration);
    let options = send_options(id, ephemeral_expiration);
    let request = SendRequest::new(&to, message).with_options(options);
    tokio::time::timeout(SEND_TIMEOUT, client.send(request))
        .await
        .map_err(|_| "timed out".to_owned())?
        .map(drop)
        .map_err(|e| e.to_string())
}
