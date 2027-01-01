use super::*;
use whatsapp_rust::pair_code::CompanionOs;

#[cfg(test)]
pub(super) fn app_state_sync_after_session_end(
    current: AppStateSyncHealth,
    drain: bool,
    pump_timed_out: bool,
) -> AppStateSyncHealth {
    step_app_state_sync(
        current,
        AppStateSyncEvent::SessionEnded {
            drain,
            pump_timed_out,
        },
    )
    .0
}

pub(super) struct Session {
    pub(super) client: Arc<Client>,
    pub(super) handle: whatsapp_rust::bot::BotHandle,
    pub(super) stop: oneshot::Sender<bool>,
    pub(super) pump: JoinHandle<()>,
    pub(super) outbox: mpsc::UnboundedSender<Job>,
    pub(super) outbox_task: JoinHandle<()>,
    pub(super) replay: SessionReplay,
}

pub(super) enum StartSessionResult {
    Started {
        session: Session,
        account_switched: bool,
    },
    AccountSwitchRequired {
        pn: Option<String>,
        lid: Option<String>,
        prompt: AccountSwitchPrompt,
    },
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
) -> Result<StartSessionResult, String> {
    match core.store.get_wipe_flags() {
        Ok(flags) if !flags.any() => {}
        Ok(_) => {
            core.set_quarantined(true);
            return Err(
                "Could not finish erasing previous account data. Check disk permissions and try again."
                    .to_owned(),
            );
        }
        Err(_) => {
            core.set_quarantined(true);
            return Err("Could not verify local account state".to_owned());
        }
    }
    if let Some(parent) = session_db.parent() {
        crate::domain::platform_fs::create_private_dir(parent).map_err(|e| e.to_string())?;
    }
    let path = session_db
        .to_str()
        .ok_or("The session path is not valid UTF-8")?;
    let store = SqliteStore::open(path).await.map_err(|e| e.to_string())?;
    crate::domain::platform_fs::restrict_database_files(session_db);
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let history_client = Arc::new(std::sync::OnceLock::new());
    let bot = Bot::builder()
        .with_backend(store)
        .with_device_props(device_props())
        .with_event_handler(Forward(event_tx, core.clone()))
        .with_inbound_durability_hook(Durable { core: core.clone() })
        .with_history_sync_durability_hook(HistoryDurable {
            core: core.clone(),
            client: history_client.clone(),
        })
        .build()
        .await
        .map_err(|e| e.to_string())?;
    let client = bot.client();
    let _ = history_client.set(Arc::downgrade(&client));
    let pn = client.pn();
    let lid = client.lid();
    let mut account_switched = false;
    if pn.is_some() || lid.is_some() {
        match core.account_owner_mismatch(pn.as_ref(), lid.as_ref()) {
            Err(()) => {
                core.set_quarantined(true);
                drop(bot);
                return Err("Could not verify local account owner".to_owned());
            }
            Ok(Some(prompt)) => {
                core.set_quarantined(true);
                let pn_str = pn
                    .as_ref()
                    .map(Jid::to_non_ad_string)
                    .filter(|s| !s.is_empty());
                let lid_str = lid
                    .as_ref()
                    .map(Jid::to_non_ad_string)
                    .filter(|s| !s.is_empty());
                drop(bot);
                return Ok(StartSessionResult::AccountSwitchRequired {
                    pn: pn_str,
                    lid: lid_str,
                    prompt,
                });
            }
            Ok(None) => match core.ensure_account_owner(pn.as_ref(), lid.as_ref()) {
                super::core::AccountOwnerOutcome::WipeFailed => {
                    core.set_quarantined(true);
                    drop(bot);
                    return Err("Could not erase previous account data".to_owned());
                }
                super::core::AccountOwnerOutcome::Switched => account_switched = true,
                super::core::AccountOwnerOutcome::Matched => {}
            },
        }
    }
    if !core.try_clear_quarantine() || core.is_quarantined() {
        drop(bot);
        return Err(
            "Could not finish erasing previous account data. Check disk permissions and try again."
                .to_owned(),
        );
    }
    core.reset_linking();

    tracing::info!("starting WhatsApp connection");
    let (stop, stop_rx) = oneshot::channel();
    let session_epoch = core.wipe_epoch();
    let pump = tokio::spawn(pump(
        core.clone(),
        client.clone(),
        event_rx,
        stop_rx,
        generation,
        session_epoch,
        signals,
    ));
    let (outbox, mut jobs) = mpsc::unbounded_channel::<Job>();
    let outbox_task = tokio::spawn(async move {
        while let Some(job) = jobs.recv().await {
            job.await;
        }
    });
    Ok(StartSessionResult::Started {
        session: Session {
            handle: bot.spawn(),
            client,
            stop,
            pump,
            outbox,
            outbox_task,
            replay: SessionReplay::Ready,
        },
        account_switched,
    })
}

impl Worker {
    pub(super) fn client(&self) -> Option<Arc<Client>> {
        self.session.as_ref().map(|s| s.client.clone())
    }

    pub(super) fn apply_session_failed(&mut self, reason: String) {
        let (next, effects) = step_worker(self.lifecycle, WorkerEvent::SessionFailed { reason });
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
        if !self.ensure_wipe_cleared_before_connect().await {
            return;
        }
        self.generation += 1;
        let started = start_session(
            &self.core,
            &self.session_db,
            self.generation,
            self.signals.clone(),
        );
        match started.await {
            Ok(StartSessionResult::Started {
                session,
                account_switched,
            }) => {
                if account_switched {
                    self.emit_logged_out_events();
                    self.clear_session_caches();
                    let pn = session.client.pn();
                    let lid = session.client.lid();
                    if pn.is_some() || lid.is_some() {
                        self.core.set_own(pn.as_ref(), lid.as_ref());
                    }
                }
                let linked = session.client.pn().is_some();
                *lock(&self.active_session) =
                    Some((session.client.clone(), session.outbox.clone()));
                self.session = Some(session);
                self.apply_app_state_sync_event(AppStateSyncEvent::SessionStarted);
                let (next, effects) =
                    step_worker(self.lifecycle, WorkerEvent::SessionStarted { linked });
                self.lifecycle = next;
                for effect in effects {
                    if let WorkerEffect::EmitConnection(state) = effect {
                        self.core.emit(BackendEvent::ConnectionChanged(state));
                    }
                }
            }
            Ok(StartSessionResult::AccountSwitchRequired { pn, lid, prompt }) => {
                self.pending_account_switch = Some((pn, lid));
                self.lifecycle = WorkerPhase::Idle;
                self.core
                    .emit(BackendEvent::ConnectionChanged(ConnectionState::Unlinked));
                self.core
                    .emit(BackendEvent::AccountSwitchConfirmRequired(prompt));
            }
            Err(error) => {
                tracing::warn!(error = %error, "could not start WhatsApp session");
                self.apply_session_failed(error);
            }
        }
    }

    pub(super) fn requeue_or_fail_inflight_sends(&self) {
        let stuck_sending: Vec<(String, ChatId)> = lock(&self.core.sending).drain().collect();
        if self.core.is_quarantined() {
            return;
        }
        for (raw_id, chat) in stuck_sending {
            let chat = self.core.resolve_merged(&chat);
            let id = MessageId::new(raw_id);
            let Some(message) = self.core.get_message(&chat, &id) else {
                continue;
            };
            if message.deleted || message.receipt != crate::domain::ReceiptState::Pending {
                continue;
            }
            if self.core.is_uploading(id.as_str()) {
                lock(&self.core.sending).insert(id.0, chat);
                continue;
            }
            if matches!(
                self.core
                    .checked(self.core.store.get_raw_message(&chat, &id)),
                Some(Some(raw)) if !raw.is_empty()
            ) {
                let kind = crate::storage::OfflineActionKind::SendMessage {
                    message_id: id.clone(),
                    handed_to_socket: true,
                };
                if self
                    .core
                    .checked(
                        self.core
                            .store
                            .enqueue_offline_action(&chat, &kind, core::now()),
                    )
                    .is_none()
                {
                    self.core.finish_interactive_response(&id, false);
                    self.core
                        .receipts(&chat, &[id], crate::domain::ReceiptState::Failed);
                }
            } else {
                self.core.finish_interactive_response(&id, false);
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
        *lock(&self.active_session) = None;
        let Some(session) = self.session.take() else {
            self.tasks.shutdown().await;
            self.requeue_or_fail_inflight_sends();
            if !self.core.is_quarantined() {
                ingest::fail_pending_actions_on_disconnect(&self.core);
            }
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
        self.requeue_or_fail_inflight_sends();
        if !self.core.is_quarantined() {
            ingest::fail_pending_actions_on_disconnect(&self.core);
        }
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, handle.shutdown())
            .await
            .is_err()
        {
            tracing::warn!("WhatsApp client did not shut down in time");
        }
        drop(client);
        let _ = stop.send(drain);
        let pump_timed_out = tokio::time::timeout(SHUTDOWN_TIMEOUT, &mut pump)
            .await
            .is_err();
        if pump_timed_out {
            tracing::warn!("event pump did not finish saving queued events in time");
            pump.abort();
        }
        let (next_sync, sync_effects) = step_app_state_sync(
            self.app_state_sync,
            AppStateSyncEvent::SessionEnded {
                drain,
                pump_timed_out,
            },
        );
        self.app_state_sync = next_sync;
        for effect in sync_effects {
            if let AppStateSyncEffect::PersistNeedsResync(needs) = effect {
                let _ = self
                    .core
                    .checked(self.core.store.set_app_state_needs_resync(needs));
            }
        }
    }

    pub(super) fn apply_app_state_sync_event(&mut self, event: AppStateSyncEvent) {
        let (next_sync, sync_effects) = step_app_state_sync(self.app_state_sync, event);
        self.app_state_sync = next_sync;
        for effect in sync_effects {
            if let AppStateSyncEffect::PersistNeedsResync(needs) = effect {
                let _ = self
                    .core
                    .checked(self.core.store.set_app_state_needs_resync(needs));
            }
        }
    }
}
