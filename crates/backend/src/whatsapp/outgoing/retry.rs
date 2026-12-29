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
        ResendPhase::ResentRaw => raw.map(|message| Delivery {
            chat,
            id,
            message,
            mode: DeliveryMode::Retry,
        }),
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

#[cfg(unix)]
fn random_message_secret() -> std::io::Result<[u8; 32]> {
    use std::io::Read;
    let mut secret = [0u8; 32];
    let mut file = std::fs::File::open("/dev/urandom")?;
    file.read_exact(&mut secret)?;
    Ok(secret)
}

#[cfg(not(unix))]
fn random_message_secret() -> std::io::Result<[u8; 32]> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "OS CSPRNG unavailable",
    ))
}

fn clear_ephemeral_context(ctx: &mut wa::ContextInfo) {
    ctx.expiration = None;
    ctx.ephemeral_setting_timestamp = None;
    ctx.disappearing_mode = MessageField::none();
    ctx.ephemeral_shared_secret = None;
}

pub(crate) fn strip_ephemeral_context_info(message: &mut wa::Message) {
    strip_ephemeral_context_info_bounded(message, 0);
}

fn strip_ephemeral_context_info_bounded(message: &mut wa::Message, depth: usize) {
    if depth >= 32 {
        return;
    }
    macro_rules! clear_carrier {
        ($($field:ident),+ $(,)?) => {
            $(
                if let Some(body) = message.$field.as_option_mut()
                    && let Some(ctx) = body.context_info.as_option_mut()
                {
                    clear_ephemeral_context(ctx);
                }
            )+
        };
    }
    clear_carrier!(
        extended_text_message,
        image_message,
        video_message,
        ptv_message,
        audio_message,
        document_message,
        sticker_message,
        location_message,
        live_location_message,
        contact_message,
        contacts_array_message,
        buttons_message,
        buttons_response_message,
        list_message,
        list_response_message,
        template_message,
        template_button_reply_message,
        interactive_message,
        interactive_response_message,
        poll_creation_message,
        poll_creation_message_v2,
        poll_creation_message_v3,
        product_message,
        order_message,
        group_invite_message,
        event_message,
        sticker_pack_message,
        newsletter_admin_invite_message,
        poll_creation_message_v5,
        poll_creation_message_v6,
        call,
        request_phone_number_message,
        message_history_bundle,
        album_message,
        poll_result_snapshot_message,
        rich_response_message,
        message_history_notice,
        newsletter_follower_invite_message_v2,
        poll_result_snapshot_message_v3,
        event_invite_message,
        split_payment_message,
        music_message,
        instant_image_message,
        request_location_message,
        instant_video_message,
        payment_details_message,
    );
    macro_rules! recurse_wrapper {
        ($($wrapper:ident),+ $(,)?) => {
            $(
                if let Some(wrapper) = message.$wrapper.as_option_mut()
                    && let Some(inner) = wrapper.message.as_option_mut()
                {
                    strip_ephemeral_context_info_bounded(inner, depth + 1);
                }
            )+
        };
    }
    recurse_wrapper!(
        device_sent_message,
        ephemeral_message,
        view_once_message,
        view_once_message_v2,
        view_once_message_v2_extension,
        document_with_caption_message,
        group_mentioned_message,
        bot_invoke_message,
        associated_child_message,
        poll_creation_option_image_message,
        event_cover_image,
        group_status_message,
        group_status_message_v2,
        group_status_mention_message,
        status_add_yours,
        status_mention_message,
        question_message,
        question_reply_message,
        spoiler_message,
        lottie_sticker_message,
        audio_sticker_message,
        limit_sharing_message,
        newsletter_admin_profile_message,
        newsletter_admin_profile_message_v2,
        poll_creation_message_v4,
        bot_forwarded_message,
        edited_message,
    );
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
        let mut message = raw.get_base_message().prepare_for_forward();
        strip_ephemeral_context_info(&mut message);
        let kind = sanitize_forwarded_kind(original.kind.clone());
        let needs_secret = matches!(kind, MessageKind::Poll { .. } | MessageKind::Event { .. });
        for chat in to {
            let mut item = pending(core, chat, kind.clone(), None, None);
            item.forwarded = true;
            let (outgoing_message, secret) = if needs_secret {
                let secret = match random_message_secret() {
                    Ok(secret) => secret,
                    Err(error) => {
                        tracing::warn!(%error, "could not generate message secret for forward");
                        core.error(Some(from.clone()), "That message cannot be forwarded");
                        continue;
                    }
                };
                let mut msg = message.clone();
                msg.message_context_info
                    .get_or_insert_default()
                    .message_secret = Some(secret.to_vec());
                (msg, Some(secret))
            } else {
                (message.clone(), None)
            };
            if let Some(saved_chat) = record(core, &item, Some(&outgoing_message)) {
                if let Some(secret) = secret {
                    let _ = core.checked(core.store.set_message_secret(
                        &saved_chat,
                        &item.id,
                        &secret,
                    ));
                }
                deliveries.push(Delivery {
                    chat: saved_chat,
                    id: item.id,
                    message: outgoing_message,
                    mode: DeliveryMode::Initial,
                });
            }
        }
    }
    deliveries
}
