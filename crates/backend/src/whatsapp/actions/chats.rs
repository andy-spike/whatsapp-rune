use super::*;

pub async fn clear_chat(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    delete_starred: bool,
) {
    let chat = core.resolve_merged(&chat);
    super::ingest::remove_chat(&core, &chat, now(), true, delete_starred);
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        offline(&core, &chat, "clear the chat on your other devices");
        return;
    };
    run_remote(&core, Some(client), &chat, "clear the chat", |client| {
        let chat = chat.clone();
        async move {
            let options = ClearChatOptions::default().with_starred_messages(
                if delete_starred {
                    StarredMessages::Delete
                } else {
                    StarredMessages::Keep
                },
            );
            client
                .chat_actions()
                .clear_chat_with_options(&jid_of(chat.as_str())?, options, None)
                .await
                .map_err(|e| e.to_string())
        }
    })
    .await;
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

pub fn mark_read_locally(core: &Core, chat: &ChatId) -> Option<PendingReadBatches> {
    let summary = core.get_chat(chat).filter(|c| c.unread_count > 0)?;
    let recent = core
        .checked(core.store.list_messages(chat, None, 200))
        .unwrap_or_default();
    let mut by_sender: PendingReadBatches = Vec::new();
    for message in recent
        .iter()
        .filter(|m| !m.outgoing && m.receipt != ReceiptState::Read)
    {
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
    core.update_chat(chat, |c| {
        c.unread_count = 0;
        true
    });
    Some(by_sender)
}

pub fn mark_read(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    let unread = mark_read_locally(&core, &chat);
    async move {
        let Some(by_sender) = unread else {
            return;
        };
        let chat = core.resolve_merged(&chat);
        let (Some(client), Ok(address)) = (client, jid_of(chat.as_str())) else {
            lock(&core.pending_unreads).remove(&chat);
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
        let sync_ok = match client
            .chat_actions()
            .mark_chat_as_read(&address, true, None)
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
        } else {
            lock(&core.pending_unreads).remove(&chat);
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
    let Some(message) = core
        .get_message(&chat, &id)
        .filter(|m| {
            !m.outgoing
                && !m.deleted
                && matches!(m.kind, MessageKind::Audio { ptt: true, .. })
        })
    else {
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
    core.update_chat(&chat, |c| {
        c.unread_count = c.unread_count.max(1);
        true
    });
    async move {
        let chat = core.resolve_merged(&chat);
        let Some(client) = client else {
            lock(&core.pending_reads).remove(&chat);
            lock(&core.pending_unreads).insert(chat.clone());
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
        } else {
            lock(&core.pending_reads).remove(&chat);
            lock(&core.pending_unreads).insert(chat);
        }
    }
}

pub async fn flush_pending_reads(core: Arc<Core>, client: Arc<Client>) {
    let reads: Vec<(ChatId, PendingReadBatches)> = lock(&core.pending_reads).drain().collect();
    for (raw_chat, batches) in reads {
        let chat = core.resolve_merged(&raw_chat);
        let Ok(address) = jid_of(chat.as_str()) else {
            continue;
        };
        let mut remaining: PendingReadBatches = Vec::new();
        for (sender, ids) in batches {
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
        let sync_ok = client
            .chat_actions()
            .mark_chat_as_read(&address, true, None)
            .await
            .is_ok();
        if !remaining.is_empty() || !sync_ok {
            let chat = core.resolve_merged(&chat);
            merge_pending_reads(&core, chat, remaining);
        }
    }
    let unreads: Vec<ChatId> = lock(&core.pending_unreads).drain().collect();
    for raw_chat in unreads {
        let chat = core.resolve_merged(&raw_chat);
        let Ok(address) = jid_of(chat.as_str()) else {
            continue;
        };
        if client
            .chat_actions()
            .mark_chat_as_read(&address, false, None)
            .await
            .is_err()
        {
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
    core.set_flags(&chat, flags);
    sync_flags(core, client, chat, flags)
}

pub async fn sync_flags(core: Arc<Core>, client: Option<Arc<Client>>, chat: ChatId, flags: ChatFlags) {
    run_remote(&core, client, &chat, "sync the chat setting", |client| {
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
    .await;
}

pub fn favorite_chat_ids(core: &Core) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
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
    core.set_chat_favorite(&chat, favorite);
    async move {
        let Some(client) = client else {
            return;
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
            core.error(
                Some(chat),
                format!("Could not sync favorites: {error}"),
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
    core.set_chat_locked(&chat, locked);
    async move {
        let Some(client) = client else {
            return;
        };
        let result = run_remote(
            &core,
            Some(client),
            &chat,
            "sync the chat lock",
            |client| {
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
            },
        )
        .await;
        let _ = result;
    }
}

pub fn delete_chat(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
) -> impl Future<Output = ()> + Send + 'static {
    let chat = core.resolve_merged(&chat);
    let deleted = core.delete_chat(&chat);
    if deleted {
        core.emit(BackendEvent::ChatRemoved(chat.clone()));
    }
    async move {
        if !deleted {
            return;
        }
        let Some(client) = client else {
            return offline(&core, &chat, "delete the chat on your other devices");
        };
        run_remote(&core, Some(client), &chat, "delete the chat", |client| {
            let chat = chat.clone();
            async move {
                client
                    .chat_actions()
                    .delete_chat(&jid_of(chat.as_str())?, true, None)
                    .await
                    .map_err(|e| e.to_string())
            }
        })
        .await;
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
