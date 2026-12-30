use super::*;

pub async fn run_remote<F, Fut>(
    core: &Core,
    client: Option<Arc<Client>>,
    chat: &ChatId,
    what: &'static str,
    call: F,
) -> bool
where
    F: FnOnce(Arc<Client>) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let Some(client) = client else {
        offline(core, chat, what);
        return false;
    };
    match call(client).await {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(error = %error, what, "remote action failed");
            core.error(
                Some(chat.clone()),
                errors::friendly_action_error(&format!("Couldn't {what}. Try again."), &error),
            );
            false
        }
    }
}

pub fn offline(core: &Core, chat: &ChatId, what: &str) {
    core.error(
        Some(chat.clone()),
        errors::friendly_action_error(&format!("Couldn't {what}. Try again."), NOT_CONNECTED),
    );
}

pub fn load_messages(
    core: &Core,
    chat: ChatId,
    before: Option<crate::domain::MessageCursor>,
    limit: usize,
) {
    let _guard = lock(&core.writes);
    let chat = core.resolve_merged(&chat);
    let Some(mut messages) = core.checked(core.store.list_messages(
        &chat,
        before.as_ref(),
        limit.saturating_add(1),
    )) else {
        return;
    };
    let has_more = messages.len() > limit;
    if has_more {
        messages.drain(..messages.len() - limit);
    }
    for message in &mut messages {
        core.canonicalize_message(message);
    }
    core.emit(BackendEvent::MessagesLoaded {
        chat,
        before,
        messages,
        has_more,
    });
}

pub fn load_around(core: &Core, chat: ChatId, anchor: MessageId, limit: usize) {
    let chat = core.resolve_merged(&chat);
    let Some(mut messages) = core.checked(core.store.list_messages_around(&chat, &anchor, limit))
    else {
        return;
    };
    if messages.is_empty() {
        core.error(Some(chat), "That message is no longer available");
        return;
    }
    for message in &mut messages {
        core.canonicalize_message(message);
    }
    core.emit(BackendEvent::MessagesAroundLoaded {
        chat,
        anchor,
        messages,
    });
}

pub async fn fetch_remote_history(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    oldest_id: MessageId,
    oldest_from_me: bool,
    oldest_timestamp: i64,
    count: u32,
) -> Option<String> {
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        offline(&core, &chat, "load older messages");
        core.emit(BackendEvent::RemoteHistoryFetched {
            chat,
            added: 0,
            exhausted: false,
        });
        return None;
    };
    let chat_jid = match jid_of(chat.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            tracing::warn!(error = %error, "could not resolve chat for history fetch");
            core.error(
                Some(chat.clone()),
                errors::friendly_action_error(
                    "Couldn't load older messages. Try again.",
                    &error,
                ),
            );
            core.emit(BackendEvent::RemoteHistoryFetched {
                chat,
                added: 0,
                exhausted: false,
            });
            return None;
        }
    };
    let count = if count == 0 { 50 } else { count.clamp(1, 100) };
    let oldest_timestamp_ms = oldest_timestamp.saturating_mul(1000);
    match client
        .fetch_message_history(
            &chat_jid,
            oldest_id.as_str(),
            oldest_from_me,
            oldest_timestamp_ms,
            count as i32,
        )
        .await
    {
        Ok(request_id) => Some(request_id),
        Err(error) => {
            tracing::warn!(error = %error, "could not fetch remote history");
            core.error(
                Some(chat.clone()),
                errors::friendly_action_error(
                    "Couldn't load older messages. Try again.",
                    &error.to_string(),
                ),
            );
            core.emit(BackendEvent::RemoteHistoryFetched {
                chat,
                added: 0,
                exhausted: false,
            });
            None
        }
    }
}

pub fn search(
    core: &Core,
    request_id: u64,
    query: &str,
    chat: Option<&ChatId>,
    filter: Option<SearchMediaFilter>,
    limit: usize,
) {
    let resolved = chat.map(|c| core.resolve_merged(c));
    if let Some(hits) =
        core.checked(
            core.store
                .search_messages_filtered(query, resolved.as_ref(), filter, limit),
        )
    {
        core.emit(BackendEvent::SearchResults { request_id, hits });
    }
}

pub fn jump_to_date(core: &Core, chat: ChatId, timestamp: i64) {
    let chat = core.resolve_merged(&chat);
    let Some(found) = core.checked(core.store.find_message_on_or_after(&chat, timestamp)) else {
        return;
    };
    match found {
        Some(anchor) => load_around(core, chat, anchor, 50),
        None => core.emit(BackendEvent::Toast {
            message: "No messages on or after that date".to_owned(),
            is_error: false,
        }),
    }
}

pub fn load_gallery(core: &Core, chat: ChatId, limit: usize) {
    let chat = core.resolve_merged(&chat);
    let limit = if limit == 0 { 200 } else { limit.min(500) };
    if let Some(mut messages) = core.checked(core.store.list_chat_gallery(&chat, limit)) {
        for message in &mut messages {
            core.canonicalize_message(message);
        }
        core.emit(BackendEvent::ChatGalleryLoaded { chat, messages });
    }
}

pub fn load_common_groups(core: &Core, user: UserId) {
    let canonical = core.canonical_str(user.as_str());
    if let Some(groups) = core.checked(core.store.list_common_groups(&UserId::new(canonical))) {
        core.emit(BackendEvent::CommonGroupsLoaded { user, groups });
    }
}

pub fn load_starred(core: &Core, chat: Option<ChatId>, limit: usize) {
    let chat = chat.map(|c| core.resolve_merged(&c));
    let limit = limit.min(500);
    if let Some(mut messages) = core.checked(core.store.list_starred_messages(chat.as_ref(), limit))
    {
        for message in &mut messages {
            core.canonicalize_message(message);
        }
        core.emit(BackendEvent::StarredMessagesLoaded { chat, messages });
    }
}

pub fn load_labeled(core: &Core, label_id: String, limit: usize) {
    let limit = limit.clamp(1, 500);
    if let Some(mut messages) = core.checked(core.store.list_labeled_messages(&label_id, limit)) {
        for message in &mut messages {
            core.canonicalize_message(message);
        }
        core.emit(BackendEvent::LabeledMessagesLoaded {
            label_id,
            messages,
        });
    }
}

pub fn load_message_info(core: &Core, chat: ChatId, message_id: MessageId) {
    let chat = core.resolve_merged(&chat);
    let mut receipts = match core.checked(core.store.list_message_receipts(&chat, &message_id)) {
        Some(receipts) => receipts,
        None => return,
    };
    let group = core.get_group(&chat);
    for entry in &mut receipts {
        let id = entry.user_id.as_str();
        let canonical = core.canonical_str(id);
        let group_name = group.as_ref().and_then(|group| {
            group
                .participants
                .iter()
                .find(|participant| {
                    participant.id.as_str() == id
                        || participant.id.as_str() == canonical.as_str()
                        || participant.wire.as_deref() == Some(id)
                })
                .and_then(|participant| participant.name.clone())
                .filter(|name| !name.trim().is_empty())
        });
        let contact_name = core
            .contact(id)
            .map(|contact| contact.display_name())
            .filter(|name| !name.trim().is_empty());
        let name = group_name
            .or(contact_name)
            .unwrap_or_else(|| core.name_of(id));
        entry.user_name = (!name.trim().is_empty()).then_some(name);
    }
    core.emit(BackendEvent::MessageInfoLoaded {
        chat,
        message_id,
        receipts,
    });
}

pub struct Target {
    pub chat: Jid,
    pub id: whatsapp_rust::MessageId,
    pub sender: Option<Jid>,
    pub from_me: bool,
}

impl Target {
    pub fn of(core: &Core, message: &MessageItem) -> Result<Self, String> {
        let chat = jid_of(message.chat_id.as_str())?;
        let sender = if message.outgoing {
            None
        } else {
            jid::parse(&core.wire_sender(message))
        };
        Ok(Self {
            chat,
            id: whatsapp_rust::MessageId::new(message.id.as_str()).map_err(|e| e.to_string())?,
            sender,
            from_me: message.outgoing,
        })
    }

    pub fn as_ref(&self) -> Result<MessageRef<'_>, String> {
        MessageRef::new(
            &self.chat,
            self.id.clone(),
            self.sender.as_ref(),
            self.from_me,
        )
        .map_err(|e| e.to_string())
    }
}

pub const EDIT_WINDOW_SECS: i64 = 15 * 60;

pub const REVOKE_WINDOW_SECS: i64 = 2 * 86_400 + 12 * 3_600;

pub const SETTING_TIMEOUT: Duration = Duration::from_secs(30);

pub fn pin_duration(secs: u32) -> Option<PinDuration> {
    match secs {
        0 => Some(PinDuration::Always),
        86_400 => Some(PinDuration::Hours24),
        604_800 => Some(PinDuration::Days7),
        2_592_000 => Some(PinDuration::Days30),
        _ => None,
    }
}

pub fn target_for_id(core: &Core, chat: &ChatId, id: &MessageId) -> Result<Target, String> {
    if let Some(message) = core.get_message(chat, id) {
        return Target::of(core, &message);
    }
    let address = jid_of(chat.as_str())?;
    let message_id = whatsapp_rust::MessageId::new(id.as_str()).map_err(|e| e.to_string())?;
    if address.is_group() {
        return Err("The message is no longer available".to_owned());
    }
    Ok(Target {
        chat: address,
        id: message_id,
        sender: None,
        from_me: false,
    })
}

fn restore_chat_pins(core: &Core, chat: &ChatId, previous: Option<ChatSummary>) {
    if let Some(previous) = previous {
        core.update_chat(chat, |current| {
            current.pinned_messages = previous.pinned_messages;
            current.pinned_message_id = previous.pinned_message_id;
            current.pinned_until = previous.pinned_until;
            true
        });
    }
}

pub(crate) fn track_pin_result(
    core: &Core,
    chat: &ChatId,
    stanza_id: String,
    previous: Option<ChatSummary>,
    label: &'static str,
) {
    let (previous_pins, previous_legacy_id, previous_legacy_until) = match previous {
        Some(summary) => (
            summary.pinned_messages,
            summary.pinned_message_id,
            summary.pinned_until,
        ),
        None => (Vec::new(), None, None),
    };
    let action = PendingAction::PinChange {
        chat: chat.clone(),
        previous_pins,
        previous_legacy_id,
        previous_legacy_until,
        label,
    };
    if let crate::whatsapp::core::ActionAckState::Nacked(code) =
        core.take_ack_or_nack_or_register(stanza_id, action.clone())
    {
        ingest::rollback_action(core, action, &code);
    }
}

pub(crate) fn track_keep_result(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    stanza_id: String,
    previous_kept: bool,
    target_kept: bool,
) {
    let action = PendingAction::Keep {
        chat: chat.clone(),
        target: target.clone(),
        previous_kept,
        target_kept,
    };
    match core.take_ack_or_nack_or_register(stanza_id, action.clone()) {
        crate::whatsapp::core::ActionAckState::Nacked(code) => {
            ingest::rollback_action(core, action, &code);
        }
        crate::whatsapp::core::ActionAckState::Acked => {
            super::commit_confirmed_action(core, action);
        }
        crate::whatsapp::core::ActionAckState::Pending => {}
    }
}

pub async fn pin_message(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    duration_secs: u32,
) {
    let chat = core.resolve_merged(&chat);
    let Some(duration) = pin_duration(duration_secs) else {
        return core.error(Some(chat), "Unsupported pin duration");
    };
    if core
        .get_message(&chat, &id)
        .is_some_and(|message| message.view_once)
    {
        return core.error(Some(chat), "View-once messages cannot be pinned");
    }
    let target = match target_for_id(&core, &chat, &id) {
        Ok(target) => target,
        Err(error) => return core.error(Some(chat), errors::sanitize_user_error(&error)),
    };
    let previous = core.get_chat(&chat);
    core.pin_chat_message(&chat, &id, duration_secs, core.effective_now());
    let Some(client) = client else {
        restore_chat_pins(&core, &chat, previous);
        return offline(&core, &chat, "pin the message");
    };
    let sent = async {
        let reference = target.as_ref()?;
        client
            .pin_message(&reference, duration)
            .await
            .map(|res| res.message_id.to_string())
            .map_err(|e| e.to_string())
    }
    .await;
    match sent {
        Ok(stanza_id) => track_pin_result(&core, &chat, stanza_id, previous, "pin"),
        Err(error) => {
            restore_chat_pins(&core, &chat, previous);
            tracing::warn!(error = %error, "could not pin the message");
            core.error(
                Some(chat),
                errors::friendly_action_error("Couldn't pin the message. Try again.", &error),
            );
        }
    }
}

pub async fn unpin_message(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
) {
    let chat = core.resolve_merged(&chat);
    let target = match target_for_id(&core, &chat, &id) {
        Ok(target) => target,
        Err(error) => return core.error(Some(chat), errors::sanitize_user_error(&error)),
    };
    let previous = core.get_chat(&chat);
    core.unpin_chat_message(&chat, &id);
    let Some(client) = client else {
        restore_chat_pins(&core, &chat, previous);
        return offline(&core, &chat, "unpin the message");
    };
    let sent = async {
        let reference = target.as_ref()?;
        client
            .unpin_message(&reference)
            .await
            .map(|res| res.message_id.to_string())
            .map_err(|e| e.to_string())
    }
    .await;
    match sent {
        Ok(stanza_id) => track_pin_result(&core, &chat, stanza_id, previous, "unpin"),
        Err(error) => {
            restore_chat_pins(&core, &chat, previous);
            tracing::warn!(error = %error, "could not unpin the message");
            core.error(
                Some(chat),
                errors::friendly_action_error("Couldn't unpin the message. Try again.", &error),
            );
        }
    }
}

pub async fn set_disappearing_timer(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    duration_secs: u32,
) {
    let chat = core.resolve_merged(&chat);
    let is_group = chat.as_str().ends_with("@g.us")
        || core
            .get_chat(&chat)
            .is_some_and(|summary| summary.kind == ChatKind::Group);
    let previous_timer = core.get_chat(&chat).map_or(0, |summary| summary.ephemeral_expiration);
    let previous_group = is_group.then(|| core.get_group(&chat)).flatten();
    core.set_chat_ephemeral(&chat, duration_secs);
    if is_group && let Some(mut group) = core.get_group(&chat) {
        group.ephemeral_expiration = duration_secs;
        if core.checked(core.store.upsert_group(&group)).is_some() {
            core.emit(BackendEvent::GroupInfoLoaded(group));
        }
    }
    let rollback = |core: &Core| {
        core.set_chat_ephemeral(&chat, previous_timer);
        if is_group
            && let Some(mut previous) = previous_group.clone()
        {
            previous.ephemeral_expiration = previous_timer;
            if core.checked(core.store.upsert_group(&previous)).is_some() {
                core.emit(BackendEvent::GroupInfoLoaded(previous));
            }
        }
    };
    let Some(client) = client else {
        rollback(&core);
        return offline(&core, &chat, "change disappearing messages");
    };
    let result = async {
        let address = jid_of(chat.as_str())?;
        let call = async {
            if is_group {
                client
                    .groups()
                    .set_ephemeral(address, duration_secs)
                    .await
                    .map_err(|e| e.to_string())
            } else {
                client
                    .set_chat_disappearing_timer(address, duration_secs)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
        };
        tokio::time::timeout(SETTING_TIMEOUT, call)
            .await
            .map_err(|_| "timed out".to_owned())?
    }
    .await;
    if let Err(error) = result {
        rollback(&core);
        tracing::warn!(error = %error, "could not change disappearing messages");
        core.error(
            Some(chat),
            errors::friendly_action_error(
                "Couldn't change disappearing messages. Try again.",
                &error,
            ),
        );
    }
}

pub async fn keep_message(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
    keep: bool,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core.get_message(&chat, &id) else {
        return;
    };
    if keep && message.view_once {
        return core.error(Some(chat), "View-once messages cannot be kept");
    }
    let previous = message.kept;
    let changed = keep
        && !previous
        && core.checked(core.store.set_message_kept(&chat, &id, true)) == Some(true);
    if changed {
        core.emit_message(&chat, &id);
        core.wake_expiry();
    }
    let rollback = |core: &Core| {
        if keep
            && changed
            && core.checked(core.store.set_message_kept(&chat, &id, previous)) == Some(true)
        {
            core.emit_message(&chat, &id);
            core.wake_expiry();
        } else if !keep {
            core.emit_message(&chat, &id);
        }
    };
    let Some(client) = client else {
        rollback(&core);
        return offline(
            &core,
            &chat,
            if keep {
                "keep the message"
            } else {
                "unkeep the message"
            },
        );
    };
    let sent = async {
        let target = Target::of(&core, &message)?;
        let reference = target.as_ref()?;
        client
            .keep_message(&reference, keep)
            .await
            .map(|res| res.message_id.to_string())
            .map_err(|e| e.to_string())
    }
    .await;
    match sent {
        Ok(stanza_id) => track_keep_result(&core, &chat, &id, stanza_id, previous, keep),
        Err(error) => {
            rollback(&core);
            tracing::warn!(error = %error, keep, "could not update message keep state");
            let fallback = if keep {
                "Couldn't keep the message. Try again."
            } else {
                "Couldn't unkeep the message. Try again."
            };
            core.error(Some(chat), errors::friendly_action_error(fallback, &error));
        }
    }
}

pub(crate) async fn send_played_receipt(
    core: Arc<Core>,
    client: Arc<Client>,
    chat: ChatId,
    id: MessageId,
    sender_jid: Option<String>,
    epoch: u64,
) {
    let (chat_jid, sender) = match offline::parse_mark_played_target(&chat, sender_jid.as_deref()) {
        Ok(target) => target,
        Err(error) => {
            tracing::warn!(error = %error, "could not parse played receipt target");
            return;
        }
    };
    if let Err(error) = client
        .mark_as_played(&chat_jid, sender.as_ref(), &[id.as_str()])
        .await
    {
        let detail = error.to_string();
        tracing::warn!(error = %detail, "could not send played receipt");
        if offline::is_transient_offline_error(&detail) {
            offline::queue_mark_played_offline(&core, &chat, &id, sender_jid.as_deref(), epoch);
        }
    }
}

pub async fn mark_view_once_opened(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
) {
    let chat = core.resolve_merged(&chat);
    let epoch = core.wipe_epoch();
    let existing = core.get_message(&chat, &id);
    let needs_sender = jid_of(chat.as_str())
        .is_ok_and(|j| j.is_group() || j.is_broadcast_list())
        || core
            .get_chat(&chat)
            .is_some_and(|c| c.kind == ChatKind::Group);
    let (should_send_played, sender_jid) = match existing.as_ref() {
        Some(m) if !m.outgoing && m.view_once && !m.view_once_opened && !m.deleted => {
            if needs_sender {
                let wire = core.wire_sender(m);
                match jid::parse(&wire) {
                    Some(_) => (true, Some(wire)),
                    None => (false, None),
                }
            } else {
                (true, None)
            }
        }
        _ => (false, None),
    };
    if let Some((true, redacted_quotes)) =
        core.checked(core.store.mark_view_once_opened_collecting_quotes(&chat, &id))
    {
        super::retry_pending_file_deletes(&core);
        core.refresh_preview(&chat);
        core.emit_message(&chat, &id);
        for (q_chat, q_id) in redacted_quotes {
            core.emit_message(&q_chat, &q_id);
        }
        if should_send_played {
            match client {
                None => {
                    offline::queue_mark_played_offline(
                        &core,
                        &chat,
                        &id,
                        sender_jid.as_deref(),
                        epoch,
                    );
                }
                Some(client) => {
                    tokio::spawn(send_played_receipt(
                        core,
                        client,
                        chat,
                        id,
                        sender_jid,
                        epoch,
                    ));
                }
            }
        }
    }
}

pub(super) fn remove_message_locally(core: &Core, chat: &ChatId, id: &MessageId) {
    let (chat, deleted, redacted_quotes, updated_summary) = {
        let _guard = lock(&core.writes);
        let chat = core.resolve_merged(chat);
        let (deleted, redacted_quotes) = core
            .checked(core.store.delete_message_collecting_quotes(&chat, id))
            .unwrap_or((false, Vec::new()));
        let updated_summary = if deleted {
            core.get_chat(&chat).and_then(|mut summary| {
                let newest = core.checked(core.store.list_messages(&chat, None, 1))?;
                match newest.last() {
                    Some(message) => set_last(&mut summary, message),
                    None => {
                        summary.last_message_ts = 0;
                        summary.last_message_preview.clear();
                        summary.last_mentions.clear();
                        summary.last_sender = None;
                        summary.last_media = None;
                        summary.last_message_outgoing = false;
                        summary.last_receipt = None;
                    }
                }
                if let Some(remaining) =
                    core.checked(core.store.count_unread_incoming_after(&chat, 0))
                {
                    let marked = core
                        .checked(core.store.is_marked_unread(&chat))
                        .unwrap_or(false);
                    summary.unread_count = if marked {
                        summary.unread_count.min(remaining).max(1)
                    } else {
                        summary.unread_count.min(remaining)
                    };
                }
                core.checked(core.store.upsert_chat(&summary))
                    .map(|_| summary)
            })
        } else {
            None
        };
        (chat, deleted, redacted_quotes, updated_summary)
    };
    if !deleted {
        return;
    }
    core.emit(BackendEvent::MessageRemoved {
        chat,
        message_id: id.clone(),
    });
    if let Some(summary) = updated_summary {
        core.emit_chat(summary);
    }
    for (q_chat, q_id) in redacted_quotes {
        core.emit_message(&q_chat, &q_id);
    }
    super::retry_pending_file_deletes(core);
}

pub async fn finish_view_once_media(core: Arc<Core>, chat: ChatId, id: MessageId) {
    let chat = core.resolve_merged(&chat);
    if let Some((true, redacted_quotes)) =
        core.checked(core.store.scrub_view_once_media_collecting_quotes(&chat, &id))
    {
        super::retry_pending_file_deletes(&core);
        core.refresh_preview(&chat);
        core.emit_message(&chat, &id);
        for (q_chat, q_id) in redacted_quotes {
            core.emit_message(&q_chat, &q_id);
        }
    }
}
