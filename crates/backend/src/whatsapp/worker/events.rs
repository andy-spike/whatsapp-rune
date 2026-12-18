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
    loop {
        let event = tokio::select! {
            biased;
            drain = &mut stop => {
                if drain.unwrap_or(false) {
                    while let Ok(event) = events.try_recv() {
                        learn_identities(&core, &client, &event).await;
                        let _ = process_event(&core, event).await;
                    }
                }
                break;
            }
            event = events.recv() => event,
            () = tokio::time::sleep(SYNC_IDLE), if sync_phase == SyncPhase::Syncing => {
                let (next, effects) = step_history_sync(sync_phase, SyncEvent::IdleTimeout);
                sync_phase = next;
                for effect in effects {
                    if let SyncEffect::EmitConnectedIfLoggedIn = effect
                        && client.is_logged_in()
                    {
                        core.emit(BackendEvent::ConnectionChanged(ConnectionState::Connected));
                    }
                }
                continue;
            }
        };
        let Some(event) = event else { break };
        learn_identities(&core, &client, &event).await;
        let results = process_event(&core, event).await;
        for signal in results {
            if let Signal::Syncing { done } = signal {
                let (next, effects) =
                    step_history_sync(sync_phase, SyncEvent::Progress { done });
                sync_phase = next;
                for effect in effects {
                    match effect {
                        SyncEffect::EmitConnected => {
                            core.emit(BackendEvent::ConnectionChanged(
                                ConnectionState::Connected,
                            ));
                        }
                        SyncEffect::EmitConnectedIfLoggedIn => {
                            if client.is_logged_in() {
                                core.emit(BackendEvent::ConnectionChanged(
                                    ConnectionState::Connected,
                                ));
                            }
                        }
                        SyncEffect::RefreshAvatars => {
                            let _ = signals.send((generation, Signal::RefreshAvatars));
                        }
                    }
                }
            } else if signals.send((generation, signal)).is_err() {
                return;
            }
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

pub(super) async fn process_event(core: &Arc<Core>, event: Arc<Event>) -> Vec<Signal> {
    if matches!(&*event, Event::HistorySync(_)) {
        let core = core.clone();
        tokio::task::spawn_blocking(move || ingest::handle(&core, &event))
            .await
            .unwrap_or_else(|error| {
                tracing::error!(%error, "history sync ingestion failed");
                Vec::new()
            })
    } else {
        ingest::handle(core, &event)
    }
}

