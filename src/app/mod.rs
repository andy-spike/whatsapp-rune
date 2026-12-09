//! The running desktop app: lifecycle hooks, the per-frame `poll`, and the glue between the UI
//! state and the worker, notifications, tray, audio playback and voice recording.
//!
//! Everything that is not plain UI state lives in a thread-local [`DesktopRuntime`] on the UI
//! thread. It is created by [`start`] (from `App::on_ready`, which headless `--snap` runs skip),
//! so snapshots and unit tests never touch the network, D-Bus or audio hardware.

pub mod demo;

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rune::{AppHandle, Tray, Tx};

use crate::bridge::{self, AppBridge, BackendEvent, UiCommand};
use crate::desktop::{self, AppPaths, DesktopNotifier, NotificationAction, TrayAction};
use crate::domain::{ChatId, ConnectionState, MediaStatus, MessageId, MessageKind, PresenceState};
use crate::media::{AudioPlayback, RecordingPhase, VoiceRecorder};
use crate::storage::SqliteChatStore;
use crate::ui::{AppUiState, VoiceRecordingAction};
use crate::whatsapp::{self, WorkerConfig};

/// Media cache cap; older files are pruned in the background at startup.
pub const MEDIA_CACHE_MAX_BYTES: u64 = 512 * 1024 * 1024;
/// Recorder level/timer refresh while recording (~30 Hz).
const RECORDING_TICK: Duration = Duration::from_millis(33);

static WORKER: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

thread_local! {
    static RUNTIME: RefCell<Option<DesktopRuntime>> = const { RefCell::new(None) };
}

/// Desktop services owned by the UI thread.
pub struct DesktopRuntime {
    handle: AppHandle<AppUiState>,
    notifier: Option<DesktopNotifier>,
    notify_rx: Option<Receiver<NotificationAction>>,
    tray: Option<Tray>,
    tray_rx: Option<Receiver<TrayAction>>,
    playback: AudioPlayback,
    recorder: VoiceRecorder,
    events: Vec<BackendEvent>,
    /// Last `(unread, connected, visible)` pushed to the tray and badge.
    tray_state: Option<(u32, bool, bool)>,
    last_active_chat: Option<ChatId>,
    /// What `playback` is playing (or waiting to download).
    playing: Option<(ChatId, MessageId)>,
    download_requested: Option<(ChatId, MessageId)>,
    /// Chat (and quoted message) a recording in progress belongs to.
    recording_chat: Option<ChatId>,
    recording_secs: u32,
    /// The next window close hides to the tray even without the setting (tray menu "Hide").
    hiding: bool,
    shut_down: bool,
    /// Set by `ImageCache`'s waker so newly decoded avatars/photos always trigger a repaint.
    images_dirty: Arc<AtomicBool>,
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

    let prune_dir = paths.media_cache_dir.clone();
    let _ = std::thread::Builder::new()
        .name("media-cache-prune".into())
        .spawn(move || {
            if let Err(error) = crate::media::prune_cache(&prune_dir, MEDIA_CACHE_MAX_BYTES) {
                tracing::warn!(%error, "media cache prune failed");
            }
        });

    let (ui_end, worker_end) = bridge::channel(Some(wake.clone()));
    match SqliteChatStore::open(&paths.app_db) {
        Ok(store) => {
            let worker = whatsapp::spawn_worker(
                WorkerConfig {
                    session_db_path: paths.session_db,
                    media_cache_dir: paths.media_cache_dir.clone(),
                },
                Arc::new(store),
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

/// Starts every background service. Call once, on the UI thread, after the first frame.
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
    let images_dirty = Arc::new(AtomicBool::new(false));
    let image_wake_dirty = images_dirty.clone();
    let image_wake_handle = handle.clone();
    let image_wake: rune::Waker = Arc::new(move || {
        image_wake_dirty.store(true, Ordering::Release);
        image_wake_handle.wake();
    });

    RUNTIME.with(|rt| {
        *rt.borrow_mut() = Some(DesktopRuntime {
            handle: handle.clone(),
            notifier: Some(notifier),
            notify_rx: Some(notify_rx),
            tray,
            tray_rx,
            playback,
            recorder: VoiceRecorder::new(media_cache_dir),
            events: Vec::new(),
            tray_state: None,
            last_active_chat: None,
            playing: None,
            download_requested: None,
            recording_chat: None,
            recording_secs: 0,
            hiding: false,
            shut_down: false,
            images_dirty,
        });
    });

    // The bridge and image cache move into state on the UI thread's next turn.
    handle.update(move |s: &mut AppUiState, _tx| {
        s.image_cache = Some(rune::ImageCache::new(image_wake));
        if let Some(app_bridge) = app_bridge {
            s.bridge = Some(app_bridge);
            s.dispatch(UiCommand::Connect);
        }
        if let Some(message) = startup_error {
            s.push_toast(message, true);
        }
    });
}

/// Waits up to `timeout` for the worker to finish after `Shutdown` (session database flush).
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

// ---------------------------------------------------------------------------------------------
// AppSpec / App hooks
// ---------------------------------------------------------------------------------------------

/// `AppSpec::poll`. Does nothing without a runtime (headless) and nothing at rest: every
/// branch only acts on a queued event or a state transition.
pub fn poll(s: &mut AppUiState, _t: f64, tx: &mut Tx) -> bool {
    with_runtime(|rt| rt.poll(s, tx)).unwrap_or(false)
}

/// `App::on_focus`.
pub fn on_focus(s: &mut AppUiState, focused: bool, _tx: &mut Tx) {
    if s.window_focused == focused {
        return;
    }
    s.window_focused = focused;
    if focused {
        s.window_visible = true;
        if let Some(chat) = s.active_chat.clone() {
            with_runtime(|rt| {
                if let Some(n) = &rt.notifier {
                    n.clear_chat(&chat);
                }
            });
        }
    }
    s.dispatch(UiCommand::SetOnline(focused));
}

/// `App::on_visibility`.
pub fn on_visibility(s: &mut AppUiState, visible: bool, tx: &mut Tx) {
    s.window_visible = visible;
    tx.request_poll();
}

/// `App::on_close`: hide to the tray when it is enabled and a tray host shows the icon,
/// otherwise shut down.
pub fn on_close(s: &mut AppUiState, tx: &mut Tx) {
    let keep = with_runtime(|rt| {
        let hiding = std::mem::take(&mut rt.hiding);
        // `None` means the host has not answered yet; only `Some(false)` is a known miss.
        let tray_shown = rt.tray.as_ref().is_some_and(|t| t.host_shown() != Some(false));
        tray_shown && (hiding || s.settings.keep_running_in_tray)
    })
    .unwrap_or(false);
    if keep {
        s.window_visible = false;
        s.window_focused = false;
        tx.request_poll();
    } else {
        shutdown(s);
        tx.quit();
    }
}

/// `App::on_quit`: every quit path ends the worker cleanly.
pub fn on_quit(s: &mut AppUiState, _tx: &mut Tx) {
    shutdown(s);
}

fn shutdown(s: &mut AppUiState) {
    let first = with_runtime(|rt| {
        let first = !rt.shut_down;
        rt.shut_down = true;
        rt.playback.stop();
        rt.recorder.cancel();
        rt.tray = None;
        first
    })
    .unwrap_or(true);
    if first && s.bridge.is_some() {
        s.dispatch(UiCommand::Shutdown);
    }
}

impl DesktopRuntime {
    fn poll(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        let mut changed = self.images_dirty.swap(false, Ordering::AcqRel);
        changed |= self.drain_backend(s);
        changed |= self.drain_notifications(s);
        changed |= self.drain_tray(s, tx);
        changed |= self.sync_playback(s);
        changed |= self.sync_recording(s, tx);

        if self.last_active_chat != s.active_chat {
            self.last_active_chat = s.active_chat.clone();
            if let (Some(chat), Some(n)) = (&s.active_chat, &self.notifier) {
                n.clear_chat(chat);
            }
        }
        self.sync_tray(s);
        changed
    }

    fn drain_backend(&mut self, s: &mut AppUiState) -> bool {
        let Some(app_bridge) = &s.bridge else {
            return false;
        };
        if !app_bridge.drain_events(&mut self.events) {
            return false;
        }
        for event in self.events.drain(..) {
            if let BackendEvent::Notify(payload) = &event
                && let Some(n) = &self.notifier
            {
                n.post(payload, s.active_chat.as_ref(), s.window_focused, &s.settings);
            }
            let logged_out = matches!(event, BackendEvent::LoggedOut);
            s.apply_event(event);
            if logged_out {
                // The worker dropped its session; start a new one so a fresh QR code appears.
                s.dispatch(UiCommand::Connect);
            }
        }
        true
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
                    s.dispatch(UiCommand::SendText {
                        chat: chat.clone(),
                        text,
                        reply_to: None,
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
                    // `on_quit` sends `Shutdown`.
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
        self.playing = None;
        s.playing_audio = None;
    }

    /// Starts, switches or stops playback to follow `s.playing_audio`, and clears it once the
    /// clip ends (the player wakes the UI then).
    fn sync_playback(&mut self, s: &mut AppUiState) -> bool {
        if s.playing_audio != self.playing {
            self.playback.stop();
            self.playing = s.playing_audio.clone();
            self.download_requested = None;
        }
        let Some((chat, id)) = self.playing.clone() else {
            return false;
        };
        if let Some(status) = self.playback.status() {
            if status.playing || status.message_id != id || status.chat_id != chat {
                return false;
            }
            self.clear_playing(s);
            return true;
        }
        let media = s.message(&chat, &id).and_then(|m| match &m.kind {
            MessageKind::Audio { media, .. } => Some(media.clone()),
            _ => None,
        });
        let Some(media) = media else {
            self.clear_playing(s);
            return true;
        };
        match (&media.status, media.local_path) {
            (MediaStatus::Ready, Some(path)) => {
                if let Err(error) = self.playback.play(chat, id, &path) {
                    tracing::warn!(%error, "audio playback failed");
                    self.clear_playing(s);
                    s.push_toast(format!("Couldn't play audio: {error}"), true);
                    return true;
                }
                false
            }
            (MediaStatus::Downloading(_), _) => false,
            _ => {
                let target = (chat.clone(), id.clone());
                if self.download_requested.as_ref() != Some(&target) {
                    self.download_requested = Some(target);
                    s.dispatch(UiCommand::DownloadMedia {
                        chat,
                        message_id: id,
                    });
                }
                false
            }
        }
    }

    /// Drives the recorder from `s.recording_voice` and the bar's Send / Cancel choice.
    fn sync_recording(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        match (s.recording_voice, self.recorder.is_recording()) {
            (true, false) => self.start_recording(s, tx),
            (true, true) => self.poll_recording(s, tx),
            (false, true) => self.finish_recording(s),
            (false, false) => false,
        }
    }

    fn start_recording(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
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
        false
    }

    fn poll_recording(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        let mut changed = false;
        if let Some(status) = self.recorder.poll() {
            s.recording_level.set(status.level);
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
        tx.wake_after(RECORDING_TICK);
        changed
    }

    fn finish_recording(&mut self, s: &mut AppUiState) -> bool {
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
            (VoiceRecordingAction::Send, Some(chat)) => match self.recorder.finish() {
                Ok(note) => {
                    let reply_to = s.reply_to.take().map(|q| q.message_id);
                    s.dispatch(UiCommand::SendVoiceNote {
                        chat,
                        path: note.path,
                        duration_secs: note.duration_secs,
                        waveform: note.waveform,
                        reply_to,
                    });
                }
                Err(crate::media::MediaError::TooShort) => {
                    s.push_toast("Hold on a little longer to record a voice message", false);
                }
                Err(error) => s.push_toast(format!("Couldn't save the recording: {error}"), true),
            },
            _ => self.recorder.cancel(),
        }
        true
    }
}
