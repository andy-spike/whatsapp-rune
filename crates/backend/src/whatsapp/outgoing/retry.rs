use super::*;

pub async fn retry(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
) -> Option<Delivery> {
    let chat = core.resolve_merged(&chat);
    let item = core.get_message(&chat, &id)?;
    let in_flight = lock(&core.sending).contains_key(&id.0);
    let (phase, _) = step_resend(
        ResendPhase::Idle,
        ResendEvent::Inspect {
            outgoing: item.outgoing,
            receipt: item.receipt,
            in_flight,
        },
    );
    let raw = raw_message(&core, &chat, &id);
    let (phase, effects) = step_resend(
        phase,
        ResendEvent::Retry {
            raw_available: raw.is_some(),
        },
    );
    if effects.is_empty() {
        return None;
    }
    for effect in effects {
        match effect {
            ResendEffect::MarkPending => {
                core.checked(core.store.update_receipt(&chat, &id, ReceiptState::Pending))?;
            }
            ResendEffect::TrackSending => {
                lock(&core.sending).insert(id.0.clone(), chat.clone());
            }
            ResendEffect::NotifyPending => {
                core.emit(BackendEvent::ReceiptChanged {
                    chat: chat.clone(),
                    message_ids: vec![id.clone()],
                    receipt: ReceiptState::Pending,
                });
            }
            ResendEffect::RefreshPreview => core.refresh_preview(&chat),
        }
    }
    match phase {
        ResendPhase::ResentRaw => raw.map(|message| Delivery { chat, id, message }),
        ResendPhase::Reuploading => upload(&core, client, &item).await,
        _ => None,
    }
}
fn sanitize_forwarded_kind(mut kind: MessageKind) -> MessageKind {
    match &mut kind {
        MessageKind::Poll { votes, .. } => votes.clear(),
        MessageKind::Event { responses, .. } => responses.clear(),
        _ => {}
    }
    if let Some(media) = kind.media_mut() {
        media.status = if media.local_path.is_some() {
            MediaStatus::Ready
        } else {
            MediaStatus::NotDownloaded
        };
    }
    kind
}

pub fn forward(
    core: &Core,
    from: &ChatId,
    message_ids: &[MessageId],
    to: &[ChatId],
) -> Vec<Delivery> {
    let from = core.resolve_merged(from);
    let mut deliveries = Vec::new();
    for id in message_ids {
        let original = core.get_message(&from, id);
        let (Some(original), Some(raw)) = (original, raw_message(core, &from, id)) else {
            core.error(Some(from.clone()), "That message cannot be forwarded");
            continue;
        };
        if original.deleted {
            continue;
        }
        if original.view_once {
            core.error(
                Some(from.clone()),
                "View-once messages cannot be forwarded",
            );
            continue;
        }
        let message = raw.get_base_message().prepare_for_forward();
        let kind = sanitize_forwarded_kind(original.kind.clone());
        for chat in to {
            let mut item = pending(core, chat, kind.clone(), None, None);
            item.forwarded = true;
            if let Some(saved_chat) = record(core, &item, Some(&message)) {
                deliveries.push(Delivery {
                    chat: saved_chat,
                    id: item.id,
                    message: message.clone(),
                });
            }
        }
    }
    deliveries
}
