use super::*;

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
                let replay = match &mut self.session {
                    Some(session) => {
                        let (phase, replay) = step_session_replay(
                            session.replay,
                            SessionReplayEvent::SocketConnected,
                        );
                        session.replay = phase;
                        replay
                    }
                    None => false,
                };
                if replay
                    && let Some(started_at) =
                        self.session.as_ref().map(|session| session.started_at)
                {
                    let core = self.core.clone();
                    let client = client.clone();
                    self.tasks.spawn(async move {
                        let staged = tokio::task::spawn_blocking(move || {
                            core.store
                                .list_pending_staged_history_notifications(started_at)
                        })
                        .await;
                        let staged = match staged {
                            Ok(Ok(staged)) => staged,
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
            }
            Signal::LoggedOut => self.logged_out().await,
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
                    });
                }
                for (chat, _) in matched {
                    if !handled.contains(&chat) {
                        self.core
                            .emit(BackendEvent::RemoteHistoryFetched { chat, added: 0 });
                    }
                }
            }
            Signal::PairingCodeRefresh { .. } => {
                if let Some(phone) = self.pairing_phone.clone() {
                    self.request_pairing_code(phone).await;
                }
            }
            Signal::Paired => self.pairing_phone = None,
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
