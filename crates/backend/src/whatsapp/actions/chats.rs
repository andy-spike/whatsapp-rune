use super::*;

pub async fn clear_chat(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    delete_starred: bool,
) {
    let chat = core.resolve_merged(&chat);
    let range = capture_chat_message_range(&core, &chat);
    clear_queued_offline_sends(&core, &chat);
    super::ingest::remove_chat(&core, &chat, core.effective_now(), true, delete_starred);
    let chat = core.resolve_merged(&chat);
    let kind = crate::storage::OfflineActionKind::ClearChat { delete_starred };
    let toast = "Chat cleared locally — will sync when connected";
    let Some(client) = client.filter(|c| c.is_socket_connected()) else {
        if !queue_offline_action_with_range(&core, &chat, &kind, range.as_ref(), toast) {
            offline(&core, &chat, "clear the chat on your other devices");
        }
        return;
    };
    let result = async {
        let starred = if delete_starred { StarredMessages::Delete } else { StarredMessages::Keep };
        let options = ClearChatOptions::default().with_starred_messages(starred);
        let address = jid_of(chat.as_str())?;
        let wa_range = range.as_ref().map(|r| to_wa_message_range(&address, r));
        client.chat_actions().clear_chat_with_options(&address, options, wa_range).await.map_err(|e| e.to_string())
    }
    .await;
    if let Err(error) = result {
        if is_transient_offline_error(&error) && queue_offline_action_with_range(&core, &chat, &kind, range.as_ref(), toast) {
            return;
        }
        tracing::warn!(error = %error, "remote action failed");
        core.error(
            Some(chat),
            errors::friendly_action_error("Couldn't clear the chat. Try again.", &error),
        );
    }
}

pub fn merge_pending_reads(core: &Core, chat: ChatId, batches: PendingReadBatches) {
    let mut map = lock(&core.pending_reads);
    let entry = map.entry(chat).or_default();
    for (sender, ids) in batches {
        match entry.iter_mut().find(|(s, _)| *s == sender) {
            Some((_, existing)) => {
                for id in ids {
                    if !existing.contains(&id) {
                        existing.push(id);
                    }
                }
            }
            None => entry.push((sender, ids)),
        }
    }
}

fn persist_pending_reads(
    core: &Core,
    chat: &ChatId,
    batches: &PendingReadBatches,
    range: Option<&crate::storage::OfflineMessageRange>,
) {
    let created_at = now();
    if batches.is_empty() {
        let _ = core.checked(core.store.add_pending_read_receipt_with_range(chat, None, &[], range, created_at));
        return;
    }
    for (sender, ids) in batches {
        let _ = core.checked(core.store.add_pending_read_receipt_with_range(chat, sender.as_deref(), ids, range, created_at));
    }
}

pub fn mark_read_locally(core: &Core, chat: &ChatId) -> Option<PendingReadBatches> {
    let _guard = lock(&core.writes);
    let mut summary = core.get_chat(chat)?;
    let marked_unread = core
        .checked(core.store.is_marked_unread(chat))
        .unwrap_or(false);
    let recent = core
        .checked(core.store.list_messages(chat, None, 200))
        .unwrap_or_default();
    let unread_messages: Vec<&MessageItem> = recent
        .iter()
        .filter(|m| !m.outgoing && m.receipt != ReceiptState::Read)
        .collect();
    let has_unread = !unread_messages.is_empty()
        || core
            .checked(core.store.count_unread_incoming_after(chat, 0))
            .unwrap_or(0)
            > 0;
    if summary.unread_count == 0 && !marked_unread && !has_unread {
        return None;
    }
    let mut by_sender: PendingReadBatches = Vec::new();
    for message in unread_messages {
        core.checked(
            core.store
                .update_receipt(chat, &message.id, ReceiptState::Read),
        );
        let sender = (summary.kind == ChatKind::Group).then(|| core.wire_sender(message));
        match by_sender.iter_mut().find(|(s, _)| *s == sender) {
            Some((_, ids)) => ids.push(message.id.0.clone()),
            None => by_sender.push((sender, vec![message.id.0.clone()])),
        }
    }
    let _ = core.checked(core.store.mark_incoming_read(chat));
    let _ = core.checked(core.store.set_marked_unread(chat, false));
    summary.unread_count = 0;
    if core.checked(core.store.upsert_chat(&summary)).is_some() {
        core.emit_chat(summary);
    }
    Some(by_sender)
}

pub fn mark_read(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    let range = capture_chat_message_range(&core, &chat);
    let unread = mark_read_locally(&core, &chat);
    async move {
        let Some(by_sender) = unread else {
            return;
        };
        let chat = core.resolve_merged(&chat);
        let (Some(client), Ok(address)) = (client, jid_of(chat.as_str())) else {
            lock(&core.pending_unreads).remove(&chat);
            let _ = core.checked(core.store.delete_pending_unread_mark(&chat));
            persist_pending_reads(&core, &chat, &by_sender, range.as_ref());
            merge_pending_reads(&core, chat, by_sender);
            return;
        };
        let mut failed_batches: PendingReadBatches = Vec::new();
        for (sender, ids) in by_sender {
            let sender_jid = sender.as_deref().and_then(jid::parse);
            let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
            if let Err(error) = client
                .mark_as_read(&address, sender_jid.as_ref(), &id_refs)
                .await
            {
                tracing::warn!(%error, "could not send read receipts");
                failed_batches.push((sender, ids));
            }
        }
        let wa_range = range.as_ref().map(|r| to_wa_message_range(&address, r));
        let sync_ok = match client
            .chat_actions()
            .mark_chat_as_read(&address, true, wa_range)
            .await
        {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, "could not sync the read state");
                false
            }
        };
        let chat = core.resolve_merged(&chat);
        if failed_batches.is_empty() && sync_ok {
            lock(&core.pending_reads).remove(&chat);
            lock(&core.pending_unreads).remove(&chat);
            let _ = core.checked(core.store.delete_pending_read_receipts_for_chat(&chat));
            let _ = core.checked(core.store.delete_pending_unread_mark(&chat));
        } else {
            lock(&core.pending_unreads).remove(&chat);
            let _ = core.checked(core.store.delete_pending_unread_mark(&chat));
            persist_pending_reads(&core, &chat, &failed_batches, range.as_ref());
            merge_pending_reads(&core, chat, failed_batches);
        }
    }
}

pub async fn mark_audio_played(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    id: MessageId,
) {
    let chat = core.resolve_merged(&chat);
    let Some(message) = core.get_message(&chat, &id).filter(|m| {
        !m.outgoing && !m.deleted && matches!(m.kind, MessageKind::Audio { ptt: true, .. })
    }) else {
        return;
    };
    let Some(client) = client else {
        return;
    };
    let Ok(address) = jid_of(chat.as_str()) else {
        return;
    };
    let group = chat.as_str().ends_with("@g.us")
        || chat.as_str().ends_with("@broadcast")
        || core
            .get_chat(&chat)
            .is_some_and(|c| c.kind == ChatKind::Group);
    let sender = if group {
        let Some(sender) = jid::parse(&core.wire_sender(&message)) else {
            return;
        };
        Some(sender)
    } else {
        None
    };
    if let Err(error) = client
        .mark_as_played(&address, sender.as_ref(), &[id.as_str()])
        .await
    {
        tracing::debug!(%error, "could not send played receipt");
    }
}

pub fn mark_unread(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    {
        let _guard = lock(&core.writes);
        if let Some(mut summary) = core.get_chat(&chat) {
            let _ = core.checked(core.store.set_marked_unread(&chat, true));
            summary.unread_count = summary.unread_count.max(1);
            if core.checked(core.store.upsert_chat(&summary)).is_some() {
                core.emit_chat(summary);
            }
        }
    }
    async move {
        let chat = core.resolve_merged(&chat);
        let Some(client) = client else {
            lock(&core.pending_reads).remove(&chat);
            let _ = core.checked(core.store.delete_pending_read_receipts_for_chat(&chat));
            lock(&core.pending_unreads).insert(chat.clone());
            let _ = core.checked(core.store.add_pending_unread_mark(&chat, now()));
            return offline(&core, &chat, "mark the chat unread");
        };
        let ok = run_remote(
            &core,
            Some(client),
            &chat,
            "mark the chat unread",
            |client| {
                let chat = chat.clone();
                async move {
                    client
                        .chat_actions()
                        .mark_chat_as_read(&jid_of(chat.as_str())?, false, None)
                        .await
                        .map_err(|e| e.to_string())
                }
            },
        )
        .await;
        let chat = core.resolve_merged(&chat);
        if ok {
            lock(&core.pending_reads).remove(&chat);
            lock(&core.pending_unreads).remove(&chat);
            let _ = core.checked(core.store.delete_pending_read_receipts_for_chat(&chat));
            let _ = core.checked(core.store.delete_pending_unread_mark(&chat));
        } else {
            lock(&core.pending_reads).remove(&chat);
            let _ = core.checked(core.store.delete_pending_read_receipts_for_chat(&chat));
            lock(&core.pending_unreads).insert(chat.clone());
            let _ = core.checked(core.store.add_pending_unread_mark(&chat, now()));
        }
    }
}

pub async fn flush_pending_reads(core: Arc<Core>, client: Arc<Client>) {
    let mem_reads: Vec<(ChatId, PendingReadBatches)> =
        lock(&core.pending_reads).drain().collect();
    let stored_reads = core
        .checked(core.store.list_pending_read_receipts())
        .unwrap_or_default();
    let mut by_chat: std::collections::BTreeMap<
        String,
        (
            ChatId,
            Vec<crate::storage::PendingReadReceiptRow>,
            PendingReadBatches,
        ),
    > = std::collections::BTreeMap::new();
    for row in stored_reads {
        let chat = core.resolve_merged(&row.chat_id);
        by_chat
            .entry(chat.0.clone())
            .or_insert_with(|| (chat, Vec::new(), Vec::new()))
            .1
            .push(row);
    }
    for (raw_chat, batches) in mem_reads {
        let chat = core.resolve_merged(&raw_chat);
        let entry = by_chat
            .entry(chat.0.clone())
            .or_insert_with(|| (chat, Vec::new(), Vec::new()));
        for (sender, ids) in batches {
            let missing: Vec<String> = ids
                .into_iter()
                .filter(|id| {
                    !entry
                        .1
                        .iter()
                        .any(|row| row.sender_jid == sender && row.message_ids.contains(id))
                })
                .collect();
            if missing.is_empty() {
                continue;
            }
            match entry.2.iter_mut().find(|(s, _)| *s == sender) {
                Some((_, existing)) => {
                    for id in missing {
                        if !existing.contains(&id) {
                            existing.push(id);
                        }
                    }
                }
                None => entry.2.push((sender, missing)),
            }
        }
    }
    for (_, (chat, stored_rows, extra_batches)) in by_chat {
        let Ok(address) = jid_of(chat.as_str()) else {
            continue;
        };
        let latest_range = best_message_range(&stored_rows);
        let mut row_results: Vec<(i64, bool)> = Vec::with_capacity(stored_rows.len());
        let had_stored_rows = !stored_rows.is_empty();
        for row in stored_rows {
            let ok = if row.message_ids.is_empty() {
                true
            } else {
                let sender_jid = row.sender_jid.as_deref().and_then(jid::parse);
                let id_refs: Vec<&str> = row.message_ids.iter().map(String::as_str).collect();
                match client
                    .mark_as_read(&address, sender_jid.as_ref(), &id_refs)
                    .await
                {
                    Ok(()) => true,
                    Err(error) => {
                        tracing::warn!(%error, "could not flush read receipts");
                        false
                    }
                }
            };
            row_results.push((row.id, ok));
        }
        let mut remaining: PendingReadBatches = Vec::new();
        for (sender, ids) in extra_batches {
            let sender_jid = sender.as_deref().and_then(jid::parse);
            let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
            if let Err(error) = client
                .mark_as_read(&address, sender_jid.as_ref(), &id_refs)
                .await
            {
                tracing::warn!(%error, "could not flush read receipts");
                remaining.push((sender, ids));
            }
        }
        let wa_range = latest_range
            .as_ref()
            .map(|r| to_wa_message_range(&address, r));
        let sync_ok = client
            .chat_actions()
            .mark_chat_as_read(&address, true, wa_range)
            .await
            .is_ok();
        for (row_id, row_ok) in row_results {
            if row_ok && sync_ok {
                let _ = core.checked(core.store.delete_pending_read_receipt(row_id));
            }
        }
        if !remaining.is_empty() {
            let chat = core.resolve_merged(&chat);
            merge_pending_reads(&core, chat, remaining);
        } else if !sync_ok && !had_stored_rows {
            let chat = core.resolve_merged(&chat);
            lock(&core.pending_reads).entry(chat).or_default();
        }
    }
    let mem_unreads: Vec<ChatId> = lock(&core.pending_unreads).drain().collect();
    let stored_unreads = core
        .checked(core.store.list_pending_unread_marks())
        .unwrap_or_default();
    let mut unread_chats: std::collections::BTreeMap<String, (ChatId, Vec<ChatId>)> =
        std::collections::BTreeMap::new();
    for raw_chat in stored_unreads {
        let chat = core.resolve_merged(&raw_chat);
        let entry = unread_chats
            .entry(chat.0.clone())
            .or_insert_with(|| (chat, Vec::new()));
        if !entry.1.contains(&raw_chat) {
            entry.1.push(raw_chat);
        }
    }
    for raw_chat in mem_unreads {
        let chat = core.resolve_merged(&raw_chat);
        unread_chats
            .entry(chat.0.clone())
            .or_insert_with(|| (chat, Vec::new()));
    }
    for (_, (chat, stored_keys)) in unread_chats {
        let Ok(address) = jid_of(chat.as_str()) else {
            continue;
        };
        if client
            .chat_actions()
            .mark_chat_as_read(&address, false, None)
            .await
            .is_ok()
        {
            for key in stored_keys {
                let _ = core.checked(core.store.delete_pending_unread_mark(&key));
            }
            let _ = core.checked(core.store.delete_pending_unread_mark(&chat));
        } else {
            let chat = core.resolve_merged(&chat);
            lock(&core.pending_unreads).insert(chat);
        }
    }
}

pub fn set_flags(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    flags: ChatFlags,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    let previous = core.get_chat(&chat).map(|current| ChatFlags {
        pinned: flags.pinned.map(|_| current.pinned),
        muted_until: flags.muted_until.map(|_| current.muted_until),
        archived: flags.archived.map(|_| current.archived),
        favorite: None,
        locked: None,
    });
    core.set_flags(&chat, flags);
    async move {
        let ok = sync_flags_remote(&core, client, &chat, flags).await;
        if !ok
            && let Some(previous) = previous
        {
            let chat = core.resolve_merged(&chat);
            core.update_chat(&chat, |current| {
                let mut changed = false;
                if let Some(pinned) = previous.pinned
                    && current.pinned != pinned
                {
                    current.pinned = pinned;
                    changed = true;
                }
                if let Some(until) = previous.muted_until
                    && current.muted_until != until
                {
                    current.muted_until = until;
                    changed = true;
                }
                if let Some(archived) = previous.archived
                    && current.archived != archived
                {
                    current.archived = archived;
                    changed = true;
                }
                changed
            });
        }
    }
}

async fn sync_flags_remote(
    core: &Core,
    client: Option<Arc<Client>>,
    chat: &ChatId,
    flags: ChatFlags,
) -> bool {
    run_remote(core, client, chat, "sync the chat setting", |client| {
        let chat = chat.clone();
        async move {
            let address = jid_of(chat.as_str())?;
            let actions = client.chat_actions();
            if let Some(pinned) = flags.pinned {
                if pinned {
                    actions.pin_chat(&address).await
                } else {
                    actions.unpin_chat(&address).await
                }
                .map_err(|e| e.to_string())?;
            }
            if let Some(until) = flags.muted_until {
                match until {
                    Some(MUTED_FOREVER) => actions.mute_chat(&address).await,
                    Some(until) if until > now() => {
                        actions
                            .mute_chat_until(&address, until.saturating_mul(1000))
                            .await
                    }
                    _ => actions.unmute_chat(&address).await,
                }
                .map_err(|e| e.to_string())?;
            }
            if let Some(archived) = flags.archived {
                if archived {
                    actions.archive_chat(&address, None).await
                } else {
                    actions.unarchive_chat(&address, None).await
                }
                .map_err(|e| e.to_string())?;
            }
            Ok(())
        }
    })
    .await
}

pub fn favorite_chat_ids(core: &Core) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    if let Some(stored) = core.checked(core.store.list_favorite_chat_ids()) {
        for chat_id in stored {
            if seen.insert(chat_id.clone()) {
                ids.push(chat_id.0);
            }
        }
    }
    for filter in [ChatFilter::All, ChatFilter::Archived, ChatFilter::Locked] {
        let Some(chats) = core.checked(core.store.list_chats(filter)) else {
            continue;
        };
        for chat in chats {
            if chat.favorite && seen.insert(chat.id.clone()) {
                ids.push(chat.id.0);
            }
        }
    }
    ids
}

pub fn set_favorite(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    favorite: bool,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    let previous = core
        .get_chat(&chat)
        .map(|current| current.favorite)
        .unwrap_or_else(|| {
            core.checked(core.store.list_favorite_chat_ids())
                .is_some_and(|ids| ids.contains(&chat))
        });
    let changed = previous != favorite;
    core.set_chat_favorite(&chat, favorite);
    async move {
        let rollback = |core: &Core| {
            let chat = core.resolve_merged(&chat);
            if changed {
                core.set_chat_favorite(&chat, previous);
            }
        };
        let Some(client) = client else {
            rollback(&core);
            return offline(&core, &chat, "update favorites");
        };
        let ids = favorite_chat_ids(&core);
        let mut value = wa::SyncActionValue::default();
        let mut action = wa::sync_action_value::FavoritesAction::default();
        action.favorites = ids
            .into_iter()
            .map(|id| {
                let mut favorite = wa::sync_action_value::favorites_action::Favorite::default();
                favorite.id = Some(id);
                favorite
            })
            .collect();
        value.favorites_action = MessageField::some(action);
        value.timestamp = Some(now().saturating_mul(1000));
        if let Err(error) = client
            .send_app_state_action(&whatsapp_rust::schemas::FAVORITES, &[], &value)
            .await
        {
            rollback(&core);
            tracing::warn!(error = %error, "could not sync favorites");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't sync favorites. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub fn set_chat_locked(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    locked: bool,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    let previous = core.get_chat(&chat).map(|current| current.locked);
    core.set_chat_locked(&chat, locked);
    async move {
        let rollback = |core: &Core| {
            let chat = core.resolve_merged(&chat);
            if let Some(old) = previous
                && old != locked
            {
                core.set_chat_locked(&chat, old);
            }
        };
        let Some(client) = client else {
            rollback(&core);
            return offline(&core, &chat, "sync the chat lock");
        };
        let ok = run_remote(&core, Some(client), &chat, "sync the chat lock", |client| {
            let chat = chat.clone();
            async move {
                let address = jid_of(chat.as_str())?;
                let actions = client.chat_actions();
                if locked {
                    actions.lock_chat(&address).await
                } else {
                    actions.unlock_chat(&address).await
                }
                .map_err(|error| error.to_string())
            }
        })
        .await;
        if !ok {
            rollback(&core);
        }
    }
}

pub fn delete_chat(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    let scheduled = core
        .checked(core.store.list_scheduled_messages(Some(&chat)))
        .unwrap_or_default();
    let active_scheduled: Vec<ScheduledMessageItem> = scheduled
        .into_iter()
        .filter(|item| item.state != ScheduledState::Rejected)
        .collect();
    async move {
        let online_client = client.filter(|c| c.is_socket_connected());
        let mut pending_cancels = Vec::new();
        let mut failed_scheduled = Vec::new();
        if let Some(client) = &online_client {
            if !active_scheduled.is_empty() {
                match jid_of(chat.as_str()) {
                    Ok(address) => {
                        for item in active_scheduled {
                            match cancel_scheduled_for_delete(client, &address, &item).await {
                                Ok(true) => {}
                                Ok(false) => failed_scheduled.push(item),
                                Err(err) if is_transient_offline_error(&err) => {
                                    pending_cancels.push(item);
                                }
                                Err(err) => {
                                    tracing::warn!(%err, "could not cancel scheduled message during chat delete");
                                    failed_scheduled.push(item);
                                }
                            }
                        }
                    }
                    Err(err) => {
                        tracing::warn!(%err, "could not resolve chat to cancel scheduled messages");
                        failed_scheduled = active_scheduled;
                    }
                }
            }
        } else {
            pending_cancels = active_scheduled;
        }
        let range = capture_chat_message_range(&core, &chat);
        if !core.delete_chat(&chat) {
            return;
        }
        super::retry_pending_file_deletes(&core);
        core.emit(BackendEvent::ChatRemoved(chat.clone()));
        let had_scheduled = !pending_cancels.is_empty() || !failed_scheduled.is_empty();
        for item in pending_cancels.iter().chain(failed_scheduled.iter()) {
            let _ = core.checked(core.store.save_scheduled_message(item));
        }
        if had_scheduled {
            emit_scheduled(&core, None);
        }
        let mut cancel_queue_failed = false;
        for item in &pending_cancels {
            let kind = crate::storage::OfflineActionKind::CancelScheduled {
                message_id: item.id.clone(),
                reveal_key_id: item.reveal_key_id.clone(),
            };
            cancel_queue_failed |= core
                .checked(core.store.enqueue_offline_action(&chat, &kind, now()))
                .is_none();
        }
        if !failed_scheduled.is_empty() || cancel_queue_failed {
            let failed = failed_scheduled.len()
                + usize::from(cancel_queue_failed) * pending_cancels.len();
            let noun = if failed == 1 { "1 scheduled message" } else { "scheduled messages" };
            core.error(
                Some(chat.clone()),
                format!("Chat deleted locally, but {noun} couldn't be canceled and may still send."),
            );
        }
        let toast = "Chat deleted locally — will sync when connected";
        let delete_kind = crate::storage::OfflineActionKind::DeleteChat;
        let Some(client) = online_client else {
            if !queue_offline_action_with_range(&core, &chat, &delete_kind, range.as_ref(), toast) {
                offline(&core, &chat, "delete the chat on your other devices");
            }
            return;
        };
        let result = async {
            let address = jid_of(chat.as_str())?;
            let wa_range = range.as_ref().map(|r| to_wa_message_range(&address, r));
            client.chat_actions().delete_chat(&address, true, wa_range).await.map_err(|e| e.to_string())
        }
        .await;
        match result {
            Ok(()) if !pending_cancels.is_empty() && !cancel_queue_failed => {
                core.emit(BackendEvent::Toast { message: toast.to_owned(), is_error: false });
            }
            Ok(()) => {}
            Err(error) => {
                if is_transient_offline_error(&error) && queue_offline_action_with_range(&core, &chat, &delete_kind, range.as_ref(), toast) {
                    return;
                }
                tracing::warn!(error = %error, "remote action failed");
                core.error(
                    Some(chat),
                    errors::friendly_action_error("Couldn't delete the chat. Try again.", &error),
                );
            }
        }
    }
}

pub async fn set_typing(client: Arc<Client>, chat: ChatId, state: PresenceState) {
    let Ok(address) = jid_of(chat.as_str()) else {
        return;
    };
    let chatstate = client.chatstate();
    let result = match state {
        PresenceState::Composing => chatstate.send_composing(&address).await,
        PresenceState::Recording => chatstate.send_recording(&address).await,
        _ => chatstate.send_paused(&address).await,
    };
    if let Err(error) = result {
        tracing::debug!(%error, "chat state not sent");
    }
}

pub async fn set_online(client: Arc<Client>, online: bool) {
    let presence = client.presence();
    let result = if online {
        presence.set_available().await
    } else {
        presence.set_unavailable().await
    };
    if let Err(error) = result {
        tracing::debug!(%error, "presence not sent");
    }
}

pub async fn subscribe_presence(client: Arc<Client>, chat: ChatId) {
    if jid::kind_of(chat.as_str()) != ChatKind::Direct {
        return;
    }
    if let Ok(address) = jid_of(chat.as_str())
        && let Err(error) = client.presence().subscribe(address).await
    {
        tracing::debug!(%error, "presence subscription failed");
    }
}
