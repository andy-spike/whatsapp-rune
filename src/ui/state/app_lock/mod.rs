use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Instant;

use rune::{TextEdit, WakeKey};
use zeroize::Zeroize;

use super::*;
use crate::domain::{
    AppLockPasswordError, app_lock_lockout_remaining, hash_app_lock_password,
    validate_new_app_lock_password, verify_app_lock_password,
};

pub const APP_LOCK_WAKE_KEY: WakeKey = WakeKey::new(0x41A1_0C01);

pub fn secret_text_edit() -> TextEdit {
    let mut edit = TextEdit::default();
    edit.set_secure(true);
    edit
}

pub fn clear_secret_text(text: &mut TextEdit) {
    text.text.zeroize();
    *text = secret_text_edit();
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AppLockState {
    Unknown,
    #[default]
    Disabled,
    Locked,
    Unlocking,
    LoggingOut,
    LoggingOutFromLocked,
    Unlocked,
}

impl AppLockState {
    pub fn is_locked(self) -> bool {
        matches!(
            self,
            Self::Unknown
                | Self::Locked
                | Self::Unlocking
                | Self::LoggingOut
                | Self::LoggingOutFromLocked
        )
    }

    pub fn is_unlocked(self) -> bool {
        matches!(self, Self::Unlocked)
    }

    pub fn has_password(self) -> bool {
        !matches!(self, Self::Disabled | Self::Unknown)
    }
}

mod lockout;
mod setup;
pub use setup::{
    AppLockSetupAction, AppLockSetupEvent, AppLockSetupPhase, AppLockSetupState,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppLockCryptoPurpose {
    Unlock,
    VerifyCurrent(AppLockSetupAction),
    HashNew(AppLockSetupAction),
}

pub enum AppLockCryptoRequest {
    VerifyUnlock {
        password: String,
        hash: String,
    },
    VerifyCurrent {
        password: String,
        hash: String,
        action: AppLockSetupAction,
    },
    HashNew {
        password: String,
        action: AppLockSetupAction,
    },
}

impl AppLockCryptoRequest {
    pub fn purpose(&self) -> AppLockCryptoPurpose {
        match self {
            Self::VerifyUnlock { .. } => AppLockCryptoPurpose::Unlock,
            Self::VerifyCurrent { action, .. } => {
                AppLockCryptoPurpose::VerifyCurrent(*action)
            }
            Self::HashNew { action, .. } => AppLockCryptoPurpose::HashNew(*action),
        }
    }

    pub fn run(mut self) -> AppLockCryptoOutcome {
        let outcome = match &self {
            Self::VerifyUnlock { password, hash } | Self::VerifyCurrent { password, hash, .. } => {
                AppLockCryptoOutcome::Verified {
                    ok: verify_app_lock_password(password, hash),
                }
            }
            Self::HashNew { password, .. } => AppLockCryptoOutcome::Hashed {
                result: hash_app_lock_password(password),
            },
        };
        match &mut self {
            Self::VerifyUnlock { password, .. }
            | Self::VerifyCurrent { password, .. }
            | Self::HashNew { password, .. } => password.zeroize(),
        }
        outcome
    }
}

impl Drop for AppLockCryptoRequest {
    fn drop(&mut self) {
        match self {
            Self::VerifyUnlock { password, .. }
            | Self::VerifyCurrent { password, .. }
            | Self::HashNew { password, .. } => password.zeroize(),
        }
    }
}

pub enum AppLockCryptoOutcome {
    Verified { ok: bool },
    Hashed { result: Result<String, AppLockPasswordError> },
}

pub struct AppLockCryptoResult {
    pub purpose: AppLockCryptoPurpose,
    pub generation: u64,
    pub outcome: AppLockCryptoOutcome,
}

pub enum AppLockEvent {
    SettingsLoaded {
        has_password: bool,
    },
    LockNow {
        has_password: bool,
    },
    Activity,
    AutoLock {
        timeout_secs: u32,
        has_password: bool,
    },
    Submit {
        hash: Option<String>,
        now: i64,
        lockout_until: i64,
    },
    UnlockFinished {
        ok: bool,
    },
    RequestForgot,
    CancelForgot,
    StartLogout,
    LoggedOut {
        has_password: bool,
    },
    LogoutFailed {
        message: String,
        has_password: bool,
    },
    SettingsLoadFailed {
        message: String,
    },
}

pub struct AppLockUi {
    pub state: AppLockState,
    pub input: TextEdit,
    pub error: Option<String>,
    pub forgot_confirm: ConfirmPhase,
    pub setup: AppLockSetupState,
    pub last_activity_at: Option<Instant>,
    pub last_activity_wall: Option<i64>,
    pub crypto_rx: Option<Receiver<AppLockCryptoResult>>,
    pub crypto_generation: u64,
    pub settings_error: Option<String>,
    pub startup_backup: Option<DatabaseBackupInfo>,
    pub confirm_restore_backup: ConfirmPhase,
}

impl Default for AppLockUi {
    fn default() -> Self {
        Self {
            state: AppLockState::default(),
            input: secret_text_edit(),
            error: None,
            forgot_confirm: ConfirmPhase::default(),
            setup: AppLockSetupState::default(),
            last_activity_at: None,
            last_activity_wall: None,
            crypto_rx: None,
            crypto_generation: 0,
            settings_error: None,
            startup_backup: None,
            confirm_restore_backup: ConfirmPhase::default(),
        }
    }
}

impl AppLockUi {
    pub fn is_locked(&self) -> bool {
        self.state.is_locked()
    }

    fn lock(&mut self) -> Effect {
        clear_secret_text(&mut self.input);
        self.error = None;
        self.forgot_confirm = ConfirmPhase::Closed;
        self.setup.step(AppLockSetupEvent::Close);
        self.clear_activity();
        self.state = AppLockState::Locked;
        Effect::changed(true)
            .with_side(SideEffect::ClearNotifications)
            .command(UiCommand::SetOnline(false))
    }

    fn disable(&mut self) -> bool {
        let changed = self.state != AppLockState::Disabled
            || self.error.is_some()
            || self.forgot_confirm.is_open()
            || self.setup.phase.is_open();
        clear_secret_text(&mut self.input);
        self.error = None;
        self.forgot_confirm = ConfirmPhase::Closed;
        self.setup.step(AppLockSetupEvent::Close);
        self.clear_activity();
        self.state = AppLockState::Disabled;
        changed
    }

    pub fn step(&mut self, event: AppLockEvent) -> Effect {
        match event {
            AppLockEvent::SettingsLoaded { has_password } => {
                if self.last_activity_at.is_none() {
                    self.record_activity();
                }
                let cleared_error = self.settings_error.take().is_some();
                let cleared_backup = self.startup_backup.take().is_some();
                let closed_confirm = self.confirm_restore_backup.is_open();
                self.confirm_restore_backup = ConfirmPhase::Closed;
                let error_cleared = cleared_error || cleared_backup || closed_confirm;
                if !has_password {
                    if matches!(self.state, AppLockState::Unknown | AppLockState::Disabled) {
                        return Effect::changed(self.disable() || error_cleared);
                    }
                    return Effect::changed(error_cleared);
                }
                if matches!(self.state, AppLockState::Unknown | AppLockState::Disabled) {
                    self.error = None;
                    self.state = AppLockState::Locked;
                    return Effect::changed(true).command(UiCommand::SetOnline(false));
                }
                Effect::changed(error_cleared)
            }
            AppLockEvent::SettingsLoadFailed { message } => {
                if !matches!(self.state, AppLockState::Unknown) {
                    return Effect::none();
                }
                clear_secret_text(&mut self.input);
                self.error = None;
                self.forgot_confirm = ConfirmPhase::Closed;
                self.setup.step(AppLockSetupEvent::Close);
                let changed = self.settings_error.as_deref() != Some(message.as_str());
                self.settings_error = Some(message);
                Effect::changed(changed)
            }
            AppLockEvent::LockNow { has_password } => {
                if has_password && matches!(self.state, AppLockState::Unlocked) {
                    self.lock()
                } else {
                    Effect::none()
                }
            }
            AppLockEvent::Activity => {
                if matches!(self.state, AppLockState::Unlocked) {
                    self.record_activity();
                }
                Effect::none()
            }
            AppLockEvent::AutoLock {
                timeout_secs,
                has_password,
            } => {
                let now = crate::ui::format::now_ts();
                if has_password
                    && matches!(self.state, AppLockState::Unlocked)
                    && timeout_secs > 0
                    && self
                        .idle_elapsed_secs(now)
                        .is_some_and(|elapsed| elapsed >= u64::from(timeout_secs))
                {
                    self.lock()
                } else {
                    Effect::none()
                }
            }
            AppLockEvent::Submit {
                hash,
                now,
                lockout_until,
            } => {
                if !matches!(self.state, AppLockState::Locked)
                    || self.forgot_confirm.is_open()
                {
                    return Effect::none();
                }
                if lockout_until > now {
                    self.error = Some("Too many attempts".to_owned());
                    return Effect::changed(true);
                }
                let Some(hash) = hash.filter(|hash| !hash.is_empty()) else {
                    return Effect::none();
                };
                if self.input.text.is_empty() {
                    self.error = Some("Enter your password".to_owned());
                    return Effect::changed(true);
                }
                let password = std::mem::take(&mut self.input.text);
                clear_secret_text(&mut self.input);
                self.error = None;
                self.state = AppLockState::Unlocking;
                Effect::changed(true).with_side(SideEffect::AppLockCrypto(
                    AppLockCryptoRequest::VerifyUnlock { password, hash },
                ))
            }
            AppLockEvent::UnlockFinished { ok } => {
                if !matches!(self.state, AppLockState::Unlocking) {
                    return Effect::none();
                }
                if ok {
                    clear_secret_text(&mut self.input);
                    self.error = None;
                    self.forgot_confirm = ConfirmPhase::Closed;
                    self.record_activity();
                    self.state = AppLockState::Unlocked;
                } else {
                    clear_secret_text(&mut self.input);
                    self.error = Some("Incorrect password".to_owned());
                    self.state = AppLockState::Locked;
                }
                Effect::changed(true)
            }
            AppLockEvent::RequestForgot => {
                if matches!(self.state, AppLockState::Locked) && !self.forgot_confirm.is_open() {
                    self.forgot_confirm = ConfirmPhase::Confirming;
                    Effect::changed(true)
                } else {
                    Effect::none()
                }
            }
            AppLockEvent::CancelForgot => {
                if self.forgot_confirm.is_open() && matches!(self.state, AppLockState::Locked) {
                    self.forgot_confirm = ConfirmPhase::Closed;
                    Effect::changed(true)
                } else {
                    Effect::none()
                }
            }
            AppLockEvent::StartLogout => {
                let next = match self.state {
                    AppLockState::Locked => Some(AppLockState::LoggingOutFromLocked),
                    AppLockState::Disabled | AppLockState::Unlocked => {
                        Some(AppLockState::LoggingOut)
                    }
                    _ => None,
                };
                if let Some(next_state) = next {
                    clear_secret_text(&mut self.input);
                    self.error = None;
                    self.forgot_confirm = ConfirmPhase::Closed;
                    self.setup.step(AppLockSetupEvent::Close);
                    self.clear_activity();
                    self.state = next_state;
                    Effect::changed(true)
                        .with_side(SideEffect::ClearNotifications)
                        .command(UiCommand::SetOnline(false))
                } else {
                    Effect::none()
                }
            }
            AppLockEvent::LoggedOut { has_password } => {
                if has_password {
                    let changed = self.state != AppLockState::Locked;
                    let mut effect = self.lock();
                    effect.changed = changed;
                    effect
                } else {
                    Effect::changed(self.disable())
                }
            }
            AppLockEvent::LogoutFailed {
                message,
                has_password,
            } => match self.state {
                AppLockState::LoggingOutFromLocked => {
                    clear_secret_text(&mut self.input);
                    self.forgot_confirm = ConfirmPhase::Closed;
                    self.error = Some(message);
                    self.state = AppLockState::Locked;
                    Effect::changed(true)
                }
                AppLockState::LoggingOut => {
                    clear_secret_text(&mut self.input);
                    self.forgot_confirm = ConfirmPhase::Closed;
                    if has_password {
                        self.error = Some(message);
                        self.state = AppLockState::Locked;
                        Effect::changed(true)
                    } else {
                        self.error = None;
                        self.state = AppLockState::Disabled;
                        Effect::changed(true).toast(message, true)
                    }
                }
                AppLockState::Unknown => {
                    clear_secret_text(&mut self.input);
                    self.forgot_confirm = ConfirmPhase::Closed;
                    self.error = Some(message.clone());
                    self.settings_error = Some(message);
                    Effect::changed(true)
                }
                _ => Effect::changed(true).toast(message, true),
            },
        }
    }

    pub fn setup_step(&mut self, event: AppLockSetupEvent) -> Effect {
        self.setup.step(event)
    }
}

impl AppUiState {
    pub fn is_app_lock_locked(&self) -> bool {
        self.app_lock.is_locked()
    }

    pub fn app_lock_configured(&self) -> bool {
        self.settings.app_lock_hash.is_some()
    }

    pub fn app_lock_step(&mut self, event: AppLockEvent) -> bool {
        let was_locked = self.app_lock.is_locked();
        let was_state = self.app_lock.state;
        let unlocked_ok = matches!(event, AppLockEvent::UnlockFinished { ok: true });
        let settings_loaded = matches!(event, AppLockEvent::SettingsLoaded { .. });
        let settings_disabled = matches!(
            event,
            AppLockEvent::SettingsLoaded {
                has_password: false
            }
        );
        let effect = self.app_lock.step(event);
        let mut changed = self.apply_effect(effect);
        if settings_loaded {
            let now = crate::ui::format::now_ts();
            changed |= self.clamp_persisted_app_lockout(now);
            changed |= self.clamp_persisted_chat_lockout(now);
        }
        let now_locked = self.app_lock.is_locked();
        if !matches!(
            was_state,
            AppLockState::Locked
                | AppLockState::Unlocking
                | AppLockState::LoggingOut
                | AppLockState::LoggingOutFromLocked
        ) && matches!(
            self.app_lock.state,
            AppLockState::Locked | AppLockState::LoggingOut | AppLockState::LoggingOutFromLocked
        ) {
            changed |= self.cancel_voice_recording(false);
            self.stop_audio_playback();
            self.close_lightbox();
            self.close_video_lightbox();
            self.media.pending_view_once_open.clear();
            changed |= self.audio_step(AudioEvent::ClearPendingPlayback);
            self.lock_chat_access();
            if self.app_lock.state == AppLockState::Locked
                && self.calls.active.call().is_some_and(|call| {
                    !call.local_video_state.is_sharing_screen()
                        && !call.local_video_state.is_transitioning()
                        && (call.local_video_state == crate::domain::CallLocalVideoState::Camera
                            || call.video.local_camera_on())
                })
            {
                changed |= self.calls_step(CallEvent::StopCallVideo);
            }
        }
        if (unlocked_ok || settings_disabled)
            && was_locked
            && !now_locked
            && self.runtime.window.is_focused()
        {
            self.dispatch(UiCommand::SetOnline(true));
            self.mark_active_chat_read();
        }
        changed || self.close_camera_if_locked()
    }

    pub fn close_camera_if_locked(&mut self) -> bool {
        if self.is_app_lock_locked() && self.camera.is_open() {
            self.close_camera_dialog();
            true
        } else {
            false
        }
    }

    pub fn app_lock_submit(&mut self) {
        let now = crate::ui::format::now_ts();
        self.clamp_persisted_app_lockout(now);
        let event = AppLockEvent::Submit {
            hash: self.settings.app_lock_hash.clone(),
            now,
            lockout_until: self.settings.app_lock_lockout_until,
        };
        self.app_lock_step(event);
    }

    pub fn app_lock_note_activity(&mut self) {
        if self.app_lock.state.is_unlocked() && self.app_lock_configured() {
            self.app_lock.record_activity();
        }
    }

    pub fn app_lock_lock_now(&mut self) -> bool {
        let has_password = self.app_lock_configured();
        if has_password && self.app_lock.state.is_unlocked() {
            self.save_draft_before_lock();
        }
        self.app_lock_step(AppLockEvent::LockNow { has_password })
    }

    pub fn app_lock_setup_step(&mut self, event: AppLockSetupEvent) -> bool {
        let effect = self.app_lock.setup_step(event);
        self.apply_effect(effect)
    }

    pub fn app_lock_setup_start(&mut self, action: AppLockSetupAction) {
        self.app_lock_setup_step(AppLockSetupEvent::Open(action));
    }

    pub fn app_lock_setup_close(&mut self) {
        self.app_lock_setup_step(AppLockSetupEvent::Close);
    }

    pub fn app_lock_setup_submit(&mut self) {
        let now = crate::ui::format::now_ts();
        self.clamp_persisted_app_lockout(now);
        let remaining = app_lock_lockout_remaining(self.settings.app_lock_lockout_until, now);
        if remaining > 0
            && matches!(
                self.app_lock.setup.phase,
                AppLockSetupPhase::EnterCurrent { .. }
            )
        {
            self.app_lock.setup.error = Some("Too many attempts".to_owned());
            return;
        }
        let current_hash = self.settings.app_lock_hash.clone();
        self.app_lock_setup_step(AppLockSetupEvent::Submit { current_hash });
    }

    pub fn prepare_logout(&mut self) {
        let call = self
            .calls
            .active
            .call()
            .map(|call| call.local_video_state.is_sharing_screen());
        if let Some(sharing) = call {
            if sharing {
                self.dispatch(UiCommand::StopCallScreenShare);
            }
            self.dispatch(UiCommand::HangUpCall);
        }
        if let Some(export_id) = self.export.active_export_id() {
            self.dispatch(UiCommand::CancelExport { export_id });
        }
        if self.camera.is_open() {
            self.close_camera_dialog();
        }
        self.release_photo_camera();
        self.calls_step(CallEvent::ClearIncoming);
    }

    pub fn app_lock_forgot_logout(&mut self) {
        if !matches!(self.app_lock.state, AppLockState::Locked) {
            return;
        }
        self.app_lock_step(AppLockEvent::StartLogout);
        self.prepare_logout();
        self.dispatch(UiCommand::Logout);
    }

    pub(crate) fn start_app_lock_crypto(&mut self, request: AppLockCryptoRequest) {
        self.app_lock.crypto_generation = self.app_lock.crypto_generation.wrapping_add(1);
        let generation = self.app_lock.crypto_generation;
        let purpose = request.purpose();
        let (tx, rx) = mpsc::channel();
        let fallback = tx.clone();
        self.app_lock.crypto_rx = Some(rx);
        let waker = self.runtime.waker.clone();
        let spawned = std::thread::Builder::new()
            .name("app-lock-crypto".into())
            .spawn(move || {
                let outcome = request.run();
                let _ = tx.send(AppLockCryptoResult {
                    purpose,
                    generation,
                    outcome,
                });
                if let Some(waker) = waker {
                    waker();
                }
            });
        if spawned.is_err() {
            let outcome = match purpose {
                AppLockCryptoPurpose::HashNew(_) => AppLockCryptoOutcome::Hashed {
                    result: Err(AppLockPasswordError::HashFailed),
                },
                AppLockCryptoPurpose::Unlock
                | AppLockCryptoPurpose::VerifyCurrent(_) => {
                    AppLockCryptoOutcome::Verified { ok: false }
                }
            };
            let _ = fallback.send(AppLockCryptoResult {
                purpose,
                generation,
                outcome,
            });
        }
    }

    fn apply_app_lock_crypto(&mut self, result: AppLockCryptoResult) -> bool {
        let now = crate::ui::format::now_ts();
        match (result.purpose, result.outcome) {
            (AppLockCryptoPurpose::Unlock, AppLockCryptoOutcome::Verified { ok }) => {
                if ok {
                    self.reset_app_lock_failures();
                } else {
                    self.record_app_lock_failure(now);
                }
                self.app_lock_step(AppLockEvent::UnlockFinished { ok })
            }
            (
                AppLockCryptoPurpose::VerifyCurrent(action),
                AppLockCryptoOutcome::Verified { ok },
            ) => {
                let _ = action;
                if ok {
                    self.reset_app_lock_failures();
                    self.app_lock_setup_step(AppLockSetupEvent::CurrentVerified { ok: true })
                } else {
                    self.record_app_lock_failure(now);
                    self.app_lock_setup_step(AppLockSetupEvent::CurrentVerified { ok: false })
                }
            }
            (
                AppLockCryptoPurpose::HashNew(action),
                AppLockCryptoOutcome::Hashed { result },
            ) => {
                let _ = action;
                self.app_lock_setup_step(AppLockSetupEvent::HashFinished(result))
            }
            _ => false,
        }
    }

    pub fn app_lock_drain_crypto(&mut self) -> bool {
        let mut results = Vec::new();
        let mut disconnected = false;
        if let Some(rx) = &self.app_lock.crypto_rx {
            loop {
                match rx.try_recv() {
                    Ok(result) => results.push(result),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.app_lock.crypto_rx = None;
        }
        let generation = self.app_lock.crypto_generation;
        let mut changed = false;
        for result in results {
            if result.generation != generation {
                continue;
            }
            changed |= self.apply_app_lock_crypto(result);
        }
        changed
    }

    pub fn app_lock_poll(&mut self, t: f64, tx: &mut Tx) -> bool {
        let mut changed = self.app_lock_drain_crypto();
        let now = crate::ui::format::now_ts();
        changed |= self.clamp_persisted_app_lockout(now);
        if self.app_lock.state.is_unlocked() && self.app_lock_configured() {
            let timeout_secs = self.settings.app_lock_timeout.secs();
            let timeout = u64::from(timeout_secs);
            if self.app_lock.last_activity_at.is_none() {
                self.app_lock.record_activity();
            } else if self.app_lock.last_activity_wall.is_none() {
                self.app_lock.last_activity_wall = Some(now);
            }
            let prior_mono = self
                .app_lock
                .last_activity_at
                .map_or(0, |at| at.elapsed().as_secs());
            let prior_wall = self
                .app_lock
                .last_activity_wall
                .map_or(0, |prev| now.saturating_sub(prev).max(0) as u64);
            let suspended_past_timeout = timeout_secs > 0
                && prior_wall >= timeout
                && prior_wall > prior_mono.saturating_add(5);
            if !suspended_past_timeout {
                if let Some(scroll_at) = crate::ui::widgets::scroll_activity_at()
                    && self
                        .app_lock
                        .last_activity_at
                        .is_none_or(|prev| scroll_at > prev)
                {
                    self.app_lock.record_activity();
                }
                let call_visible = self.runtime.window.is_focused()
                    && self.runtime.window.is_visible()
                    && self.calls.active.call().is_some();
                let media_playing = self.runtime.window.is_focused()
                    && self.runtime.window.is_visible()
                    && ((self.audio.playing_target().is_some() && !self.audio.is_paused())
                        || self.media.video_playback.is_playing());
                let recording_active = self.audio.recording.is_active();
                if call_visible || media_playing || recording_active {
                    self.app_lock.record_activity();
                }
            }
            if timeout_secs > 0 {
                let elapsed = self.app_lock.idle_elapsed_secs(now).unwrap_or(0);
                if elapsed >= timeout {
                    self.save_draft_before_lock();
                    changed |= self.app_lock_step(AppLockEvent::AutoLock {
                        timeout_secs,
                        has_password: true,
                    });
                    tx.cancel_wake(APP_LOCK_WAKE_KEY);
                } else {
                    let remaining = timeout.saturating_sub(elapsed).max(1);
                    tx.wake_at_key(APP_LOCK_WAKE_KEY, t + remaining as f64);
                }
            } else {
                tx.cancel_wake(APP_LOCK_WAKE_KEY);
            }
        } else if matches!(self.app_lock.state, AppLockState::Locked) {
            let remaining = app_lock_lockout_remaining(self.settings.app_lock_lockout_until, now);
            if remaining > 0 {
                tx.wake_at_key(APP_LOCK_WAKE_KEY, t + 1.0);
            } else {
                tx.cancel_wake(APP_LOCK_WAKE_KEY);
            }
        } else {
            tx.cancel_wake(APP_LOCK_WAKE_KEY);
        }
        changed
    }

    pub fn app_lock_lockout_remaining(&self) -> i64 {
        app_lock_lockout_remaining(
            self.settings.app_lock_lockout_until,
            crate::ui::format::now_ts(),
        )
    }
}
