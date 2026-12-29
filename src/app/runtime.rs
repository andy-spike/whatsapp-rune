use super::*;

pub struct DesktopRuntime {
    pub(super) handle: AppHandle<AppUiState>,
    pub(super) notifier: Option<DesktopNotifier>,
    pub(super) notify_rx: Option<Receiver<NotificationAction>>,
    pub(super) tray: Option<Tray>,
    pub(super) tray_rx: Option<Receiver<TrayAction>>,
    pub(super) playback: AudioPlayback,
    pub(super) preview: AudioPlayback,
    pub(super) video_audio: AudioPlayback,
    pub(super) video_audio_track: Option<(ChatId, MessageId, PathBuf)>,
    pub(super) preview_file: Option<PathBuf>,
    pub(super) preview_playing: bool,
    pub(super) audio_speed: f32,
    pub(super) recorder: VoiceRecorder,
    pub(super) photo_camera: Arc<Mutex<camera::SharedPhotoCamera>>,
    pub(super) camera_worker: camera::PhotoCameraWorker,
    pub(super) camera_frame_seq: u64,
    pub(super) media_cache_dir: PathBuf,
    pub(super) wake: rune::Waker,
    pub(super) video_display: Option<crate::media::CallVideoDisplay>,
    pub(super) tray_state: Option<(u32, bool, bool, bool)>,
    pub(super) last_active_chat: Option<ChatId>,
    pub(super) last_ringing_call: Option<String>,
    pub(super) playing: Option<(ChatId, MessageId)>,
    pub(super) audio_paused: bool,
    pub(super) download_requested: Option<(ChatId, MessageId)>,
    pub(super) recording_chat: Option<ChatId>,
    pub(super) recording_secs: u32,
    pub(super) hiding: bool,
    pub(super) shut_down: bool,
}

impl DesktopRuntime {
    pub(super) fn poll(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        if s.runtime.clear_notifications {
            s.runtime.clear_notifications = false;
            if let Some(n) = &self.notifier {
                n.clear_all();
            }
        }
        let mut changed = self.drain_backend(s);
        let ringing_call = s.calls.incoming.alert().map(|alert| alert.call_id.clone());
        if self.last_ringing_call != ringing_call {
            if let Some(old) = self.last_ringing_call.take()
                && let Some(n) = &self.notifier
            {
                n.clear_call(&old);
            }
            self.last_ringing_call = ringing_call;
        }
        changed |= self.drain_notifications(s);
        changed |= self.drain_tray(s, tx);
        if let Some(display) = &mut self.video_display {
            let local_orientation = if s
                .calls
                .active
                .call()
                .is_some_and(|call| call.local_video_state.is_sharing_screen())
            {
                crate::media::voip_video::LocalPreviewOrientation::Normal
            } else {
                crate::media::voip_video::LocalPreviewOrientation::Mirrored
            };
            changed |= display.poll(s, local_orientation);
        }
        changed |= self.sync_playback(s, tx);
        changed |= self.sync_video_audio(s, tx);
        changed |= self.sync_recording(s, tx);
        changed |= self.sync_camera(s);
        self.sync_typing(s, tx);

        let active_chat = s.chat.active_chat.id_cloned();
        if self.last_active_chat != active_chat {
            self.last_active_chat = active_chat.clone();
            if let (Some(chat), Some(n)) = (&active_chat, &self.notifier) {
                n.clear_chat(chat);
            }
            if let Some(chat) = active_chat.as_ref().and_then(|id| s.chat_by_id(id)) {
                tx.scroll_into_view_in("chat-scroll", crate::ui::sidebar::chat_row_key(chat));
            }
        }
        self.sync_tray(s);
        changed
    }

    fn sync_typing(&mut self, s: &mut AppUiState, tx: &mut Tx) {
        let (chat, last_edit, last_sent) = match &s.typing.phase {
            TypingPhase::Composing {
                chat,
                last_edit,
                last_sent,
            } => (chat.clone(), *last_edit, *last_sent),
            TypingPhase::Idle => return,
        };
        let now = Instant::now();
        let since_edit = now.saturating_duration_since(last_edit);
        if since_edit >= TYPING_IDLE_TIMEOUT {
            let step = s.typing.step(TypingEvent::Timeout);
            for command in step.commands {
                s.dispatch(command);
            }
            return;
        }
        let since_sent = now.saturating_duration_since(last_sent);
        if since_sent >= TYPING_REFRESH_INTERVAL {
            let _ = s.typing.step(TypingEvent::RefreshSent { now });
            s.dispatch(UiCommand::SetTyping {
                chat,
                state: PresenceState::Composing,
            });
        }
        let next_idle = TYPING_IDLE_TIMEOUT.saturating_sub(since_edit);
        let next_refresh = TYPING_REFRESH_INTERVAL.saturating_sub(since_sent);
        tx.wake_after(next_idle.min(next_refresh).max(Duration::from_millis(100)));
    }

    fn drain_backend(&mut self, s: &mut AppUiState) -> bool {
        let mut changed = false;
        while let Some(event) = s.try_recv_backend_event() {
            if let Some(n) = &self.notifier {
                match &event {
                    BackendEvent::Notify(payload) => {
                        let actively_viewing = s.runtime.window.is_focused()
                            && s.runtime.window.is_visible()
                            && s.chat.timeline.is_at_bottom()
                            && !s.chat.viewing_around.contains(&payload.chat_id);
                        let formatted = if s.is_app_lock_locked() || payload.private {
                            None
                        } else if payload.message_id.as_str().starts_with("call-ringing-")
                            || payload.message_id.as_str().starts_with("call-missed-")
                        {
                            Some(crate::ui::calls::format_call_notification(s, payload))
                        } else {
                            let title = crate::ui::format::phone_display(&payload.title);
                            (title != payload.title).then(|| {
                                let mut copy = payload.clone();
                                copy.title = title;
                                copy
                            })
                        };
                        n.post(
                            formatted.as_ref().unwrap_or(payload),
                            s.chat.active_chat.id(),
                            actively_viewing,
                            &s.settings,
                            s.is_app_lock_locked(),
                        );
                    }
                    BackendEvent::ChatUpserted(chat) => {
                        let became_locked = chat.locked
                            && !s
                                .chat_list
                                .chats
                                .iter()
                                .any(|existing| existing.id == chat.id && existing.locked);
                        if chat.unread_count == 0 || became_locked {
                            n.clear_chat(&chat.id);
                        }
                    }
                    BackendEvent::ChatRemoved(chat) => {
                        n.clear_chat(chat);
                    }
                    BackendEvent::IncomingCallEnded { call_id, .. } => {
                        n.clear_call(call_id);
                    }
                    BackendEvent::ActiveCallUpdated(Some(active)) => {
                        n.clear_call(&active.call_id);
                    }
                    BackendEvent::MessageUpserted(msg) if msg.deleted => {
                        n.clear_message(&msg.chat_id, &msg.id);
                    }
                    BackendEvent::MessageRemoved { chat, message_id } => {
                        n.clear_message(chat, message_id);
                    }
                    BackendEvent::ConnectionChanged(ConnectionState::Disconnected { .. }) => {
                        n.clear_all_calls();
                    }
                    BackendEvent::ConnectionChanged(ConnectionState::Unlinked)
                    | BackendEvent::LoggedOut => {
                        n.clear_all_calls();
                        n.clear_all();
                    }
                    _ => {}
                }
            }
            let logged_out = matches!(event, BackendEvent::LoggedOut);
            if logged_out {
                self.stop_media_for_logout(s);
            }
            changed |= s.apply_event(event);
            if logged_out && !s.is_app_lock_locked() {
                s.dispatch(UiCommand::Connect);
            }
        }
        changed
    }

    fn stop_media_for_logout(&mut self, s: &mut AppUiState) {
        s.stop_audio_playback();
        s.close_video_lightbox();
        self.playback.stop();
        self.playing = None;
        self.audio_paused = false;
        self.download_requested = None;
        self.preview.stop();
        self.preview_playing = false;
        if let Some(path) = self.preview_file.take() {
            let _ = std::fs::remove_file(path);
        }
        self.video_audio.stop();
        self.video_audio_track = None;
        self.recorder.cancel();
        self.recording_chat = None;
        self.recording_secs = 0;
        self.last_active_chat = None;
    }

    fn drain_notifications(&mut self, s: &mut AppUiState) -> bool {
        let Some(rx) = &self.notify_rx else {
            return false;
        };
        let mut changed = false;
        while let Ok(action) = rx.try_recv() {
            changed = true;
            match action {
                NotificationAction::OpenLocked => {
                    self.handle.open();
                    self.handle.focus();
                    let _ = s.window_step(WindowEvent::Show);
                }
                NotificationAction::AnswerCall(call_id) => {
                    if let Some(n) = &self.notifier {
                        n.clear_call(&call_id);
                    }
                    if s.calls
                        .incoming
                        .alert()
                        .is_some_and(|alert| alert.call_id == call_id)
                    {
                        s.calls_step(crate::ui::state::CallEvent::AcceptIncoming);
                    }
                }
                NotificationAction::DeclineCall(call_id) => {
                    if let Some(n) = &self.notifier {
                        n.clear_call(&call_id);
                    }
                    if s.calls
                        .incoming
                        .alert()
                        .is_some_and(|alert| alert.call_id == call_id)
                    {
                        s.calls_step(crate::ui::state::CallEvent::DeclineIncoming);
                    }
                }
                NotificationAction::FocusChat(chat) if s.is_app_lock_locked() => {
                    if let Some(n) = &self.notifier {
                        n.clear_chat(&chat);
                    }
                    self.handle.open();
                    self.handle.focus();
                    let _ = s.window_step(WindowEvent::Show);
                }
                NotificationAction::FocusChat(chat) => {
                    let reveal = s.chat_by_id(&chat).is_none_or(|summary| {
                        !summary.locked || s.locked_chats_accessible()
                    });
                    if reveal {
                        s.select_chat(chat.clone());
                    }
                    if let Some(n) = &self.notifier {
                        n.clear_chat(&chat);
                        if let Some(token) = n.take_activation_token() {
                            self.handle.activate(token);
                        }
                    }
                    self.handle.open();
                    self.handle.focus();
                    let _ = s.window_step(WindowEvent::Show);
                }
                NotificationAction::QuickReply { chat, text } => {
                    if let Some(n) = &self.notifier {
                        n.clear_chat(&chat);
                    }
                    if s.is_app_lock_locked() {
                        continue;
                    }
                    let locked = s.chat_by_id(&chat).is_some_and(|summary| {
                        summary.locked && !s.locked_chats_accessible()
                    });
                    if locked {
                        continue;
                    }
                    s.prepare_for_send(&chat);
                    s.bump_chats_version();
                    s.dispatch(UiCommand::SendText {
                        chat: chat.clone(),
                        text,
                        reply_to: None,
                        reply_chat: None,
                        mentions: Vec::new(),
                    });
                    s.dispatch(UiCommand::MarkRead { chat });
                }
            }
        }
        changed
    }

    fn drain_tray(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        let Some(rx) = &self.tray_rx else {
            return false;
        };
        let mut changed = false;
        while let Ok(action) = rx.try_recv() {
            changed = true;
            let show = match action {
                TrayAction::ShowWindow => true,
                TrayAction::HideWindow => false,
                TrayAction::ToggleWindow => {
                    !(s.runtime.window.is_visible() && s.runtime.window.is_focused())
                }
                TrayAction::LockNow => {
                    changed |= s.app_lock_lock_now();
                    continue;
                }
                TrayAction::Quit => {
                    tx.quit();
                    continue;
                }
            };
            if show {
                self.handle.open();
                self.handle.focus();
                let _ = s.window_step(WindowEvent::Show);
            } else {
                self.hiding = true;
                self.handle.close();
            }
        }
        changed
    }

    fn sync_tray(&mut self, s: &AppUiState) {
        let connected = matches!(
            s.session.connection,
            ConnectionState::Connected | ConnectionState::Syncing { .. }
        );
        let locked = s.is_app_lock_locked();
        let unread = if locked { 0 } else { s.total_unread() };
        let lock_enabled = s.app_lock_configured();
        let next = (
            unread,
            connected,
            s.runtime.window.is_visible(),
            lock_enabled,
        );
        if self.tray_state == Some(next) {
            return;
        }
        let unread_changed = self.tray_state.is_none_or(|(u, ..)| u != next.0);
        self.tray_state = Some(next);
        if let Some(tray) = &self.tray {
            desktop::update_tray(tray, next.0, next.1, next.2, next.3);
        }
        if unread_changed && let Some(n) = &self.notifier {
            n.set_badge(next.0);
        }
    }
}
