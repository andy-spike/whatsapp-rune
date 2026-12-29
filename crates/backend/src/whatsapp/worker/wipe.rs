use super::*;

impl Worker {
    pub(super) async fn ensure_wipe_cleared_before_connect(&mut self) -> bool {
        match self.core.store.get_wipe_flags() {
            Ok(flags) if !flags.any() => true,
            Ok(_) => {
                let finished = core::finish_pending_wipe_before_init(
                    self.core.store.as_ref(),
                    &self.core.cache_dir,
                    &self.session_db,
                );
                if finished && self.finalize_completed_wipe().await {
                    true
                } else {
                    if !matches!(self.core.store.get_wipe_flags(), Ok(f) if !f.any()) {
                        self.core.set_quarantined(true);
                    }
                    self.apply_session_failed(
                        "Could not finish erasing previous account data. Check disk permissions and try again."
                            .to_owned(),
                    );
                    false
                }
            }
            Err(_) => {
                self.core.set_quarantined(true);
                self.apply_session_failed("Could not verify local account state".to_owned());
                false
            }
        }
    }

    pub(super) async fn wait_for_blocking_db_work_before_wipe(&mut self) {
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

    pub(super) fn emit_logout_failed(&self) {
        self.core.emit(BackendEvent::LogoutFailed {
            message: LOGOUT_WIPE_FAILED_MESSAGE.to_owned(),
        });
    }

    pub(super) fn emit_logged_out_events(&mut self) {
        self.account_epoch = self.account_epoch.wrapping_add(1);
        self.core.emit(BackendEvent::LoggedOut);
        self.core
            .emit(BackendEvent::ScheduledMessagesLoaded(Vec::new()));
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
                self.core
                    .emit(BackendEvent::ConnectionChanged(ConnectionState::Unlinked));
                self.core.emit(BackendEvent::Toast {
                    message: "WhatsApp session reset. Link your phone to reconnect — your local chats were kept.".to_owned(),
                    is_error: false,
                });
            }
            _ if self.retry_pending_wipe_and_finalize(true).await => {
                self.lifecycle = WorkerPhase::Idle;
                self.core.emit(BackendEvent::Auth(AuthPrompt::None));
                self.core
                    .emit(BackendEvent::ConnectionChanged(ConnectionState::Unlinked));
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
                    self.core
                        .emit(BackendEvent::ConnectionChanged(ConnectionState::Unlinked));
                    self.core.emit(BackendEvent::Toast {
                        message: "Kept your existing local chats. Remove this device under Linked devices on the other phone if it still appears.".to_owned(),
                        is_error: false,
                    });
                }
                _ if self.retry_pending_wipe_and_finalize(true).await => {
                    self.core
                        .emit(BackendEvent::ConnectionChanged(ConnectionState::Unlinked));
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
                self.core
                    .error(None, "Couldn't erase the previous account's data. Try again.");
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
