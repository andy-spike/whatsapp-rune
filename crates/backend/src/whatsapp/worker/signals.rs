use super::*;
use whatsapp_rust::{AppStateResyncMode, WAPatchName};

const ALL_COLLECTIONS: [WAPatchName; 5] = [
    WAPatchName::CriticalBlock,
    WAPatchName::CriticalUnblockLow,
    WAPatchName::Regular,
    WAPatchName::RegularHigh,
    WAPatchName::RegularLow,
];

impl Worker {
    pub(super) async fn signal(&mut self, signal: Signal) {
        match signal {
            Signal::Connected => {
                let (next, _) = step_worker(self.lifecycle, WorkerEvent::SocketConnected);
                self.lifecycle = next;
                let Some(client) = self.client() else {
                    return;
                };
                self.tasks
                    .spawn(actions::set_online(client.clone(), self.online));
                self.tasks.spawn(actions::flush_pending_reads(
                    self.core.clone(),
                    client.clone(),
                ));
                self.tasks.spawn(actions::flush_offline_queue(
                    self.core.clone(),
                    client.clone(),
                ));
                if let Some(chat) = self.open_chat.clone() {
                    self.tasks
                        .spawn(actions::subscribe_presence(client.clone(), chat.clone()));
                    self.queue_avatar(chat, true, false);
                }
                self.queue_missing_avatars(ChatFilter::All);
                actions::load_statuses(&self.core);
                self.tasks.spawn(actions::load_labels(
                    self.core.clone(),
                    Some(client.clone()),
                ));
                self.tasks
                    .spawn(actions::sync_groups(self.core.clone(), client.clone()));
                self.tasks.spawn(actions::load_communities(
                    self.core.clone(),
                    Some(client.clone()),
                ));
                let (next_sync, sync_effects) =
                    step_app_state_sync(self.app_state_sync, AppStateSyncEvent::Connected);
                self.app_state_sync = next_sync;
                for effect in sync_effects {
                    if matches!(effect, AppStateSyncEffect::StartResync) {
                        let client = client.clone();
                        let signals = self.signals.clone();
                        let generation = self.generation;
                        self.tasks.spawn(async move {
                            let ok = match client
                                .resync_app_state(ALL_COLLECTIONS, AppStateResyncMode::Snapshot)
                                .await
                            {
                                Ok(report) if report.all_synced() => true,
                                Ok(report) => {
                                    let unsynced: Vec<&str> =
                                        report.unsynced().map(|name| name.as_str()).collect();
                                    tracing::warn!(
                                        ?unsynced,
                                        "app state resync finished with stale collections"
                                    );
                                    false
                                }
                                Err(error) => {
                                    tracing::warn!(
                                        %error,
                                        "could not resync app state after reconnect"
                                    );
                                    false
                                }
                            };
                            let _ =
                                signals.send((generation, Signal::AppStateResyncFinished { ok }));
                        });
                    }
                }
                let replay = match &mut self.session {
                    Some(session) => {
                        let (phase, replay) = step_session_replay(
                            session.replay,
                            SessionReplayEvent::SocketConnected,
                            std::time::Instant::now(),
                        );
                        session.replay = phase;
                        replay
                    }
                    None => false,
                };
                if replay {
                    let core = self.core.clone();
                    let client = client.clone();
                    let created_before = core::now().saturating_sub(30);
                    self.tasks.spawn(async move {
                        let read_core = core.clone();
                        let staged = tokio::task::spawn_blocking(move || {
                            let Some((epoch, _db_guard)) = read_core.begin_blocking_db_work() else {
                                return Ok(None);
                            };
                            if read_core.is_fenced(epoch) {
                                return Ok(None);
                            }
                            let items = read_core
                                .store
                                .list_pending_staged_history_notifications(created_before)?;
                            Ok::<_, crate::storage::StorageError>(
                                (!read_core.is_fenced(epoch)).then_some((epoch, items)),
                            )
                        })
                        .await;
                        let (epoch, staged) = match staged {
                            Ok(Ok(Some(pair))) => pair,
                            Ok(Ok(None)) => return,
                            Ok(Err(error)) => {
                                tracing::warn!(
                                    %error,
                                    "could not load staged history sync notifications"
                                );
                                return;
                            }
                            Err(error) => {
                                tracing::warn!(
                                    %error,
                                    "could not load staged history sync notifications"
                                );
                                return;
                            }
                        };
                        for item in staged {
                            if core.is_fenced(epoch) {
                                return;
                            }
                            let key =
                                HistorySyncKey::new(item.key.chat, item.key.sender, item.key.id);
                            if let Err(error) = client
                                .replay_history_sync_notification(&key, &item.notification)
                                .await
                            {
                                tracing::warn!(
                                    %error,
                                    "could not replay staged history sync notification"
                                );
                            }
                        }
                    });
                }
            }
            Signal::Disconnected => {
                let (next, _) = step_worker(self.lifecycle, WorkerEvent::SocketDisconnected);
                self.lifecycle = next;
                self.requeue_or_fail_inflight_sends();
                if !self.core.is_quarantined() {
                    ingest::fail_pending_actions_on_disconnect(&self.core);
                }
            }
            Signal::ServerLoggedOut {
                reason,
                remove_session,
            } => self.server_logged_out(reason, remove_session).await,
            Signal::Ended => {
                let (next, effects) = step_worker(self.lifecycle, WorkerEvent::SessionEnded);
                self.lifecycle = next;
                for effect in effects {
                    if let WorkerEffect::StopSession { drain } = effect {
                        self.end_session(drain).await;
                    }
                }
            }
            Signal::AutoDownload(chat, id) => self.download(chat, id, true),
            Signal::RefreshAvatar { chat, removed } => {
                if removed {
                    let mut checked = lock(&self.avatar_checked);
                    checked.remove(&(chat.clone(), false));
                    checked.remove(&(chat.clone(), true));
                    drop(checked);
                    self.core.set_avatar(&chat, None);
                } else {
                    self.queue_avatar(chat, false, true);
                }
            }
            Signal::RefreshAvatars => self.queue_missing_avatars(ChatFilter::All),
            Signal::FetchAvatars(chats) => {
                for chat in self.core.emit_cached_avatars(chats) {
                    self.queue_avatar(chat, false, false);
                }
            }
            Signal::FetchFullAvatar(chat) => self.queue_avatar_missing(chat, true),
            Signal::FetchGroupInfo(chat) => self.queue_group_info(chat),
            Signal::JoinedGroup { chat, at } => {
                if let Some(client) = self.client() {
                    self.tasks.spawn(actions::joined_group(
                        self.core.clone(),
                        client.clone(),
                        chat,
                        at,
                    ));
                }
            }
            Signal::OnDemandHistorySynced { session_id, chats } => {
                let chats: Vec<(ChatId, usize)> = chats
                    .into_iter()
                    .map(|(chat, added)| (self.core.resolve_merged(&chat), added))
                    .collect();
                let matched = {
                    let mut map = lock(&self.remote_history_in_flight);
                    let keys: Vec<ChatId> = map.keys().cloned().collect();
                    let mut matched = Vec::new();
                    for chat in keys {
                        let chat_matched = chats.iter().any(|(c, _)| c == &chat);
                        let Some(request) = map.get_mut(&chat) else {
                            continue;
                        };
                        let (next, outcome) = step_remote_history(
                            request.phase.clone(),
                            RemoteHistoryEvent::Synced {
                                session_id: &session_id,
                                chat_matched,
                            },
                        );
                        request.phase = next;
                        if matches!(outcome, RemoteHistoryOutcome::Complete)
                            && let Some(request) = map.remove(&chat)
                        {
                            matched.push((chat, request));
                        }
                    }
                    matched
                };
                let mut handled = HashSet::new();
                for (chat_id, added) in chats {
                    handled.insert(chat_id.clone());
                    if added > 0
                        && let Some((_, request)) =
                            matched.iter().find(|(chat, _)| chat == &chat_id)
                    {
                        actions::load_messages(
                            &self.core,
                            chat_id.clone(),
                            Some(request.before.clone()),
                            request.limit.max(added),
                        );
                    }
                    self.core.emit(BackendEvent::RemoteHistoryFetched {
                        chat: chat_id,
                        added,
                        exhausted: added == 0,
                    });
                }
                for (chat, _) in matched {
                    if !handled.contains(&chat) {
                        self.core.emit(BackendEvent::RemoteHistoryFetched {
                            chat,
                            added: 0,
                            exhausted: true,
                        });
                    }
                }
            }
            Signal::PairingCodeRefresh { .. } => {
                if let Some(phone) = self.pairing_phone.clone() {
                    self.request_pairing_code(phone).await;
                }
            }
            Signal::Paired => self.pairing_phone = None,
            Signal::AccountSwitched => {
                self.emit_logged_out_events();
                self.clear_session_caches();
                let (pn, lid) = match self.client() {
                    Some(client) if client.pn().is_some() || client.lid().is_some() => {
                        (client.pn(), client.lid())
                    }
                    _ => match self.core.checked(self.core.store.get_account_owner()).flatten() {
                        Some(owner) => (
                            owner.pn.as_deref().and_then(jid::parse),
                            owner.lid.as_deref().and_then(jid::parse),
                        ),
                        None => (None, None),
                    },
                };
                if pn.is_some() || lid.is_some() {
                    self.core.set_own(pn.as_ref(), lid.as_ref());
                }
            }
            Signal::AccountSwitchConfirmRequired { pn, lid, prompt } => {
                self.end_session(false).await;
                self.lifecycle = WorkerPhase::Idle;
                self.pending_account_switch = Some((pn, lid));
                self.core
                    .emit(BackendEvent::ConnectionChanged(ConnectionState::Unlinked));
                self.core
                    .emit(BackendEvent::AccountSwitchConfirmRequired(prompt));
            }
            Signal::AppStateResyncFinished { ok } => {
                self.apply_app_state_sync_event(AppStateSyncEvent::ResyncFinished { ok });
            }
            Signal::AppStateStorageFailed => {
                self.apply_app_state_sync_event(AppStateSyncEvent::StorageFailed);
            }
            Signal::OfflineSyncCompleted | Signal::Syncing { .. } => {}
        }
    }

    pub(super) async fn request_pairing_code(&mut self, phone: String) {
        let phone: String = phone.chars().filter(char::is_ascii_digit).collect();
        if phone.len() < 7 {
            self.core.emit(BackendEvent::Auth(AuthPrompt::Error(
                "Enter the phone number with its country code".into(),
            )));
            return;
        }
        self.pairing_phone = Some(phone.clone());
        let effects = self.core.linking_event(LinkingEvent::RequestCode);
        if !effects
            .iter()
            .any(|effect| matches!(effect, LinkingEffect::CodeReserved))
        {
            return;
        }
        self.connect().await;
        let Some(client) = self.client() else {
            self.core.linking_event(LinkingEvent::CodeAbandoned);
            return;
        };
        let core = self.core.clone();
        core.linking_event(LinkingEvent::CodeStarted);
        self.tasks.spawn(async move {
            let result = async {
                client
                    .wait_for_socket_ready(Duration::from_secs(30))
                    .await
                    .map_err(|e| e.to_string())?;
                let options = PairCodeOptions {
                    phone_number: phone,
                    ..PairCodeOptions::default()
                };
                client
                    .pair_with_code(options)
                    .await
                    .map_err(|e| e.to_string())
            };
            match result.await {
                Ok(code) => {
                    core.linking_event(LinkingEvent::CodeIssued { code });
                }
                Err(error) => {
                    if error.to_ascii_lowercase().contains("already") {
                        core.linking_event(LinkingEvent::CodeFailed {
                            already_linked: true,
                        });
                    } else {
                        tracing::warn!(error = %error, "could not get a pairing code");
                        core.linking_event(LinkingEvent::CodeFailed {
                            already_linked: false,
                        });
                        core.emit(BackendEvent::Auth(AuthPrompt::Error(
                            errors::friendly_action_error(
                                "Couldn't get a pairing code. Try again.",
                                &error,
                            ),
                        )));
                    }
                }
            }
        });
    }
}
