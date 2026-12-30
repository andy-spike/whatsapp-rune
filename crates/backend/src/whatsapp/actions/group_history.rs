use super::*;

pub const GROUP_HISTORY_MESSAGE_LIMIT: usize = 100;

pub fn history_message_info(
    chat: &ChatId,
    message: &MessageItem,
    participant_wire: Option<&str>,
) -> Option<wa::WebMessageInfo> {
    if message.deleted || message.view_once || message.ephemeral_expiration > 0 {
        return None;
    }
    if message.outgoing
        && !matches!(
            message.receipt,
            ReceiptState::Sent | ReceiptState::Delivered | ReceiptState::Read
        )
    {
        return None;
    }
    let MessageKind::Text(text) = &message.kind else {
        return None;
    };
    if text.trim().is_empty() || message.timestamp <= 0 {
        return None;
    }
    let remote = jid_of(chat.as_str()).ok()?;
    let mut key = wa::MessageKey::default();
    key.remote_jid = Some(remote.to_string());
    key.id = Some(message.id.0.clone());
    key.from_me = Some(message.outgoing);
    if !message.outgoing {
        let participant = participant_wire
            .filter(|wire| !wire.trim().is_empty())
            .unwrap_or(message.sender_id.0.as_str());
        key.participant = Some(participant.to_owned());
    }
    let mut body = wa::Message::default();
    body.conversation = Some(text.clone());
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(key);
    info.message = MessageField::some(body);
    info.message_timestamp = u64::try_from(message.timestamp).ok();
    info.status = Some(wa::web_message_info::Status::SERVER_ACK);
    Some(info)
}

pub fn build_group_history_messages_with(
    chat: &ChatId,
    items: &[MessageItem],
    resolve_participant: impl Fn(&MessageItem) -> String,
) -> Vec<wa::WebMessageInfo> {
    let mut sorted: Vec<&MessageItem> = items.iter().collect();
    sorted.sort_by_key(|m| m.cursor());
    let mut messages: Vec<wa::WebMessageInfo> = sorted
        .into_iter()
        .filter_map(|message| {
            let participant = (!message.outgoing).then(|| resolve_participant(message));
            history_message_info(chat, message, participant.as_deref())
        })
        .collect();
    let excess = messages.len().saturating_sub(GROUP_HISTORY_MESSAGE_LIMIT);
    if excess > 0 {
        messages.drain(..excess);
    }
    messages
}

#[cfg(test)]
pub fn build_group_history_messages(
    chat: &ChatId,
    items: &[MessageItem],
) -> Vec<wa::WebMessageInfo> {
    build_group_history_messages_with(chat, items, |message| message.sender_id.0.clone())
}

pub fn group_history_messages(core: &Core, chat: &ChatId) -> Vec<wa::WebMessageInfo> {
    let items = core
        .checked(core.store.list_messages(chat, None, 200))
        .unwrap_or_default();
    build_group_history_messages_with(chat, &items, |message| core.wire_sender(message))
}

pub fn history_share_label(outcome: &GroupHistoryShareOutcome) -> String {
    match outcome {
        GroupHistoryShareOutcome::Shared { .. } => {
            "Participants added and history shared".to_owned()
        }
        GroupHistoryShareOutcome::NotRequested => "Participants added".to_owned(),
        GroupHistoryShareOutcome::Skipped(_) => {
            "Participants added, but history couldn't be shared".to_owned()
        }
        GroupHistoryShareOutcome::PreparationFailed { .. }
        | GroupHistoryShareOutcome::UploadFailed { .. }
        | GroupHistoryShareOutcome::BundleNotSent { .. }
        | GroupHistoryShareOutcome::BundleRejected { .. }
        | GroupHistoryShareOutcome::BundleRetryableRejection { .. }
        | GroupHistoryShareOutcome::BundleIndeterminate { .. }
        | GroupHistoryShareOutcome::BundlePartialFanout { .. } => {
            "Participants added, but history sharing didn't finish".to_owned()
        }
        _ => "Participants added".to_owned(),
    }
}
