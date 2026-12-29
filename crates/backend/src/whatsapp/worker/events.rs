use super::*;

pub(super) struct Forward(pub(super) mpsc::UnboundedSender<Arc<Event>>);

pub(super) async fn pump(
    core: Arc<Core>,
    client: Arc<Client>,
    mut events: mpsc::UnboundedReceiver<Arc<Event>>,
    mut stop: oneshot::Receiver<bool>,
    generation: u64,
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
                        if core.is_quarantined() {
                            break;
                        }
                        if !matches!(&*event, Event::PairSuccess(_)) {
                            learn_identities(&core, &client, &event).await;
                        }
                        if core.is_quarantined() {
                            break;
                        }
                        let _ = process_event(&core, event).await;
                        if core.is_quarantined() {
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
            break;
        }
        if !matches!(&*event, Event::PairSuccess(_)) {
            learn_identities(&core, &client, &event).await;
        }
        if core.is_quarantined() {
            break;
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
        if self.0.send(event).is_err() {
            tracing::warn!("dropped a WhatsApp event because the event pump has stopped");
        }
    }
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
            let Some((epoch, _guard)) = core.begin_history_import() else {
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
        ingest::handle(core, &event)
    }
}
