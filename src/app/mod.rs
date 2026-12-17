pub mod demo;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rune::{AppHandle, Tray, Tx};

use crate::bridge::{self, AppBridge, BackendEvent, UiCommand};
use crate::desktop::{self, AppPaths, DesktopNotifier, NotificationAction, TrayAction};
use crate::domain::{
    ChatFilter, ChatId, ConnectionState, MediaStatus, MessageId, MessageKind, PresenceState,
};
use crate::media::{AudioPlayback, RecordingPhase, VoiceRecorder};
use crate::storage::SqliteChatStore;
use crate::ui::chat::{TIMELINE_KEY, message_key};
use crate::ui::composer::COMPOSER_INPUT_KEY;
use crate::ui::state::DEFAULT_MESSAGE_PAGE_SIZE;
use crate::ui::{AppUiState, VoiceRecordingAction};
use crate::whatsapp::{self, WorkerConfig};

pub const MEDIA_CACHE_MAX_BYTES: u64 = 512 * 1024 * 1024;
const RECORDING_TICK: Duration = Duration::from_millis(33);
const PLAYBACK_TICK: Duration = Duration::from_millis(50);
const TYPING_IDLE_TIMEOUT: Duration = Duration::from_secs(5);
const TYPING_REFRESH_INTERVAL: Duration = Duration::from_secs(10);

static WORKER: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

thread_local! {
    static RUNTIME: RefCell<Option<DesktopRuntime>> = const { RefCell::new(None) };
}

pub struct DesktopRuntime {
    handle: AppHandle<AppUiState>,
    notifier: Option<DesktopNotifier>,
    notify_rx: Option<Receiver<NotificationAction>>,
    tray: Option<Tray>,
    tray_rx: Option<Receiver<TrayAction>>,
    playback: AudioPlayback,
    preview: AudioPlayback,
    video_audio: AudioPlayback,
    video_audio_track: Option<(ChatId, MessageId, PathBuf)>,
    preview_file: Option<PathBuf>,
    preview_playing: bool,
    audio_speed: f32,
    recorder: VoiceRecorder,
    events: Vec<BackendEvent>,
    tray_state: Option<(u32, bool, bool)>,
    last_active_chat: Option<ChatId>,
    playing: Option<(ChatId, MessageId)>,
    audio_paused: bool,
    download_requested: Option<(ChatId, MessageId)>,
    recording_chat: Option<ChatId>,
    recording_secs: u32,
    hiding: bool,
    shut_down: bool,
}

fn with_runtime<R>(f: impl FnOnce(&mut DesktopRuntime) -> R) -> Option<R> {
    RUNTIME.with(|rt| rt.borrow_mut().as_mut().map(f))
}

fn init_worker_and_cache(wake: &rune::Waker) -> (Option<AppBridge>, PathBuf, Option<String>) {
    let paths = match AppPaths::resolve().and_then(|p| p.ensure_dirs().map(|()| p)) {
        Ok(paths) => paths,
        Err(error) => {
            tracing::error!(%error, "could not resolve the data directories");
            return (
                None,
                std::env::temp_dir().join(desktop::APP_ID),
                Some(format!("Could not create the data directories: {error}")),
            );
        }
    };

    let (ui_end, worker_end) = bridge::channel(Some(wake.clone()));
    match SqliteChatStore::open(&paths.app_db) {
        Ok(store) => {
            let store = Arc::new(store);
            let prune_dir = paths.media_cache_dir.clone();
            let prune_store = Arc::clone(&store);
            let _ = std::thread::Builder::new()
                .name("media-cache-prune".into())
                .spawn(move || {
                    use crate::storage::ChatStore;
                    let mut keep: std::collections::HashSet<PathBuf> = match prune_store
                        .irreplaceable_media_paths()
                    {
                        Ok(paths) => paths.into_iter().collect(),
                        Err(error) => {
                            tracing::warn!(%error, "skipping media cache prune: could not read which files are still needed");
                            return;
                        }
                    };
                    for entry in crate::media::StickerCatalog::load(&prune_dir).entries {
                        if !entry.path.as_os_str().is_empty() {
                            keep.insert(entry.path);
                        }
                    }
                    let protected = |path: &std::path::Path| keep.contains(path);
                    match crate::media::prune_cache_paths(
                        &prune_dir,
                        MEDIA_CACHE_MAX_BYTES,
                        &protected,
                    ) {
                        Ok(removed) => {
                            for path in removed {
                                if let Err(error) = prune_store.clear_media_path(&path) {
                                    tracing::warn!(%error, "could not forget a pruned media file");
                                }
                            }
                        }
                        Err(error) => tracing::warn!(%error, "media cache prune failed"),
                    }
                });
            let worker = whatsapp::spawn_worker(
                WorkerConfig {
                    session_db_path: paths.session_db,
                    media_cache_dir: paths.media_cache_dir.clone(),
                },
                store,
                worker_end,
            );
            *WORKER.lock().unwrap_or_else(|e| e.into_inner()) = Some(worker);
            (Some(ui_end), paths.media_cache_dir, None)
        }
        Err(error) => {
            tracing::error!(%error, "could not open the app database");
            (
                None,
                paths.media_cache_dir,
                Some(format!("Could not open the message database: {error}")),
            )
        }
    }
}

pub fn start(handle: AppHandle<AppUiState>) {
    if RUNTIME.with(|rt| rt.borrow().is_some()) {
        return;
    }
    let wake_handle = handle.clone();
    let wake: rune::Waker = Arc::new(move || wake_handle.wake());

    let (app_bridge, media_cache_dir, startup_error) = init_worker_and_cache(&wake);
    let (notifier, notify_rx) = DesktopNotifier::register(Some(wake.clone()));
    let (tray, tray_rx) = match desktop::spawn_tray(0, false, Some(wake.clone())) {
        Some((tray, rx)) => (Some(tray), Some(rx)),
        None => (None, None),
    };
    let mut playback = AudioPlayback::new();
    playback.set_waker(wake.clone());
    let mut preview = AudioPlayback::new();
    preview.set_waker(wake.clone());
    let mut video_audio = AudioPlayback::new();
    video_audio.set_waker(wake.clone());
    let image_wake_handle = handle.clone();
    let image_wake: rune::Waker = Arc::new(move || {
        image_wake_handle.wake();
    });
    let ui_cache_dir = media_cache_dir.clone();

    RUNTIME.with(|rt| {
        *rt.borrow_mut() = Some(DesktopRuntime {
            handle: handle.clone(),
            notifier: Some(notifier),
            notify_rx: Some(notify_rx),
            tray,
            tray_rx,
            playback,
            preview,
            video_audio,
            video_audio_track: None,
            preview_file: None,
            preview_playing: false,
            audio_speed: 1.0,
            recorder: VoiceRecorder::new(media_cache_dir),
            events: Vec::new(),
            tray_state: None,
            last_active_chat: None,
            playing: None,
            audio_paused: false,
            download_requested: None,
            recording_chat: None,
            recording_secs: 0,
            hiding: false,
            shut_down: false,
        });
    });

    let video_wake = wake.clone();
    handle.update(move |s: &mut AppUiState, _tx| {
        s.image_cache = Some(rune::ImageCache::new(image_wake));
        s.media_cache_dir = Some(ui_cache_dir.clone());
        s.video_waker = Some(video_wake.clone());
        s.video_playback.set_waker(video_wake.clone());
        if let Some(app_bridge) = app_bridge {
            s.bridge = Some(app_bridge);
            s.dispatch(UiCommand::Connect);
            s.dispatch(UiCommand::LoadStickers);
            s.dispatch(UiCommand::LoadOwnProfile);
            s.dispatch(UiCommand::LoadLabels);
            s.dispatch(UiCommand::LoadCallLogs);
            s.dispatch(UiCommand::SetOnline(s.window_focused));
            if s.filter != ChatFilter::All {
                s.dispatch(UiCommand::LoadChats {
                    filter: s.filter.clone(),
                });
            }
            if let Some(chat) = s.active_chat.clone() {
                s.dispatch(UiCommand::OpenChat { chat: chat.clone() });
                s.dispatch(UiCommand::LoadMessages {
                    chat,
                    before: None,
                    limit: DEFAULT_MESSAGE_PAGE_SIZE,
                });
            }
        }
        if let Some(message) = startup_error {
            s.push_toast(message, true);
        }
    });
}

pub fn join_worker(timeout: Duration) {
    let Some(worker) = WORKER.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    let deadline = Instant::now() + timeout;
    while !worker.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    if worker.is_finished() {
        let _ = worker.join();
    }
}

pub fn poll(s: &mut AppUiState, t: f64, tx: &mut Tx) -> bool {
    let mut changed = s.sync_settings_overlay();
    changed |= s.expire_toasts(t, tx);
    changed |= s.expire_highlight(t, tx);
    changed |= s.poll_status_viewer(t, tx);
    changed |= s.poll_active_call(t, tx);
    changed |= s.poll_video_playback(t, tx);
    changed |= s.lightbox_waiting.get();
    changed |= with_runtime(|rt| rt.poll(s, tx)).unwrap_or(false);
    apply_view_requests(s, tx);
    changed
}

fn apply_view_requests(s: &mut AppUiState, tx: &mut Tx) {
    if s.pending_scroll_bottom {
        s.pending_scroll_bottom = false;
        tx.scroll_to_bottom_instant(TIMELINE_KEY);
    }
    if let Some((chat, msg_id)) = s.pending_reveal.take()
        && s.active_chat.as_ref() == Some(&chat)
    {
        tx.scroll_center_in(TIMELINE_KEY, message_key(&msg_id));
    }
    if s.pending_focus_composer {
        s.pending_focus_composer = false;
        if s.active_chat.is_some()
            && !s.quick_switcher_open
            && !s.settings_open
            && !s.own_profile_open
            && !s.new_chat_open
            && !s.starred_open
            && s.forward_dialog.is_none()
            && s.gallery.is_none()
            && s.security_code.is_none()
            && s.confirm_block_user.is_none()
            && s.report_dialog.is_none()
            && s.confirm_delete_chat.is_none()
            && s.confirm_clear_chat.is_none()
            && !s.confirm_clear_calls
            && s.confirm_delete_for_everyone.is_none()
            && s.status_viewer.is_none()
            && s.status_post_dialog.is_none()
            && s.call_link_dialog.is_none()
            && !s.chat_search.open
        {
            tx.focus(COMPOSER_INPUT_KEY, false);
        }
    }
}

pub fn on_focus(s: &mut AppUiState, focused: bool, _tx: &mut Tx) {
    if s.window_focused == focused {
        return;
    }
    s.window_focused = focused;
    if focused {
        s.window_visible = true;
        s.mark_active_chat_read();
        if let Some(chat) = s.active_chat.clone()
            && s.timeline_at_bottom
            && !s.viewing_around.contains(&chat)
        {
            with_runtime(|rt| {
                if let Some(n) = &rt.notifier {
                    n.clear_chat(&chat);
                }
            });
        }
    }
    s.dispatch(UiCommand::SetOnline(focused));
}

pub fn on_visibility(s: &mut AppUiState, visible: bool, tx: &mut Tx) {
    s.window_visible = visible;
    if !visible {
        s.cancel_voice_recording(false);
    }
    tx.request_poll();
}

pub fn on_close(s: &mut AppUiState, tx: &mut Tx) {
    let keep = with_runtime(|rt| {
        let hiding = std::mem::take(&mut rt.hiding);
        let tray_shown = rt
            .tray
            .as_ref()
            .is_some_and(|t| t.host_shown() != Some(false));
        tray_shown && (hiding || s.settings.keep_running_in_tray)
    })
    .unwrap_or(false);
    if keep {
        s.window_visible = false;
        s.window_focused = false;
        s.cancel_voice_recording(false);
        tx.request_poll();
    } else {
        shutdown(s);
        tx.quit();
    }
}

pub fn on_quit(s: &mut AppUiState, _tx: &mut Tx) {
    shutdown(s);
}

fn shutdown(s: &mut AppUiState) {
    let first = with_runtime(|rt| {
        let first = !rt.shut_down;
        rt.shut_down = true;
        rt.playback.stop();
        rt.preview.stop();
        rt.video_audio.stop();
        rt.video_audio_track = None;
        if let Some(path) = rt.preview_file.take() {
            let _ = std::fs::remove_file(path);
        }
        rt.recorder.cancel();
        rt.tray = None;
        first
    })
    .unwrap_or(true);
    if first {
        s.clear_pending_attachments();
    }
    if first && s.bridge.is_some() {
        s.dispatch(UiCommand::Shutdown);
    }
}

impl DesktopRuntime {
    fn poll(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        let mut changed = self.drain_backend(s);
        changed |= self.drain_notifications(s);
        changed |= self.drain_tray(s, tx);
        changed |= self.sync_playback(s, tx);
        changed |= self.sync_video_audio(s, tx);
        changed |= self.sync_recording(s, tx);
        self.sync_typing(s, tx);

        if self.last_active_chat != s.active_chat {
            self.last_active_chat = s.active_chat.clone();
            if let (Some(chat), Some(n)) = (&s.active_chat, &self.notifier) {
                n.clear_chat(chat);
            }
            if let Some(chat) = s
                .active_chat
                .as_ref()
                .and_then(|id| s.chats.iter().find(|c| &c.id == id))
            {
                tx.scroll_into_view_in("chat-scroll", crate::ui::sidebar::chat_row_key(chat));
            }
        }
        self.sync_tray(s);
        changed
    }

    fn sync_typing(&mut self, s: &mut AppUiState, tx: &mut Tx) {
        let Some(chat) = s.typing_sent_for.clone() else {
            return;
        };
        let now = Instant::now();
        let last_edit = s.typing_last_edit.unwrap_or(now);
        let since_edit = now.saturating_duration_since(last_edit);
        if since_edit >= TYPING_IDLE_TIMEOUT {
            s.typing_sent_for = None;
            s.typing_last_edit = None;
            s.typing_last_sent = None;
            s.dispatch(UiCommand::SetTyping {
                chat,
                state: PresenceState::Available,
            });
            return;
        }
        let last_sent = s.typing_last_sent.unwrap_or(now);
        let since_sent = now.saturating_duration_since(last_sent);
        if since_sent >= TYPING_REFRESH_INTERVAL {
            s.typing_last_sent = Some(now);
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
        let Some(app_bridge) = &s.bridge else {
            return false;
        };
        if !app_bridge.drain_events(&mut self.events) {
            return false;
        }
        let mut changed = false;
        for event in self.events.drain(..) {
            if let Some(n) = &self.notifier {
                match &event {
                    BackendEvent::Notify(payload) => {
                        let actively_viewing = s.window_focused
                            && s.window_visible
                            && s.timeline_at_bottom
                            && !s.viewing_around.contains(&payload.chat_id);
                        n.post(
                            payload,
                            s.active_chat.as_ref(),
                            actively_viewing,
                            &s.settings,
                        );
                    }
                    BackendEvent::ChatUpserted(chat) if chat.unread_count == 0 => {
                        n.clear_chat(&chat.id);
                    }
                    BackendEvent::ChatRemoved(chat) => {
                        n.clear_chat(chat);
                    }
                    _ => {}
                }
            }
            let logged_out = matches!(event, BackendEvent::LoggedOut);
            changed |= s.apply_event(event);
            if logged_out {
                s.dispatch(UiCommand::Connect);
            }
        }
        changed
    }

    fn drain_notifications(&mut self, s: &mut AppUiState) -> bool {
        let Some(rx) = &self.notify_rx else {
            return false;
        };
        let mut changed = false;
        while let Ok(action) = rx.try_recv() {
            changed = true;
            match action {
                NotificationAction::FocusChat(chat) => {
                    s.select_chat(chat.clone());
                    if let Some(n) = &self.notifier {
                        n.clear_chat(&chat);
                        if let Some(token) = n.take_activation_token() {
                            self.handle.activate(token);
                        }
                    }
                    self.handle.open();
                    self.handle.focus();
                    s.window_visible = true;
                }
                NotificationAction::QuickReply { chat, text } => {
                    if let Some(n) = &self.notifier {
                        n.clear_chat(&chat);
                    }
                    s.prepare_for_send(&chat);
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
                TrayAction::ToggleWindow => !(s.window_visible && s.window_focused),
                TrayAction::Quit => {
                    tx.quit();
                    continue;
                }
            };
            if show {
                self.handle.open();
                self.handle.focus();
                s.window_visible = true;
            } else {
                self.hiding = true;
                self.handle.close();
            }
        }
        changed
    }

    fn sync_tray(&mut self, s: &AppUiState) {
        let connected = matches!(
            s.connection,
            ConnectionState::Connected | ConnectionState::Syncing { .. }
        );
        let next = (s.total_unread(), connected, s.window_visible);
        if self.tray_state == Some(next) {
            return;
        }
        let unread_changed = self.tray_state.is_none_or(|(u, ..)| u != next.0);
        self.tray_state = Some(next);
        if let Some(tray) = &self.tray {
            desktop::update_tray(tray, next.0, next.1, next.2);
        }
        if unread_changed && let Some(n) = &self.notifier {
            n.set_badge(next.0);
        }
    }

    fn clear_playing(&mut self, s: &mut AppUiState) {
        self.playback.stop();
        if let Some((chat, id)) = self.playing.take() {
            s.finish_view_once_media(&chat, &id);
        }
        self.playing = None;
        self.audio_paused = false;
        s.playing_audio = None;
        s.audio_paused = false;
        s.audio_position_secs = 0.0;
        s.audio_progress = 0.0;
        s.audio_seek = None;
    }

    fn sync_playback(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        if s.recording_voice {
            if self.playing.is_some() || s.playing_audio.is_some() {
                self.clear_playing(s);
                return true;
            }
            return false;
        }
        let mut changed = false;
        if (self.audio_speed - s.audio_speed).abs() > 1e-3 {
            self.audio_speed = s.audio_speed;
            if let Err(error) = self.playback.set_speed(self.audio_speed) {
                tracing::warn!(%error, "could not change playback speed");
            }
            changed = true;
        }
        if s.playing_audio != self.playing {
            self.playback.stop();
            self.playing = s.playing_audio.clone();
            self.audio_paused = s.audio_paused;
            self.download_requested = None;
            s.audio_position_secs = 0.0;
            s.audio_progress = 0.0;
        }
        let Some((chat, id)) = self.playing.clone() else {
            return changed;
        };
        let still_valid = s.message(&chat, &id).is_some_and(|m| !m.deleted);
        if !still_valid {
            self.clear_playing(s);
            return true;
        }
        if self.playback.status().is_some()
            && let Some(fraction) = s.audio_seek.take()
        {
            self.playback.seek(fraction);
            changed = true;
        }
        if let Some(status) = self.playback.status() {
            if status.message_id != id || status.chat_id != chat {
                return changed;
            }
            if self.playback.is_ended() {
                if s.autoplay_next_voice(&chat, &id) {
                    self.playback.stop();
                    self.playing = None;
                    self.audio_paused = false;
                    self.download_requested = None;
                    tx.wake_after(PLAYBACK_TICK);
                    return true;
                }
                self.clear_playing(s);
                return true;
            }
            if s.audio_paused != self.audio_paused {
                self.audio_paused = s.audio_paused;
                self.playback.set_paused(self.audio_paused);
            }
            let pos = status.position_secs;
            let progress = if status.duration_secs > 0.0 {
                status.progress.clamp(0.0, 1.0)
            } else {
                let dur = s
                    .message(&chat, &id)
                    .and_then(|m| match &m.kind {
                        MessageKind::Audio { duration_secs, .. } => *duration_secs,
                        MessageKind::Sticker {
                            sound: Some(sound), ..
                        } => sound.duration_secs,
                        _ => None,
                    })
                    .unwrap_or(0) as f32;
                if dur > 0.0 {
                    (pos / dur).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            };
            let ui_changed = (pos as u32) != (s.audio_position_secs as u32)
                || ((progress * 40.0) as u32) != ((s.audio_progress * 40.0) as u32);
            s.audio_position_secs = pos;
            s.audio_progress = progress;
            if !self.audio_paused {
                tx.wake_after(PLAYBACK_TICK);
            }
            return changed || ui_changed;
        }
        let source = s.message(&chat, &id).and_then(|m| match &m.kind {
            MessageKind::Audio { media, .. } => {
                Some((media.status.clone(), media.local_path.clone()))
            }
            MessageKind::Sticker {
                media,
                sound: Some(_),
            } => Some((
                media.status.clone(),
                m.kind.sound_path().filter(|p| p.is_file()),
            )),
            _ => None,
        });
        let Some((status, path)) = source else {
            self.clear_playing(s);
            return true;
        };
        match (&status, path) {
            (MediaStatus::Ready, Some(path)) => {
                if let Err(error) = self.playback.play(chat, id, &path) {
                    tracing::warn!(%error, "audio playback failed");
                    self.clear_playing(s);
                    s.push_toast(format!("Couldn't play audio: {error}"), true);
                    return true;
                }
                if let Some(fraction) = s.audio_seek.take() {
                    self.playback.seek(fraction);
                    changed = true;
                }
                self.audio_paused = s.audio_paused;
                if self.audio_paused {
                    self.playback.set_paused(true);
                } else {
                    tx.wake_after(PLAYBACK_TICK);
                }
                changed
            }
            (MediaStatus::Downloading(_), _) => changed,
            _ => {
                let target = (chat.clone(), id.clone());
                if self.download_requested.as_ref() != Some(&target) {
                    self.download_requested = Some(target);
                    s.request_media_download(chat, id) || changed
                } else {
                    changed
                }
            }
        }
    }

    fn stop_video_audio(&mut self) -> bool {
        let had_track = self.video_audio_track.take().is_some();
        if had_track {
            self.video_audio.stop();
        }
        had_track
    }

    fn sync_video_audio(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        if s.recording_voice {
            return self.stop_video_audio();
        }
        let Some(status) = s.video_playback.status() else {
            return self.stop_video_audio();
        };
        if !status.playing || status.muted || !status.has_audio {
            return self.stop_video_audio();
        }
        let Some(audio_path) = s.video_playback.audio_path().map(PathBuf::from) else {
            return self.stop_video_audio();
        };
        let matches = self.video_audio_track.as_ref().is_some_and(|(c, m, p)| {
            c == &status.chat_id && m == &status.message_id && p == &audio_path
        });
        if !matches {
            self.video_audio.stop();
            if let Err(error) =
                self.video_audio
                    .play(status.chat_id.clone(), status.message_id.clone(), &audio_path)
            {
                tracing::warn!(%error, "video audio playback failed");
                self.video_audio_track = None;
                s.video_playback.set_muted(true);
                return true;
            }
            self.video_audio_track = Some((
                status.chat_id.clone(),
                status.message_id.clone(),
                audio_path,
            ));
            if status.duration_secs > 0.0 && status.position_secs > 0.0 {
                let progress = (status.position_secs / status.duration_secs).clamp(0.0, 1.0) as f32;
                self.video_audio.seek(progress);
            }
            tx.wake_after(PLAYBACK_TICK);
            return true;
        }
        if self.video_audio.is_ended()
            && status.position_secs + 0.25 < status.duration_secs
            && status.duration_secs > 0.0
        {
            let progress = (status.position_secs / status.duration_secs).clamp(0.0, 1.0) as f32;
            self.video_audio.stop();
            if let Err(error) =
                self.video_audio
                    .play(status.chat_id.clone(), status.message_id.clone(), &audio_path)
            {
                tracing::warn!(%error, "video audio playback failed");
                self.video_audio_track = None;
                s.video_playback.set_muted(true);
                return true;
            }
            self.video_audio.seek(progress);
        } else if let Some(audio) = self.video_audio.status()
            && status.duration_secs > 0.0
        {
            let drift = (f64::from(audio.position_secs) - status.position_secs).abs();
            if drift > 0.45 {
                let progress =
                    (status.position_secs / status.duration_secs).clamp(0.0, 1.0) as f32;
                self.video_audio.seek(progress);
            }
        }
        if status.playing {
            tx.wake_after(PLAYBACK_TICK);
        }
        false
    }

    fn sync_recording(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        if self.recorder.is_recording()
            && (!s.window_visible || s.active_chat != self.recording_chat)
        {
            s.recording_voice = false;
            s.voice_recording_action = VoiceRecordingAction::Cancel;
            return self.finish_recording(s);
        }
        match (s.recording_voice, self.recorder.is_recording()) {
            (true, false) => self.start_recording(s, tx),
            (true, true) => {
                let mut changed = self.sync_recording_pause(s);
                changed |= self.poll_recording(s, tx);
                if s.recording_voice && self.recorder.is_recording() {
                    changed |= self.sync_recording_preview(s, tx);
                }
                changed
            }
            (false, true) => self.finish_recording(s),
            (false, false) => false,
        }
    }

    fn sync_recording_pause(&mut self, s: &mut AppUiState) -> bool {
        let desired = s.recording_paused;
        if desired == self.recorder.is_paused() {
            return false;
        }
        if desired {
            if let Err(error) = self.recorder.pause() {
                s.recording_paused = false;
                s.push_toast(format!("Couldn't pause recording: {error}"), true);
                return true;
            }
            self.clear_recording_preview(s);
            if let Some(chat) = self.recording_chat.clone() {
                s.dispatch(UiCommand::SetTyping {
                    chat,
                    state: PresenceState::Available,
                });
            }
        } else {
            self.clear_recording_preview(s);
            if let Err(error) = self.recorder.resume() {
                s.recording_paused = true;
                s.push_toast(format!("Couldn't resume recording: {error}"), true);
                return true;
            }
            if let Some(chat) = self.recording_chat.clone() {
                s.dispatch(UiCommand::SetTyping {
                    chat,
                    state: PresenceState::Recording,
                });
            }
        }
        true
    }

    fn clear_recording_preview(&mut self, s: &mut AppUiState) -> bool {
        let had = self.preview.status().is_some()
            || self.preview_file.is_some()
            || self.preview_playing
            || s.recording_preview_playing
            || s.recording_preview_progress > 0.0
            || s.recording_preview_position_secs > 0.0;
        self.preview.stop();
        self.preview_playing = false;
        if let Some(path) = self.preview_file.take() {
            let _ = std::fs::remove_file(path);
        }
        s.recording_preview_playing = false;
        s.recording_preview_position_secs = 0.0;
        s.recording_preview_progress = 0.0;
        had
    }

    fn sync_recording_preview(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        if !s.recording_paused {
            return self.clear_recording_preview(s);
        }
        let mut changed = false;
        if !s.recording_preview_playing {
            if self.preview_playing {
                self.preview.set_paused(true);
                self.preview_playing = false;
                if let Some(status) = self.preview.status() {
                    s.recording_preview_progress = status.progress.clamp(0.0, 1.0);
                    s.recording_preview_position_secs = status.position_secs;
                }
                changed = true;
            }
            return changed;
        }
        if self.preview_file.is_none() {
            match self.recorder.preview() {
                Ok(Some(preview)) => self.preview_file = Some(preview.path),
                Ok(None) => {
                    s.recording_preview_playing = false;
                    s.recording_preview_progress = 0.0;
                    s.recording_preview_position_secs = 0.0;
                    return true;
                }
                Err(error) => {
                    s.recording_preview_playing = false;
                    s.push_toast(format!("Couldn't preview recording: {error}"), true);
                    return true;
                }
            }
        }
        let Some(path) = self.preview_file.clone() else {
            return changed;
        };
        if !self.preview_playing {
            let chat = ChatId::new("__voice_preview__");
            let id = MessageId::new("preview");
            match self.preview.play(chat, id, &path) {
                Ok(()) => {
                    self.preview_playing = true;
                    changed = true;
                }
                Err(error) => {
                    s.recording_preview_playing = false;
                    s.push_toast(format!("Couldn't play the preview: {error}"), true);
                    return true;
                }
            }
        }
        if self.preview.is_ended() {
            let duration = self
                .preview
                .status()
                .map_or(0.0, |status| status.duration_secs);
            self.preview_playing = false;
            s.recording_preview_playing = false;
            s.recording_preview_position_secs = duration;
            s.recording_preview_progress = 1.0;
            return true;
        }
        if let Some(status) = self.preview.status() {
            let progress = status.progress.clamp(0.0, 1.0);
            if (progress - s.recording_preview_progress).abs() > 0.0001
                || (status.position_secs - s.recording_preview_position_secs).abs() > 0.01
            {
                s.recording_preview_progress = progress;
                s.recording_preview_position_secs = status.position_secs;
                changed = true;
            }
        }
        if self.preview_playing {
            tx.wake_after(PLAYBACK_TICK);
        }
        changed
    }

    fn start_recording(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        self.clear_playing(s);
        s.stop_video_playback();
        self.clear_recording_preview(s);
        s.reset_recording_state();
        let Some(chat) = s.active_chat.clone() else {
            s.recording_voice = false;
            return true;
        };
        if let Err(error) = self.recorder.start() {
            s.recording_voice = false;
            s.push_toast(format!("Couldn't record: {error}"), true);
            return true;
        }
        s.voice_recording_action = VoiceRecordingAction::None;
        s.dispatch(UiCommand::SetTyping {
            chat: chat.clone(),
            state: PresenceState::Recording,
        });
        self.recording_chat = Some(chat);
        self.recording_secs = 0;
        tx.wake_after(RECORDING_TICK);
        true
    }

    fn poll_recording(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        let mut changed = false;
        if let Some(status) = self.recorder.poll() {
            let paused = status.phase == RecordingPhase::Paused;
            s.recording_level.set(if paused { 0.0 } else { status.level });
            s.recording_elapsed_secs = status.elapsed_secs;
            let secs = status.elapsed_secs as u32;
            if secs != self.recording_secs {
                self.recording_secs = secs;
                changed = true;
            }
            if let RecordingPhase::Interrupted(reason) = status.phase {
                s.push_toast(format!("Recording stopped: {reason}"), true);
                s.recording_voice = false;
                s.voice_recording_action = VoiceRecordingAction::Send;
                self.finish_recording(s);
                return true;
            }
        }
        if !s.recording_paused {
            tx.wake_after(RECORDING_TICK);
        }
        changed
    }

    fn finish_recording(&mut self, s: &mut AppUiState) -> bool {
        self.clear_recording_preview(s);
        s.reset_recording_state();
        let action = std::mem::take(&mut s.voice_recording_action);
        let chat = self.recording_chat.take();
        s.recording_level.set(0.0);
        s.recording_elapsed_secs = 0.0;
        if let Some(chat) = &chat {
            s.dispatch(UiCommand::SetTyping {
                chat: chat.clone(),
                state: PresenceState::Available,
            });
        }
        match (action, chat) {
            (VoiceRecordingAction::Send, Some(chat)) => {
                if self.recorder.is_paused() {
                    let _ = self.recorder.resume();
                }
                match self.recorder.finish() {
                    Ok(note) => {
                        let (reply_to, reply_chat) =
                            s.reply_to.take().map_or((None, None), |q| {
                                (Some(q.message_id), q.remote_jid)
                            });
                        s.prepare_for_send(&chat);
                        s.dispatch(UiCommand::SendVoiceNote {
                            chat,
                            path: note.path,
                            duration_secs: note.duration_secs,
                            waveform: note.waveform,
                            reply_to,
                            reply_chat,
                        });
                    }
                    Err(crate::media::MediaError::TooShort) => {
                        s.push_toast("Hold on a little longer to record a voice message", false);
                    }
                    Err(error) => {
                        s.push_toast(format!("Couldn't save the recording: {error}"), true)
                    }
                }
            }
            _ => self.recorder.cancel(),
        }
        true
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct DevStateSnapshot {
    active_chat: Option<String>,
    filter: ChatFilter,
    drafts: HashMap<String, String>,
    composer_draft: String,
    info_drawer_open: bool,
    settings_open: bool,
    search_input: String,
}

pub fn save_dev_state(s: &AppUiState) -> Vec<u8> {
    let mut drafts: HashMap<String, String> = s
        .drafts
        .iter()
        .map(|(k, v)| (k.as_str().to_owned(), v.clone()))
        .collect();
    if let Some(active) = &s.active_chat {
        if s.composer_draft.text.is_empty() {
            drafts.remove(active.as_str());
        } else {
            drafts.insert(active.as_str().to_owned(), s.composer_draft.text.clone());
        }
    }
    let snapshot = DevStateSnapshot {
        active_chat: s.active_chat.as_ref().map(|id| id.as_str().to_owned()),
        filter: s.filter.clone(),
        drafts,
        composer_draft: s.composer_draft.text.clone(),
        info_drawer_open: s.info_drawer_open,
        settings_open: s.settings_open,
        search_input: s.search_input.text.clone(),
    };
    serde_json::to_vec(&snapshot).unwrap_or_default()
}

pub fn restore_dev_state(s: &mut AppUiState, bytes: Vec<u8>) {
    let Ok(snapshot) = serde_json::from_slice::<DevStateSnapshot>(&bytes) else {
        return;
    };
    s.filter = snapshot.filter;
    s.active_chat = snapshot.active_chat.map(ChatId::new);
    s.drafts = snapshot
        .drafts
        .into_iter()
        .map(|(k, v)| (ChatId::new(k), v))
        .collect();
    s.composer_draft = rune::TextEdit::new(snapshot.composer_draft);
    s.info_drawer_open = snapshot.info_drawer_open;
    s.settings_open = snapshot.settings_open;
    s.search_input = rune::TextEdit::new(snapshot.search_input);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_state_round_trips_active_chat_and_drafts() {
        let mut original = AppUiState::default();
        let chat = ChatId::new("15551234567@s.whatsapp.net");
        original.active_chat = Some(chat.clone());
        original.filter = ChatFilter::Groups;
        original.composer_draft = rune::TextEdit::new("hello there");
        original.info_drawer_open = true;
        original.settings_open = true;
        original.search_input = rune::TextEdit::new("ada");

        let bytes = save_dev_state(&original);
        let mut restored = AppUiState::default();
        restore_dev_state(&mut restored, bytes);

        assert_eq!(restored.active_chat, Some(chat.clone()));
        assert_eq!(restored.filter, ChatFilter::Groups);
        assert_eq!(restored.composer_draft.text, "hello there");
        assert_eq!(
            restored.drafts.get(&chat).map(String::as_str),
            Some("hello there")
        );
        assert!(restored.info_drawer_open);
        assert!(restored.settings_open);
        assert_eq!(restored.search_input.text, "ada");
    }
}
