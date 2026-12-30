use super::*;

pub(super) struct Forward(pub(super) mpsc::UnboundedSender<Arc<Event>>, pub(super) Arc<Core>);

fn is_app_state_event(event: &Event) -> bool {
    matches!(
        event,
        Event::PinUpdate(_)
            | Event::MuteUpdate(_)
            | Event::ArchiveUpdate(_)
            | Event::LockChatUpdate(_)
            | Event::FavoritesUpdate(_)
            | Event::QuickReplyUpdate(_)
            | Event::LabelEditUpdate(_)
            | Event::LabelAssociationUpdate(_)
            | Event::MessageLabelAssociationUpdate(_)
            | Event::ChatThemeUpdate(_)
            | Event::MarkChatAsReadUpdate(_)
            | Event::StarUpdate(_)
            | Event::DeleteMessageForMeUpdate(_)
            | Event::DeleteChatUpdate(_)
            | Event::ClearChatUpdate(_)
            | Event::ContactUpdate(_)
            | Event::ContactRemoved(_)
            | Event::ContactNumberChanged(_)
            | Event::DisableLinkPreviewsUpdate(_)
            | Event::UnarchiveChatsSettingUpdate(_)
            | Event::FavoriteStickerUpdate(_)
            | Event::RemoveRecentStickerUpdate(_)
            | Event::DisappearingModeChanged(_)
            | Event::UserStatusMuteUpdate(_)
            | Event::StatusPrivacyUpdate(_)
            | Event::SelfPushNameUpdated(_)
            | Event::UsernameSet(_)
            | Event::UsernameDelete(_)
            | Event::OwnUsernameUpdate(_)
            | Event::UserAboutUpdate(_)
    )
}

pub(super) async fn pump(
    core: Arc<Core>,
    client: Arc<Client>,
    mut events: mpsc::UnboundedReceiver<Arc<Event>>,
    mut stop: oneshot::Receiver<bool>,
    generation: u64,
    session_epoch: u64,
    signals: mpsc::UnboundedSender<(u64, Signal)>,
) {
    let mut sync_phase = SyncPhase::Idle;
    let mut sync_deadline: Option<tokio::time::Instant> = None;
    loop {
        let deadline = sync_deadline;
        let idle = async move {
            match deadline {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None => std::future::pending::<()>().await,
            }
        };
        let event = tokio::select! {
            biased;
            drain = &mut stop => {
                if drain.unwrap_or(false) {
                    while let Ok(event) = events.try_recv() {
                        if core.is_fenced(session_epoch) {
                            break;
                        }
                        if !matches!(&*event, Event::PairSuccess(_)) {
                            learn_identities(&core, &client, &event, session_epoch).await;
                        }
                        if core.is_fenced(session_epoch) {
                            break;
                        }
                        let _ = process_event(&core, event).await;
                        if core.is_fenced(session_epoch) {
                            break;
                        }
                    }
                }
                break;
            }
            event = events.recv() => event,
            () = idle => {
                apply_sync(
                    &mut sync_phase,
                    &mut sync_deadline,
                    SyncEvent::IdleTimeout,
                    &core,
                    &client,
                    &signals,
                    generation,
                );
                continue;
            }
        };
        let Some(event) = event else { break };
        if core.is_quarantined() {
            if core.wipe_epoch() != session_epoch {
                break;
            }
            if matches!(&*event, Event::PairSuccess(_)) {
                for signal in ingest::handle(&core, &event) {
                    let _ = signals.send((generation, signal));
                }
                return;
            }
            continue;
        }
        if !matches!(&*event, Event::PairSuccess(_)) {
            learn_identities(&core, &client, &event, session_epoch).await;
        }
        if core.is_quarantined() {
            if core.wipe_epoch() != session_epoch {
                break;
            }
            continue;
        }
        let results = process_event(&core, event).await;
        for signal in results {
            match signal {
                Signal::AccountSwitchConfirmRequired { .. } => {
                    let _ = signals.send((generation, signal));
                    return;
                }
                Signal::Paired => apply_sync(
                    &mut sync_phase,
                    &mut sync_deadline,
                    SyncEvent::Paired,
                    &core,
                    &client,
                    &signals,
                    generation,
                ),
                Signal::Connected => {
                    apply_sync(
                        &mut sync_phase,
                        &mut sync_deadline,
                        SyncEvent::Connected,
                        &core,
                        &client,
                        &signals,
                        generation,
                    );
                    spawn_connect_clock_sync(core.clone(), client.clone(), session_epoch);
                    if signals.send((generation, Signal::Connected)).is_err() {
                        return;
                    }
                }
                Signal::Disconnected => {
                    apply_sync(
                        &mut sync_phase,
                        &mut sync_deadline,
                        SyncEvent::Disconnected,
                        &core,
                        &client,
                        &signals,
                        generation,
                    );
                    if signals.send((generation, Signal::Disconnected)).is_err() {
                        return;
                    }
                }
                Signal::OfflineSyncCompleted => apply_sync(
                    &mut sync_phase,
                    &mut sync_deadline,
                    SyncEvent::OfflineSyncCompleted,
                    &core,
                    &client,
                    &signals,
                    generation,
                ),
                Signal::Syncing { done, has_chats } => apply_sync(
                    &mut sync_phase,
                    &mut sync_deadline,
                    SyncEvent::Progress { done, has_chats },
                    &core,
                    &client,
                    &signals,
                    generation,
                ),
                signal => {
                    if signals.send((generation, signal)).is_err() {
                        return;
                    }
                    if core.is_quarantined() {
                        return;
                    }
                }
            }
        }
    }
}

fn apply_sync(
    phase: &mut SyncPhase,
    deadline: &mut Option<tokio::time::Instant>,
    event: SyncEvent,
    core: &Core,
    client: &Client,
    signals: &mpsc::UnboundedSender<(u64, Signal)>,
    generation: u64,
) {
    let previous = *phase;
    let (next, effects) = step_history_sync(previous, event);
    *phase = next;
    for effect in effects {
        run_sync_effect(effect, core, client, signals, generation);
    }
    match next.idle_timeout() {
        None => *deadline = None,
        Some(timeout) => {
            let restart = matches!(event, SyncEvent::Paired | SyncEvent::Progress { .. })
                || (previous != SyncPhase::AwaitingInitialSync
                    && next == SyncPhase::AwaitingInitialSync);
            if restart || deadline.is_none() {
                *deadline = Some(tokio::time::Instant::now() + timeout);
            }
        }
    }
}

fn run_sync_effect(
    effect: SyncEffect,
    core: &Core,
    client: &Client,
    signals: &mpsc::UnboundedSender<(u64, Signal)>,
    generation: u64,
) {
    match effect {
        SyncEffect::EmitSyncingInitial => {
            core.emit(BackendEvent::ConnectionChanged(ConnectionState::Syncing {
                progress: None,
            }));
        }
        SyncEffect::EmitConnected => {
            core.emit(BackendEvent::ConnectionChanged(ConnectionState::Connected));
        }
        SyncEffect::EmitConnectedIfLoggedIn => {
            if client.is_logged_in() {
                core.emit(BackendEvent::ConnectionChanged(ConnectionState::Connected));
            }
        }
        SyncEffect::RefreshAvatars => {
            let _ = signals.send((generation, Signal::RefreshAvatars));
        }
    }
}

impl EventHandler for Forward {
    fn handle_event(&self, event: Arc<Event>) {
        if let Event::PairSuccess(paired) = &*event
            && !self.1.is_quarantined()
            && matches!(
                self.1.account_owner_mismatch(Some(&paired.id), Some(&paired.lid)),
                Ok(Some(_)) | Err(())
            )
        {
            self.1.set_quarantined(true);
        }
        if self.0.send(event).is_err() {
            tracing::warn!("dropped a WhatsApp event because the event pump has stopped");
        }
    }
}

pub(crate) fn extract_iq_server_timestamp(
    node: &whatsapp_rust::wacore_binary::NodeRef<'_>,
) -> Option<i64> {
    node.attrs()
        .optional_string("t")
        .and_then(|s| s.parse::<i64>().ok())
}

pub(super) fn spawn_connect_clock_sync(core: Arc<Core>, client: Arc<Client>, epoch: u64) {
    if core.is_fenced(epoch) {
        return;
    }
    tokio::spawn(async move {
        use whatsapp_rust::wacore::iq::spec::IqSpec;
        if core.is_fenced(epoch) {
            return;
        }
        let query = whatsapp_rust::wacore::iq::keepalive::KeepaliveSpec::with_timeout(
            Duration::from_secs(10),
        )
        .build_iq();
        match client.send_iq(query).await {
            Ok(response_node) => {
                if !core.is_fenced(epoch)
                    && let Some(ts) = extract_iq_server_timestamp(response_node.get())
                {
                    core.observe_authoritative_server_timestamp(ts);
                }
            }
            Err(error) => {
                tracing::debug!(%error, "initial connect clock sync iq failed");
            }
        }
    });
}

fn observe_event_clock(core: &Core, event: &Event) {
    match event {
        Event::ServerAck(ack) => {
            if let Some(ts) = ack.timestamp {
                core.observe_authoritative_server_timestamp(ts.as_secs());
            }
        }
        Event::Messages(batch)
            if matches!(
                batch.origin,
                whatsapp_rust::types::events::BatchOrigin::Live
            ) =>
        {
            for inbound in batch.iter() {
                if inbound.info.unavailable_request_id.is_some() {
                    continue;
                }
                core.observe_live_timestamp(inbound.info.timestamp.as_secs());
            }
        }
        Event::Receipt(receipt) if !receipt.offline => {
            let ts = receipt.timestamp.as_secs();
            if ts > 0 {
                core.observe_live_timestamp(ts);
            }
        }
        _ => {}
    }
}

pub(super) async fn process_event(core: &Arc<Core>, event: Arc<Event>) -> Vec<Signal> {
    if core.is_quarantined() {
        return Vec::new();
    }
    observe_event_clock(core, &event);
    if matches!(&*event, Event::HistorySync(_)) {
        let core = core.clone();
        tokio::task::spawn_blocking(move || {
            let Some((epoch, _db_guard)) = core.begin_blocking_db_work() else {
                return Vec::new();
            };
            if core.is_fenced(epoch) {
                return Vec::new();
            }
            ingest::handle(&core, &event)
        })
        .await
        .unwrap_or_else(|error| {
            tracing::error!(%error, "history sync ingestion failed");
            Vec::new()
        })
    } else {
        let is_app_state = is_app_state_event(&event);
        let (mut signals, had_failure) =
            core.scope_storage_failures(|| ingest::handle(core, &event));
        if had_failure && is_app_state {
            signals.push(Signal::AppStateStorageFailed);
        }
        signals
    }
}
