mod camera;
pub mod demo;
mod dev_state;
pub mod logging;
mod playback;
mod recording;
mod runtime;
mod worker;

pub use dev_state::{restore_dev_state, save_dev_state};
use runtime::DesktopRuntime;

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
use crate::ui::state::{
    ActiveChatEvent, AudioEvent, DEFAULT_MESSAGE_PAGE_SIZE, InfoDrawerEvent, SettingsEvent,
    TypingEvent, TypingPhase, WindowEvent,
};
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

fn with_runtime<R>(f: impl FnOnce(&mut DesktopRuntime) -> R) -> Option<R> {
    RUNTIME.with(|rt| rt.borrow_mut().as_mut().map(f))
}

pub fn startup_state() -> AppUiState {
    let mut state = AppUiState::default();
    let has_scene = std::env::args().any(|arg| arg == "--scene" || arg == "--playground");
    if !rune::is_headless() && !has_scene {
        state.app_lock.state = crate::ui::state::AppLockState::Unknown;
    }
    state
}

pub fn start(handle: AppHandle<AppUiState>) {
    if RUNTIME.with(|rt| rt.borrow().is_some()) {
        return;
    }
    let wake_handle = handle.clone();
    let wake: rune::Waker = Arc::new(move || wake_handle.wake());

    let (app_bridge, media_cache_dir, startup_error, video_display) =
        worker::init_worker_and_cache(&wake);
    let (notifier, notify_rx) = DesktopNotifier::register(Some(wake.clone()));
    let (tray, tray_rx) = match desktop::spawn_tray(0, false, false, Some(wake.clone())) {
        Some((tray, rx)) => (Some(tray), Some(rx)),
        None => (None, None),
    };
    let photo_camera = Arc::new(Mutex::new(None));
    let shared_photo_camera = photo_camera.clone();
    let start_hidden = rune::extra_args().iter().any(|arg| arg == "--hidden") && tray.is_some();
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
            recorder: VoiceRecorder::new(media_cache_dir.clone()),
            photo_camera,
            camera_frame_seq: 0,
            media_cache_dir,
            wake: wake.clone(),
            events: Vec::new(),
            video_display,
            tray_state: None,
            last_active_chat: None,
            last_ringing_call: None,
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
    let hide_handle = handle.clone();
    handle.update(move |s: &mut AppUiState, _tx| {
        if start_hidden {
            let _ = s.window_step(crate::ui::state::WindowEvent::HideAndBlur);
        }
        s.runtime.image_cache = Some(rune::ImageCache::new(image_wake));
        s.media.media_cache_dir = Some(ui_cache_dir.clone());
        s.media.video_waker = Some(video_wake.clone());
        s.media.video_playback.set_waker(video_wake.clone());
        s.runtime.waker = Some(wake.clone());
        let stop_camera = shared_photo_camera.clone();
        s.runtime.stop_photo_camera = Some(Arc::new(move || {
            camera::stop_shared_photo_camera(&stop_camera);
        }));
        if let Some(app_bridge) = app_bridge {
            s.runtime.bridge = Some(app_bridge);
            s.dispatch(UiCommand::Connect);
            s.dispatch(UiCommand::LoadStickers);
            s.dispatch(UiCommand::LoadOwnProfile);
            s.dispatch(UiCommand::SetOnline(s.runtime.window.is_focused()));
            if s.chat_list.filter != ChatFilter::All {
                s.dispatch(UiCommand::LoadChats {
                    filter: s.chat_list.filter.clone(),
                });
            }
            if let Some(chat) = s.chat.active_chat.id_cloned() {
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
    if start_hidden {
        hide_handle.hide();
    }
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
    changed |= s.poll_incoming_call(t, tx);
    changed |= s.poll_video_playback(t, tx);
    changed |= s.media.lightbox.waiting();
    changed |= s.poll_location_lookup();
    changed |= s.app_lock_poll(t, tx);
    s.sync_spell_check_language();
    changed |= s.flush_announcements(tx);
    if s.composer
        .create_location_dialog
        .as_ref()
        .is_some_and(|dialog| dialog.is_looking_up())
    {
        tx.wake_after(Duration::from_millis(100));
    }
    changed |= with_runtime(|rt| rt.poll(s, tx)).unwrap_or(false);
    apply_view_requests(s, tx);
    changed
}

fn apply_view_requests(s: &mut AppUiState, tx: &mut Tx) {
    if s.chat.requests.scroll_bottom.is_pending() {
        s.clear_scroll_bottom();
        tx.scroll_to_bottom_instant(TIMELINE_KEY);
    }
    if let Some((chat, msg_id)) = s.take_reveal()
        && s.chat.active_chat.id() == Some(&chat)
    {
        tx.scroll_center_in(TIMELINE_KEY, message_key(&msg_id));
    }
    if s.chat.requests.focus_composer.is_pending() {
        s.clear_focus_composer();
        if s.chat.active_chat.is_some()
            && !s.search.quick_switcher.is_open()
            && !s.settings_ui.is_open()
            && !s.profile.panel.is_open()
            && !s.contacts.new_chat_phase.is_open()
            && !s.starred.is_open()
            && s.dialogs.forward_dialog.is_none()
            && !s.media.gallery.is_open()
            && s.contacts.security_code.is_none()
            && s.contacts.confirm_block_user.is_none()
            && s.dialogs.report_dialog.is_none()
            && s.settings_ui.confirm_delete_chat.is_closed()
            && s.settings_ui.confirm_clear_chat.is_closed()
            && !s.calls.confirm_clear.is_open()
            && s.settings_ui.confirm_delete_for_everyone.is_closed()
            && s.status.status_viewer.is_none()
            && s.status.status_post_dialog.is_none()
            && !s.calls.link_dialog.is_open()
            && !s.search.chat_search.is_open()
            && !s.camera.is_open()
            && !s.export.is_open()
            && !s.storage.is_open()
            && !s.storage.is_confirming()
            && !s.media_view.is_open()
        {
            tx.focus(COMPOSER_INPUT_KEY, false);
        }
    }
}

pub fn on_ime_activity(s: &mut AppUiState, _ime: &rune::Ime, _tx: &mut Tx) -> bool {
    s.app_lock_note_activity();
    false
}

pub fn on_focus(s: &mut AppUiState, focused: bool, _tx: &mut Tx) {
    if s.runtime.window.is_focused() == focused {
        return;
    }
    let _ = s.window_step(WindowEvent::Focus(focused));
    if focused {
        s.mark_active_chat_read();
        if let Some(chat) = s.chat.active_chat.id_cloned()
            && s.chat.timeline.is_at_bottom()
            && !s.chat.viewing_around.contains(&chat)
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
    let _ = s.window_step(WindowEvent::Visibility(visible));
    if !visible {
        s.cancel_voice_recording(false);
        s.close_camera_dialog();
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
        let _ = s.window_step(WindowEvent::HideAndBlur);
        s.cancel_voice_recording(false);
        s.close_camera_dialog();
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
        rt.stop_photo_camera();
        rt.tray = None;
        first
    })
    .unwrap_or(true);
    if first {
        s.clear_pending_attachments();
    }
    if first && s.runtime.bridge.is_some() {
        s.dispatch(UiCommand::Shutdown);
    }
}
