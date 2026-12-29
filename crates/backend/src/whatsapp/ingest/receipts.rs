use super::*;
use crate::whatsapp::errors;

pub fn server_ack(core: &Core, ack: &whatsapp_rust::types::events::ServerAck) {
    if ack.class.as_deref().is_some_and(|class| class != "message") {
        return;
    }
    if let Some(code) = &ack.error
        && let Some(action) = core.record_nack(&ack.id, code)
    {
        rollback_action(core, action, code);
        return;
    }
    if ack.error.is_none()
        && let Some(PendingAction::Revoke { chat, id, .. }) = core.record_ack(&ack.id)
    {
        let scrubbed = {
            let _guard = super::core::lock(&core.writes);
            let chat = core.resolve_merged(&chat);
            core.checked(core.store.scrub_deleted_message(&chat, &id)) == Some(true)
        };
        if scrubbed {
            actions::retry_pending_file_deletes(core);
        }
    }
    let fallback_chat = ack.from.as_ref().map(|from| chat_id(core, from));
    if let Some(code) = &ack.error {
        let chat = super::core::lock(&core.sending)
            .remove(&ack.id)
            .or(fallback_chat)
            .map(|c| core.resolve_merged(&c));
        if let Some(chat) = chat {
            let msg_id = MessageId::new(ack.id.as_str());
            let _ = core.checked(core.store.delete_offline_send_for_message(&chat, &msg_id));
            if core.checked(core.store.set_receipt_failed(&chat, &msg_id)) == Some(true) {
                tracing::warn!(code = %code, "message rejected by server");
                core.emit_message_and_preview(&chat, &msg_id);
                core.error(
                    Some(chat.clone()),
                    errors::friendly_send_error(&format!("code={code}")),
                );
            }
        }
        return;
    }
    let (chat, msg_id, ts_updated, receipt_updated, receipt_newest, view_once_scrubbed) = {
        let _guard = super::core::lock(&core.writes);
        let chat = super::core::lock(&core.sending)
            .remove(&ack.id)
            .or(fallback_chat)
            .map(|c| core.resolve_merged(&c));
        let Some(chat) = chat else {
            return;
        };
        let msg_id = MessageId::new(ack.id.as_str());
        let _ = core.checked(core.store.delete_offline_send_for_message(&chat, &msg_id));
        let ts_updated = ack.timestamp.map(|ts| ts.as_secs()).is_some_and(|secs| {
            secs > 0
                && core.checked(core.store.set_message_timestamp(&chat, &msg_id, secs))
                    == Some(true)
        });
        let mut receipt_updated = false;
        let mut receipt_newest = 0;
        let mut view_once_scrubbed = false;
        if let Some(message) = core.get_message(&chat, &msg_id) {
            if message.outgoing
                && message.receipt.advance(ReceiptState::Sent) != message.receipt
                && core
                    .checked(core.store.update_receipt(&chat, &msg_id, ReceiptState::Sent))
                    .is_some()
            {
                receipt_updated = true;
                receipt_newest = message.timestamp;
            }
            if message.outgoing && message.view_once {
                view_once_scrubbed =
                    core.checked(core.store.scrub_view_once_media(&chat, &msg_id)) == Some(true);
            }
        }
        (
            chat,
            msg_id,
            ts_updated,
            receipt_updated,
            receipt_newest,
            view_once_scrubbed,
        )
    };
    if view_once_scrubbed {
        actions::retry_pending_file_deletes(core);
        core.refresh_preview(&chat);
        core.emit_message(&chat, &msg_id);
    } else if ts_updated {
        core.emit_message_and_preview(&chat, &msg_id);
    }
    if receipt_updated {
        core.emit(BackendEvent::ReceiptChanged {
            chat: chat.clone(),
            message_ids: vec![msg_id],
            receipt: ReceiptState::Sent,
        });
        if !view_once_scrubbed
            && !ts_updated
            && receipt_newest >= core.get_chat(&chat).map_or(0, |c| c.last_message_ts)
        {
            core.update_chat(&chat, |summary| {
                let latest = core
                    .checked(core.store.list_messages(&chat, None, 1))
                    .and_then(|mut page| page.pop());
                let Some(latest) = latest.filter(|m| m.outgoing) else {
                    return false;
                };
                let changed = summary.last_receipt != Some(latest.receipt);
                summary.last_receipt = Some(latest.receipt);
                changed
            });
        }
    }
}

pub fn rollback_action(core: &Core, action: PendingAction, code: &str) {
    match action {
        PendingAction::Edit {
            chat,
            id,
            old_body,
            old_raw,
            old_edited,
            old_edited_at,
        } => {
            let (chat, updated) = {
                let _guard = super::core::lock(&core.writes);
                let chat = core.resolve_merged(&chat);
                let updated = core.get_chat(&chat).is_some()
                    && core.checked(core.store.restore_message_body(
                        &chat,
                        &id,
                        &old_body,
                        old_edited,
                        old_edited_at,
                    )) == Some(true);
                if updated && let Some(raw) = old_raw {
                    let _ = core.checked(core.store.set_raw_message(&chat, &id, &raw));
                }
                (chat, updated)
            };
            if updated {
                core.emit_message_and_preview(&chat, &id);
            }
            tracing::warn!(code = %code, "message edit rollback after server rejection");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't edit the message. Try again.",
                    &format!("code={code}"),
                ),
            );
        }
        PendingAction::Revoke {
            chat,
            id,
            mut old_item,
        } => {
            let (chat, updated) = {
                let _guard = super::core::lock(&core.writes);
                let chat = core.resolve_merged(&chat);
                old_item.chat_id = chat.clone();
                let updated = core.get_chat(&chat).is_some()
                    && core
                        .checked(core.store.replace_message(&old_item))
                        .is_some();
                (chat, updated)
            };
            if updated {
                core.emit_message_and_preview(&chat, &id);
            }
            tracing::warn!(code = %code, "message delete rollback after server rejection");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't delete the message for everyone. Try again.",
                    &format!("code={code}"),
                ),
            );
        }
        PendingAction::React {
            chat,
            id,
            previous,
            own_sender,
        } => {
            let restore = previous.unwrap_or(Reaction {
                emoji: String::new(),
                sender_id: own_sender,
                sender_name: Some("You".to_owned()),
            });
            let (chat, updated) = {
                let _guard = super::core::lock(&core.writes);
                let chat = core.resolve_merged(&chat);
                let updated = core.get_chat(&chat).is_some()
                    && core.checked(core.store.set_reaction(&chat, &id, &restore)) == Some(true);
                (chat, updated)
            };
            if updated {
                core.emit_message(&chat, &id);
            }
            tracing::warn!(code = %code, "reaction rollback after server rejection");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't react. Try again.",
                    &format!("code={code}"),
                ),
            );
        }
    }
}

pub fn receipt(core: &Core, update: &Receipt) -> Option<Signal> {
    let source = &update.source;
    if source.chat.is_status_broadcast() {
        if !source.is_from_me
            && matches!(update.r#type, ReceiptType::Read | ReceiptType::Played)
        {
            if let Some(alt) = source.sender_alt.as_ref() {
                core.learn(&source.sender, alt);
            }
            let viewer = UserId::new(core.canonical(&source.sender, source.sender_alt.as_ref()));
            let at = update.timestamp.as_secs();
            for id in &update.message_ids {
                let status_id = MessageId::new(id.as_str());
                if core.checked(core.store.record_status_viewer(&status_id, &viewer, at))
                    == Some(true)
                {
                    super::actions::emit_status_viewers(core, &status_id);
                }
            }
        }
        return None;
    }
    let alt = if source.is_from_me {
        source.recipient_alt.as_ref()
    } else {
        source.sender_alt.as_ref()
    };
    if !source.chat.is_group()
        && let Some(alt) = alt
    {
        core.learn(&source.chat, alt);
    }
    if let Some(alt) = source.sender_alt.as_ref() {
        core.learn(&source.sender, alt);
    }
    let chat = core.resolve_merged(&ChatId::new(if source.chat.is_group() {
        source.chat.to_non_ad_string()
    } else {
        core.canonical(&source.chat, alt)
    }));
    let ids: Vec<MessageId> = update
        .message_ids
        .iter()
        .map(|id| MessageId::new(id.as_str()))
        .collect();
    let at = update.timestamp.as_secs();
    let actor = || UserId::new(core.canonical(&source.sender, source.sender_alt.as_ref()));
    let is_group = source.chat.is_group();
    match update.r#type {
        ReceiptType::ReadSelf | ReceiptType::PlayedSelf => read_elsewhere(core, &chat, &ids, at),
        ReceiptType::Read | ReceiptType::Played if source.is_from_me => {
            read_elsewhere(core, &chat, &ids, at);
        }
        ReceiptType::Delivered if !source.is_from_me => {
            let reader = actor();
            let existing = stage_missing_receipts(
                core,
                &chat,
                &ids,
                &reader,
                at,
                ReceiptState::Delivered,
                false,
            );
            if !existing.is_empty() {
                apply_peer_receipt(
                    core,
                    &chat,
                    &existing,
                    &reader,
                    ReceiptState::Delivered,
                    false,
                    at,
                    is_group,
                );
            }
        }
        ReceiptType::Read | ReceiptType::Played => {
            let played = update.r#type == ReceiptType::Played;
            let reader = actor();
            let existing =
                stage_missing_receipts(core, &chat, &ids, &reader, at, ReceiptState::Read, played);
            if !existing.is_empty() {
                return apply_peer_receipt(
                    core,
                    &chat,
                    &existing,
                    &reader,
                    ReceiptState::Read,
                    played,
                    at,
                    is_group,
                );
            }
        }
        _ => {}
    }
    None
}

fn stage_missing_receipts(
    core: &Core,
    chat: &ChatId,
    ids: &[MessageId],
    reader: &UserId,
    at: i64,
    receipt: ReceiptState,
    played: bool,
) -> Vec<MessageId> {
    let mut existing = Vec::new();
    let author = Author {
        id: reader.0.clone(),
        from_me: false,
    };
    for id in ids {
        if core.get_message(chat, id).is_some() {
            existing.push(id.clone());
        } else {
            stage_pending_mutation(
                core,
                chat,
                id,
                &author,
                at,
                PendingMutationKind::Receipt { receipt, played },
            );
        }
    }
    existing
}

#[allow(clippy::too_many_arguments)]
pub fn apply_peer_receipt(
    core: &Core,
    chat: &ChatId,
    ids: &[MessageId],
    user: &UserId,
    receipt: ReceiptState,
    played: bool,
    at: i64,
    is_group: bool,
) -> Option<Signal> {
    record_receipts(core, chat, ids, user, receipt, played, at);
    if receipt == ReceiptState::Delivered {
        core.receipts(chat, ids, ReceiptState::Delivered);
        return None;
    }
    if is_group {
        let (read, need_group_info) = core.group_reads(chat, ids, user);
        core.receipts(chat, ids, ReceiptState::Delivered);
        core.receipts(chat, &read, ReceiptState::Read);
        if need_group_info {
            return Some(Signal::FetchGroupInfo(chat.clone()));
        }
    } else {
        core.receipts(chat, ids, ReceiptState::Read);
    }
    None
}

pub fn record_receipts(
    core: &Core,
    chat: &ChatId,
    ids: &[MessageId],
    user: &UserId,
    receipt: ReceiptState,
    played: bool,
    at: i64,
) {
    if user.0.is_empty() || (chat.as_str().ends_with("@g.us") && user.0 == chat.0) {
        return;
    }
    for id in ids {
        if core
            .get_message(chat, id)
            .is_some_and(|message| message.outgoing)
        {
            let _ = core.checked(
                core.store
                    .record_message_receipt(chat, id, user, receipt, played, at),
            );
        }
    }
}

pub fn read_elsewhere(core: &Core, chat: &ChatId, ids: &[MessageId], at: i64) {
    let updated = {
        let _guard = super::core::lock(&core.writes);
        let self_author = Author {
            id: core.own().id(),
            from_me: true,
        };
        let mut max_matched_ts = 0i64;
        for id in ids {
            match core.get_message(chat, id) {
                Some(message) => {
                    max_matched_ts = max_matched_ts.max(message.timestamp);
                    core.checked(core.store.update_receipt(chat, id, ReceiptState::Read));
                }
                None => {
                    stage_pending_mutation(
                        core,
                        chat,
                        id,
                        &self_author,
                        at,
                        PendingMutationKind::ReadSelf,
                    );
                }
            }
        }
        if max_matched_ts > 0 {
            core.record_read_inclusive(chat, max_matched_ts);
        }
        if at > 0 {
            core.record_read_strict_before(chat, at);
        }
        let Some(mut summary) = core.get_chat(chat) else {
            return;
        };
        let next = if max_matched_ts > 0 {
            if max_matched_ts < summary.last_message_ts {
                core.checked(core.store.mark_incoming_read_up_to(chat, max_matched_ts));
                core.checked(core.store.count_unread_incoming_after(chat, max_matched_ts))
                    .unwrap_or(summary.unread_count)
            } else {
                core.checked(core.store.mark_incoming_read(chat));
                0
            }
        } else if at > 0 {
            let cutoff = at.saturating_sub(1);
            core.checked(core.store.mark_incoming_read_up_to(chat, cutoff));
            let remaining = core
                .checked(core.store.count_unread_incoming_after(chat, cutoff))
                .unwrap_or(summary.unread_count);
            summary.unread_count.min(remaining)
        } else {
            summary.unread_count
        };
        if next == 0 {
            let _ = core.checked(core.store.set_marked_unread(chat, false));
        }
        if summary.unread_count != next {
            summary.unread_count = next;
            core.checked(core.store.upsert_chat(&summary))
                .map(|()| summary)
        } else {
            None
        }
    };
    if let Some(summary) = updated {
        core.emit_chat(summary);
    }
}
