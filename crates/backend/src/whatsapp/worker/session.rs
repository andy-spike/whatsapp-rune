use super::*;
use whatsapp_rust::pair_code::CompanionOs;

pub(super) struct Session {
    pub(super) client: Arc<Client>,
    pub(super) handle: whatsapp_rust::bot::BotHandle,
    pub(super) stop: oneshot::Sender<bool>,
    pub(super) pump: JoinHandle<()>,
    pub(super) outbox: mpsc::UnboundedSender<Job>,
    pub(super) outbox_task: JoinHandle<()>,
    pub(super) started_at: i64,
    pub(super) replay: SessionReplay,
}

fn platform_os() -> &'static str {
    let os = match std::env::consts::OS {
        "macos" => CompanionOs::MacOs,
        "windows" => CompanionOs::Windows,
        "android" => CompanionOs::Android,
        "ios" => CompanionOs::Ios,
        _ => CompanionOs::Linux,
    };
    os.wire_str()
}

pub(super) fn device_props() -> DevicePropsOverride {
    DevicePropsOverride::new()
        .with_os(platform_os())
        .with_platform_type(PlatformType::UWP)
        .with_require_full_sync(true)
        .with_history_sync_config(
            default_history_sync_config()
                .with_full_sync_days_limit(365)
                .with_on_demand_ready(true)
                .with_complete_on_demand_ready(true),
        )
}

pub(super) fn remove_session_files(path: &Path) {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        if let Err(error) = std::fs::remove_file(&file)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, "could not remove the session database");
        }
    }
}

pub(super) async fn start_session(
    core: &Arc<Core>,
    session_db: &Path,
    generation: u64,
    signals: mpsc::UnboundedSender<(u64, Signal)>,
) -> Result<Session, String> {
    let started_at = super::core::now();
    if let Some(parent) = session_db.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let path = session_db
        .to_str()
        .ok_or("The session path is not valid UTF-8")?;
    let store = SqliteStore::open(path).await.map_err(|e| e.to_string())?;
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let bot = Bot::builder()
        .with_backend(store)
        .with_device_props(device_props())
        .with_event_handler(Forward(event_tx))
        .with_inbound_durability_hook(Durable { core: core.clone() })
        .with_history_sync_durability_hook(HistoryDurable { core: core.clone() })
        .build()
        .await
        .map_err(|e| e.to_string())?;
    let client = bot.client();
    core.set_own(client.pn().as_ref(), client.lid().as_ref());
    core.reset_linking();

    let (stop, stop_rx) = oneshot::channel();
    let pump = tokio::spawn(pump(
        core.clone(),
        client.clone(),
        event_rx,
        stop_rx,
        generation,
        signals,
    ));
    let (outbox, mut jobs) = mpsc::unbounded_channel::<Job>();
    let outbox_task = tokio::spawn(async move {
        while let Some(job) = jobs.recv().await {
            job.await;
        }
    });
    Ok(Session {
        handle: bot.spawn(),
        client,
        stop,
        pump,
        outbox,
        outbox_task,
        started_at,
        replay: SessionReplay::Fresh,
    })
}

impl Worker {
    pub(super) fn client(&self) -> Option<Arc<Client>> {
        self.session.as_ref().map(|s| s.client.clone())
    }

    pub(super) async fn connect(&mut self) {
        let (next, effects) = step_worker(self.lifecycle, WorkerEvent::ConnectRequested);
        self.lifecycle = next;
        let mut start = false;
        for effect in effects {
            match effect {
                WorkerEffect::StopSession { drain } => {
                    if self.session.is_some() {
                        self.end_session(drain).await;
                    }
                }
                WorkerEffect::EmitConnection(state) => {
                    self.core.emit(BackendEvent::ConnectionChanged(state));
                }
                WorkerEffect::StartSession => start = true,
                _ => {}
            }
        }
        if !start {
            return;
        }
        if let Some(done) = self.startup_housekeeping.take() {
            let _ = done.await;
        }
        self.generation += 1;
        let started = start_session(
            &self.core,
            &self.session_db,
            self.generation,
            self.signals.clone(),
        );
        match started.await {
            Ok(session) => {
                let linked = session.client.pn().is_some();
                self.session = Some(session);
                let (next, effects) =
                    step_worker(self.lifecycle, WorkerEvent::SessionStarted { linked });
                self.lifecycle = next;
                for effect in effects {
                    if let WorkerEffect::EmitConnection(state) = effect {
                        self.core.emit(BackendEvent::ConnectionChanged(state));
                    }
                }
            }
            Err(error) => {
                tracing::warn!(error = %error, "could not start WhatsApp session");
                let (next, effects) =
                    step_worker(self.lifecycle, WorkerEvent::SessionFailed { reason: error });
                self.lifecycle = next;
                for effect in effects {
                    match effect {
                        WorkerEffect::EmitConnection(state) => {
                            self.core.emit(BackendEvent::ConnectionChanged(state));
                        }
                        WorkerEffect::EmitError(message) => self.core.error(None, message),
                        _ => {}
                    }
                }
            }
        }
    }

    pub(super) fn fail_inflight_sends(&self) {
        let stuck_sending: Vec<(String, ChatId)> = lock(&self.core.sending).drain().collect();
        for (raw_id, chat) in stuck_sending {
            let chat = self.core.resolve_merged(&chat);
            let id = MessageId::new(raw_id);
            if self
                .core
                .get_message(&chat, &id)
                .is_some_and(|m| m.receipt == crate::domain::ReceiptState::Pending)
            {
                self.core
                    .receipts(&chat, &[id], crate::domain::ReceiptState::Failed);
            }
        }
    }

    pub(super) async fn end_session(&mut self, drain: bool) {
        self.voip.shutdown(&self.core).await;
        for call_id in self.core.take_all_incoming_calls() {
            self.core.emit(BackendEvent::IncomingCallEnded {
                call_id,
                reason: "disconnected".to_owned(),
            });
        }
        self.core.linking_event(LinkingEvent::SessionEnded);
        let Some(session) = self.session.take() else {
            self.tasks.shutdown().await;
            self.fail_inflight_sends();
            self.fail_inflight_remote_history();
            return;
        };
        let Session {
            client,
            handle,
            stop,
            mut pump,
            outbox,
            mut outbox_task,
            ..
        } = session;
        self.tasks.shutdown().await;
        self.fail_inflight_remote_history();
        let stuck_downloads: Vec<(ChatId, MessageId)> = lock(&self.downloads).drain().collect();
        for (chat, id) in stuck_downloads {
            let chat = self.core.resolve_merged(&chat);
            let _ = self.core.checked(self.core.store.update_media(
                &chat,
                &id,
                &crate::domain::MediaStatus::NotDownloaded,
                None,
                None,
            ));
            if let Some(msg) = self.core.get_message(&chat, &id)
                && let Some(media) = msg.kind.media().cloned()
            {
                self.core.emit(BackendEvent::MediaUpdated {
                    chat,
                    message_id: id,
                    media,
                });
            }
        }
        lock(&self.avatar_checked).clear();
        lock(&self.avatar_in_flight).clear();
        lock(&self.group_info_in_flight).clear();
        lock(&self.status_downloads).clear();
        drop(outbox);
        if !drain
            || tokio::time::timeout(OUTBOX_DRAIN_TIMEOUT, &mut outbox_task)
                .await
                .is_err()
        {
            outbox_task.abort();
        }
        self.fail_inflight_sends();
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, handle.shutdown())
            .await
            .is_err()
        {
            tracing::warn!("WhatsApp client did not shut down in time");
        }
        drop(client);
        let _ = stop.send(drain);
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, &mut pump)
            .await
            .is_err()
        {
            tracing::warn!("event pump did not finish saving queued events in time");
            pump.abort();
        }
    }

    fn cancel_exports(&self) {
        let mut cancels = lock(&self.export_cancels);
        for cancel in cancels.values() {
            cancel.store(true, Ordering::Release);
        }
        cancels.clear();
    }

    pub(super) async fn logged_out(&mut self) {
        self.cancel_exports();
        let (next, effects) = step_worker(self.lifecycle, WorkerEvent::LoggedOut);
        self.lifecycle = next;
        for effect in effects {
            match effect {
                WorkerEffect::StopSession { drain } => self.end_session(drain).await,
                WorkerEffect::RemoveSessionFiles => remove_session_files(&self.session_db),
                WorkerEffect::WipeCore => {
                    clear_drafts(&self.draft_writes);
                    self.core.wipe();
                }
                WorkerEffect::ClearOpenChat => self.open_chat = None,
                WorkerEffect::EmitLoggedOut => self.core.emit(BackendEvent::LoggedOut),
                WorkerEffect::EmitAuthNone => {
                    self.core.emit(BackendEvent::Auth(AuthPrompt::None));
                }
                WorkerEffect::EmitConnection(state) => {
                    self.core.emit(BackendEvent::ConnectionChanged(state));
                }
                _ => {}
            }
        }
    }

    pub(super) async fn logout(&mut self) {
        const LOGOUT_SERVER_TIMEOUT: Duration = Duration::from_secs(5);
        let removed = match &self.session {
            Some(session) => tokio::time::timeout(LOGOUT_SERVER_TIMEOUT, session.client.logout())
                .await
                .is_ok_and(|report| {
                    matches!(
                        report.deregistration,
                        whatsapp_rust::DeregistrationOutcome::Confirmed
                    )
                }),
            None => false,
        };
        self.logged_out().await;
        if !removed {
            self.core.error(
                None,
                "Logged out here. Also remove this device under Linked devices on your phone.",
            );
        }
    }
}
