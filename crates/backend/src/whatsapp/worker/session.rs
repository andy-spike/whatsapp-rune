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
        completed_pending_wipe: bool,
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
    let pending = match core.store.get_wipe_flags() {
        Ok(flags) => flags,
        Err(_) => {
            core.set_quarantined(true);
            return Err("Could not verify local account state".to_owned());
        }
    };
    let completed_pending_wipe = pending.any();
    if completed_pending_wipe
        && !core::finish_pending_wipe_before_init(
            core.store.as_ref(),
            &core.cache_dir,
            session_db,
        )
    {
        core.set_quarantined(true);
        return Err(
            "Could not finish erasing previous account data. Check disk permissions and try again."
                .to_owned(),
        );
    }
    if let Some(parent) = session_db.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let path = session_db
        .to_str()
        .ok_or("The session path is not valid UTF-8")?;
    let store = SqliteStore::open(path).await.map_err(|e| e.to_string())?;
    crate::domain::platform_fs::restrict_database_files(session_db);
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let bot = Bot::builder()
        .with_backend(store)
        .with_device_props(device_props())
        .with_event_handler(Forward(event_tx, core.clone()))
        .with_inbound_durability_hook(Durable { core: core.clone() })
        .with_history_sync_durability_hook(HistoryDurable { core: core.clone() })
        .build()
        .await
        .map_err(|e| e.to_string())?;
    let client = bot.client();
    let pn = client.pn();
    let lid = client.lid();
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
            Ok(None) => {
                if core.ensure_account_owner(pn.as_ref(), lid.as_ref())
                    == super::core::AccountOwnerOutcome::WipeFailed
                {
                    core.set_quarantined(true);
                    drop(bot);
                    return Err("Could not erase previous account data".to_owned());
                }
                if !completed_pending_wipe && !core.try_clear_quarantine() {
                    drop(bot);
                    return Err(
                        "Could not finish erasing previous account data. Check disk permissions and try again."
                            .to_owned(),
                    );
                }
            }
        }
    } else if !completed_pending_wipe && !core.try_clear_quarantine() {
        drop(bot);
        return Err(
            "Could not finish erasing previous account data. Check disk permissions and try again."
                .to_owned(),
        );
    }
    core.reset_linking();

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
        completed_pending_wipe,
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
        let had_pending_wipe = self.core.store.get_wipe_flags().is_ok_and(|f| f.any());
        let started = start_session(
            &self.core,
            &self.session_db,
            self.generation,
            self.signals.clone(),
        );
        match started.await {
            Ok(StartSessionResult::Started {
                session,
                completed_pending_wipe,
            }) => {
                if completed_pending_wipe {
                    if !self.finalize_completed_wipe().await {
                        let _ = session.stop.send(false);
                        let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, session.handle.shutdown())
                            .await;
                        session.pump.abort();
                        session.outbox_task.abort();
                        self.lifecycle = WorkerPhase::Idle;
                        return;
                    }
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
                if had_pending_wipe
                    && self.core.is_quarantined()
                    && matches!(self.core.store.get_wipe_flags(), Ok(f) if !f.any())
                {
                    let _ = self.finalize_completed_wipe().await;
                }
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

    async fn wait_for_blocking_db_work_before_wipe(&mut self) {
        if let Some(done) = self.startup_housekeeping.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), done).await;
        }
        if let Some(done) = self.startup_reads.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), done).await;
        }
        self.bg_tasks.shutdown().await;
        let core = self.core.clone();
        let drained = tokio::task::spawn_blocking(move || {
            core.wait_for_blocking_db_work(Duration::from_secs(5))
        })
        .await
        .unwrap_or(false);
        if !drained {
            tracing::warn!("timed out waiting for active blocking DB work before wipe");
        }
    }

    pub(super) fn respawn_background_tasks(&mut self) {
        self.offline_outbox = spawn_offline_outbox(&mut self.bg_tasks);
        self.spawn_expiry_scheduler();
        self.spawn_offline_flush_scheduler();
        self.spawn_update_checks(self.update_policy);
        self.spawn_routine_backup_task();
    }

    pub(super) fn respawn_or_init_background_tasks(&mut self) {
        if !self.core.is_startup_initialized() {
            self.offline_outbox = spawn_offline_outbox(&mut self.bg_tasks);
            self.run_startup_initialization();
        } else {
            self.respawn_background_tasks();
        }
    }

    fn emit_logout_failed(&self) {
        self.core.emit(BackendEvent::LogoutFailed {
            message: LOGOUT_WIPE_FAILED_MESSAGE.to_owned(),
        });
    }

    fn emit_logged_out_events(&mut self) {
        self.account_epoch = self.account_epoch.wrapping_add(1);
        self.core.emit(BackendEvent::LoggedOut);
        self.core.emit(BackendEvent::ScheduledMessagesLoaded(Vec::new()));
        self.core.emit(BackendEvent::ChatThemesLoaded(Vec::new()));
    }

    pub(super) async fn finalize_completed_wipe(&mut self) -> bool {
        if !matches!(self.core.store.get_wipe_flags(), Ok(flags) if !flags.any()) {
            self.emit_logout_failed();
            return false;
        }
        self.bg_tasks.shutdown().await;
        self.core.clear_in_memory_account_state();
        self.clear_session_caches();
        self.pending_account_switch = None;
        self.core.reset_and_emit_sanitized_settings();
        if !self.core.try_clear_quarantine() {
            self.offline_outbox = spawn_offline_outbox(&mut self.bg_tasks);
            self.emit_logout_failed();
            return false;
        }
        self.open_chat = None;
        self.emit_logged_out_events();
        self.respawn_or_init_background_tasks();
        true
    }

    pub(super) fn cancel_exports(&self) {
        let mut cancels = lock(&self.export_cancels);
        for cancel in cancels.values() {
            cancel.store(true, Ordering::Release);
        }
        cancels.clear();
    }

    pub(super) async fn user_logout(&mut self) -> bool {
        self.core.fence_for_wipe();
        self.cancel_exports();
        let _ = self.core.checked(self.core.store.begin_logout_wipe());
        let (next, effects) = step_worker(self.lifecycle, WorkerEvent::UserLogout);
        self.lifecycle = next;
        let mut wipe_ok = true;
        for effect in effects {
            match effect {
                WorkerEffect::StopSession { drain } => self.end_session(drain).await,
                WorkerEffect::WipeCore => {
                    clear_drafts(&self.draft_writes);
                    self.wait_for_blocking_db_work_before_wipe().await;
                    wipe_ok = self.core.wipe_with_session(Some(&self.session_db));
                    if !wipe_ok || !self.core.try_clear_quarantine() {
                        self.offline_outbox = spawn_offline_outbox(&mut self.bg_tasks);
                        let (failed_phase, failed_effects) =
                            step_worker(self.lifecycle, WorkerEvent::LogoutWipeFailed);
                        self.lifecycle = failed_phase;
                        for failed_effect in failed_effects {
                            match failed_effect {
                                WorkerEffect::EmitLogoutFailed(message) => {
                                    self.core.emit(BackendEvent::LogoutFailed { message });
                                }
                                WorkerEffect::EmitConnection(state) => {
                                    self.core.emit(BackendEvent::ConnectionChanged(state));
                                }
                                _ => {}
                            }
                        }
                        return false;
                    }
                    self.clear_session_caches();
                }
                WorkerEffect::RemoveSessionFiles => {
                    if wipe_ok {
                        remove_session_files(&self.session_db);
                    }
                }
                WorkerEffect::ClearOpenChat => self.open_chat = None,
                WorkerEffect::EmitLoggedOut => self.emit_logged_out_events(),
                WorkerEffect::EmitAuthNone => {
                    self.core.emit(BackendEvent::Auth(AuthPrompt::None));
                }
                WorkerEffect::EmitConnection(state) => {
                    self.core.emit(BackendEvent::ConnectionChanged(state));
                }
                _ => {}
            }
        }
        if wipe_ok {
            self.respawn_or_init_background_tasks();
        }
        wipe_ok
    }

    pub(super) async fn server_logged_out(&mut self, reason: String, remove_session: bool) {
        let (next, effects) = step_worker(
            self.lifecycle,
            WorkerEvent::ServerLoggedOut {
                reason,
                remove_session,
            },
        );
        self.lifecycle = next;
        for effect in effects {
            match effect {
                WorkerEffect::StopSession { drain } => self.end_session(drain).await,
                WorkerEffect::RemoveSessionFiles => remove_session_files(&self.session_db),
                WorkerEffect::EmitAuthNone => {
                    self.core.emit(BackendEvent::Auth(AuthPrompt::None));
                }
                WorkerEffect::EmitConnection(state) => {
                    self.core.emit(BackendEvent::ConnectionChanged(state));
                }
                WorkerEffect::EmitError(message) => self.core.error(None, message),
                _ => {}
            }
        }
    }

    pub(super) async fn logout(&mut self) {
        const LOGOUT_SERVER_TIMEOUT: Duration = Duration::from_secs(5);
        let _ = self.core.checked(self.core.store.begin_logout_wipe());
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
        let wiped = self.user_logout().await;
        if wiped && !removed {
            self.core.error(
                None,
                "Logged out here. Also remove this device under Linked devices on your phone.",
            );
        }
    }

    pub(super) fn clear_session_caches(&mut self) {
        self.open_chat = None;
        clear_drafts(&self.draft_writes);
        lock(&self.avatar_checked).clear();
        lock(&self.avatar_in_flight).clear();
        lock(&self.group_info_in_flight).clear();
        lock(&self.downloads).clear();
        lock(&self.status_downloads).clear();
        lock(&self.remote_history_in_flight).clear();
    }

    pub(super) async fn retry_pending_wipe_and_finalize(&mut self, remove_session: bool) -> bool {
        if core::finish_pending_wipe_before_init(
            self.core.store.as_ref(),
            &self.core.cache_dir,
            &self.session_db,
        ) {
            if remove_session {
                remove_session_files(&self.session_db);
            }
            self.finalize_completed_wipe().await
        } else {
            self.emit_logout_failed();
            false
        }
    }

    pub(super) async fn prepare_session_reset(&mut self) {
        self.end_session(false).await;
        match self.core.store.get_wipe_flags() {
            Ok(flags) if !flags.any() => {
                remove_session_files(&self.session_db);
                if !self.core.try_clear_quarantine() {
                    self.emit_logout_failed();
                    return;
                }
                self.lifecycle = WorkerPhase::Idle;
                self.core.reset_linking();
                self.pending_account_switch = None;
                self.core.emit(BackendEvent::Auth(AuthPrompt::None));
                self.core.emit(BackendEvent::ConnectionChanged(ConnectionState::Unlinked));
                self.core.emit(BackendEvent::Toast {
                    message: "WhatsApp session reset. Link your phone to reconnect — your local chats were kept.".to_owned(),
                    is_error: false,
                });
            }
            _ if self.retry_pending_wipe_and_finalize(true).await => {
                self.lifecycle = WorkerPhase::Idle;
                self.core.emit(BackendEvent::Auth(AuthPrompt::None));
                self.core.emit(BackendEvent::ConnectionChanged(ConnectionState::Unlinked));
            }
            _ => {}
        }
    }

    pub(super) async fn reset_whatsapp_session(&mut self) {
        self.prepare_session_reset().await;
        if !self.core.is_quarantined() {
            self.connect().await;
        }
    }

    pub(super) async fn apply_account_switch_resolution(&mut self, confirm_replace: bool) -> bool {
        let Some((pn, lid)) = self.pending_account_switch.take() else {
            return false;
        };
        if !confirm_replace {
            match self.core.store.get_wipe_flags() {
                Ok(flags) if !flags.any() => {
                    remove_session_files(&self.session_db);
                    if !self.core.try_clear_quarantine() {
                        self.pending_account_switch = Some((pn, lid));
                        self.emit_logout_failed();
                        return false;
                    }
                    self.core.emit(BackendEvent::ConnectionChanged(ConnectionState::Unlinked));
                    self.core.emit(BackendEvent::Toast {
                        message: "Kept your existing local chats. Remove this device under Linked devices on the other phone if it still appears.".to_owned(),
                        is_error: false,
                    });
                }
                _ if self.retry_pending_wipe_and_finalize(true).await => {
                    self.core.emit(BackendEvent::ConnectionChanged(ConnectionState::Unlinked));
                }
                _ => {
                    self.pending_account_switch = Some((pn, lid));
                }
            }
            return false;
        }
        self.core.fence_for_wipe();
        self.cancel_exports();
        self.end_session(false).await;
        clear_drafts(&self.draft_writes);
        self.wait_for_blocking_db_work_before_wipe().await;
        let wipe_ok = self.core.wipe_with_session(None);
        if !wipe_ok || !self.core.try_clear_quarantine() {
            self.offline_outbox = spawn_offline_outbox(&mut self.bg_tasks);
            if matches!(self.core.store.get_wipe_flags(), Ok(flags) if !flags.wipe_db && flags.any())
            {
                self.emit_logout_failed();
            } else {
                self.core.error(None, "Couldn't erase the previous account's data. Try again.");
            }
            self.pending_account_switch = Some((pn, lid));
            return false;
        }
        self.clear_session_caches();
        if pn.is_some() || lid.is_some() {
            let owner = crate::storage::AccountOwner {
                pn: pn.clone(),
                lid: lid.clone(),
            };
            let _ = self.core.checked(self.core.store.set_account_owner(&owner));
        }
        self.emit_logged_out_events();
        if pn.is_some() || lid.is_some() {
            let pn_jid = pn.as_deref().and_then(jid::parse);
            let lid_jid = lid.as_deref().and_then(jid::parse);
            self.core.set_own(pn_jid.as_ref(), lid_jid.as_ref());
        }
        self.respawn_or_init_background_tasks();
        true
    }

    pub(super) async fn resolve_account_switch(&mut self, confirm_replace: bool) {
        if self.apply_account_switch_resolution(confirm_replace).await {
            self.connect().await;
        }
    }
}
