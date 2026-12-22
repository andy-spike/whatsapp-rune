use super::*;

pub async fn deliver(core: Arc<Core>, client: Option<Arc<Client>>, delivery: Delivery) {
    deliver_with(core, delivery, move |chat, id, message, ephemeral| async move {
        send(client.as_deref(), &chat, &id, message, ephemeral).await
    })
    .await;
}

pub async fn deliver_with<F, Fut>(core: Arc<Core>, delivery: Delivery, sender: F)
where
    F: FnOnce(ChatId, MessageId, wa::Message, u32) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let Delivery { chat, id, message } = delivery;
    let chat = core.resolve_merged(&chat);
    let phase = DeliveryPhase::Queued;
    if core.checked(core.store.get_message(&chat, &id)) == Some(None) {
        core.finish_interactive_response(&id, false);
        let (_, effects) = step_delivery(phase, DeliveryEvent::MessageMissing);
        apply_delivery_effects(&core, &chat, &id, effects);
        return;
    }
    let (phase, _) = step_delivery(phase, DeliveryEvent::BeginSend);
    let ephemeral_expiration = core
        .get_chat(&chat)
        .map_or(0, |summary| summary.ephemeral_expiration);
    let result = sender(chat.clone(), id.clone(), message, ephemeral_expiration).await;
    let chat = core.resolve_merged(&chat);
    core.finish_interactive_response(&id, result.is_ok());
    let event = match result {
        Ok(()) => DeliveryEvent::SendSucceeded,
        Err(error) => DeliveryEvent::SendFailed { error },
    };
    let (_, effects) = step_delivery(phase, event);
    apply_delivery_effects(&core, &chat, &id, effects);
}

fn apply_delivery_effects(
    core: &Core,
    chat: &ChatId,
    id: &MessageId,
    effects: Vec<DeliveryEffect>,
) {
    for effect in effects {
        match effect {
            DeliveryEffect::ClearSending => {
                lock(&core.sending).remove(id.as_str());
            }
            DeliveryEffect::MarkSent => {
                if core
                    .get_message(chat, id)
                    .is_some_and(|m| m.receipt == ReceiptState::Pending)
                {
                    core.receipts(chat, std::slice::from_ref(id), ReceiptState::Sent);
                }
            }
            DeliveryEffect::Fail { error } => fail(core, chat, id, &error),
        }
    }
}
pub fn fail(core: &Core, chat: &ChatId, id: &MessageId, error: &str) {
    tracing::warn!(error = %error, chat = %chat, message_id = %id, "message send failed");
    lock(&core.sending).remove(id.as_str());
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
pub async fn send(
    client: Option<&Client>,
    chat: &ChatId,
    id: &MessageId,
    message: wa::Message,
    ephemeral_expiration: u32,
) -> Result<(), String> {
    let client = client.ok_or(NOT_CONNECTED)?;
    let to = jid_of(chat.as_str())?;
    let id = whatsapp_rust::MessageId::new(id.as_str()).map_err(|e| e.to_string())?;
    let options = send_options(id, ephemeral_expiration);
    let request = SendRequest::new(&to, message).with_options(options);
    tokio::time::timeout(SEND_TIMEOUT, client.send(request))
        .await
        .map_err(|_| "timed out".to_owned())?
        .map(drop)
        .map_err(|e| e.to_string())
}
