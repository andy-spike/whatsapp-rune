use std::sync::mpsc::{self, Receiver, TryRecvError};

use rune::{TextEdit, WakeKey};
use zeroize::Zeroize;

use super::*;
use crate::domain::{
    AppLockPasswordError, app_lock_lockout_remaining, app_lock_record_failure,
    hash_app_lock_password, validate_new_app_lock_password, verify_app_lock_password,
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
    Unlocked,
}

impl AppLockState {
    pub fn is_locked(self) -> bool {
        matches!(
            self,
            Self::Unknown | Self::Locked | Self::Unlocking | Self::LoggingOut
        )
    }

    pub fn is_unlocked(self) -> bool {
        matches!(self, Self::Unlocked)
    }

    pub fn has_password(self) -> bool {
        !matches!(self, Self::Disabled | Self::Unknown)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AppLockSetupAction {
    #[default]
    Set,
    Change,
    Disable,
}

impl AppLockSetupAction {
    pub fn is_disable(self) -> bool {
        matches!(self, Self::Disable)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AppLockSetupPhase {
    #[default]
    Idle,
    EnterCurrent {
        action: AppLockSetupAction,
    },
    VerifyingCurrent {
        action: AppLockSetupAction,
    },
    EnterNew {
        action: AppLockSetupAction,
    },
    Hashing {
        action: AppLockSetupAction,
    },
}

impl AppLockSetupPhase {
    pub fn is_open(self) -> bool {
        !matches!(self, Self::Idle)
    }

    pub fn action(self) -> Option<AppLockSetupAction> {
        match self {
            Self::Idle => None,
            Self::EnterCurrent { action }
            | Self::VerifyingCurrent { action }
            | Self::EnterNew { action }
            | Self::Hashing { action } => Some(action),
        }
    }

    pub fn is_busy(self) -> bool {
        matches!(self, Self::VerifyingCurrent { .. } | Self::Hashing { .. })
    }
}

pub enum AppLockSetupEvent {
    Open(AppLockSetupAction),
    Close,
    Submit { current_hash: Option<String> },
    CurrentVerified { ok: bool },
    HashFinished(Result<String, AppLockPasswordError>),
}

pub struct AppLockSetupState {
    pub phase: AppLockSetupPhase,
    pub current: TextEdit,
    pub next: TextEdit,
    pub confirm: TextEdit,
    pub error: Option<String>,
}

impl Default for AppLockSetupState {
    fn default() -> Self {
        Self {
            phase: AppLockSetupPhase::default(),
            current: secret_text_edit(),
            next: secret_text_edit(),
            confirm: secret_text_edit(),
            error: None,
        }
    }
}

impl AppLockSetupState {
    fn clear_buffers(&mut self) {
        clear_secret_text(&mut self.current);
        clear_secret_text(&mut self.next);
        clear_secret_text(&mut self.confirm);
    }

    pub fn step(&mut self, event: AppLockSetupEvent) -> Effect {
        match event {
            AppLockSetupEvent::Open(action) => {
                self.clear_buffers();
                self.error = None;
                self.phase = match action {
                    AppLockSetupAction::Set => AppLockSetupPhase::EnterNew { action },
                    AppLockSetupAction::Change | AppLockSetupAction::Disable => {
                        AppLockSetupPhase::EnterCurrent { action }
                    }
                };
                Effect::changed(true)
            }
            AppLockSetupEvent::Close => {
                let changed = self.phase.is_open() || self.error.is_some();
                self.clear_buffers();
                self.error = None;
                self.phase = AppLockSetupPhase::Idle;
                Effect::changed(changed)
            }
            AppLockSetupEvent::Submit { current_hash } => match self.phase {
                AppLockSetupPhase::EnterCurrent { action } => {
                    if self.current.text.is_empty() {
                        self.error = Some("Enter your current password".to_owned());
                        return Effect::changed(true);
                    }
                    let Some(hash) = current_hash.filter(|hash| !hash.is_empty()) else {
                        self.error = Some("App lock isn't set up".to_owned());
                        return Effect::changed(true);
                    };
                    let password = std::mem::take(&mut self.current.text);
                    clear_secret_text(&mut self.current);
                    self.error = None;
                    self.phase = AppLockSetupPhase::VerifyingCurrent { action };
                    Effect::changed(true).with_side(SideEffect::AppLockCrypto(
                        AppLockCryptoRequest::VerifyCurrent {
                            password,
                            hash,
                            action,
                        },
                    ))
                }
                AppLockSetupPhase::EnterNew { action } => {
                    if let Err(error) =
                        validate_new_app_lock_password(&self.next.text, &self.confirm.text)
                    {
                        self.error = Some(error.message().to_owned());
                        return Effect::changed(true);
                    }
                    let password = std::mem::take(&mut self.next.text);
                    clear_secret_text(&mut self.next);
                    clear_secret_text(&mut self.confirm);
                    self.error = None;
                    self.phase = AppLockSetupPhase::Hashing { action };
                    Effect::changed(true).with_side(SideEffect::AppLockCrypto(
                        AppLockCryptoRequest::HashNew { password, action },
                    ))
                }
                AppLockSetupPhase::Idle
                | AppLockSetupPhase::VerifyingCurrent { .. }
                | AppLockSetupPhase::Hashing { .. } => Effect::none(),
            },
            AppLockSetupEvent::CurrentVerified { ok } => match self.phase {
                AppLockSetupPhase::VerifyingCurrent { action } => {
                    self.clear_buffers();
                    if ok {
                        match action {
                            AppLockSetupAction::Disable => {
                                self.error = None;
                                self.phase = AppLockSetupPhase::Idle;
                                Effect::changed(true)
                                    .with_side(SideEffect::AppLockPasswordCleared)
                            }
                            AppLockSetupAction::Change | AppLockSetupAction::Set => {
                                self.error = None;
                                self.phase = AppLockSetupPhase::EnterNew { action };
                                Effect::changed(true)
                            }
                        }
                    } else {
                        self.error = Some("Incorrect password".to_owned());
                        self.phase = AppLockSetupPhase::EnterCurrent { action };
                        Effect::changed(true)
                    }
                }
                _ => Effect::none(),
            },
            AppLockSetupEvent::HashFinished(result) => match self.phase {
                AppLockSetupPhase::Hashing { action } => {
                    self.clear_buffers();
                    match result {
                        Ok(hash) => {
                            self.error = None;
                            self.phase = AppLockSetupPhase::Idle;
                            Effect::changed(true)
                                .with_side(SideEffect::AppLockPasswordSet { hash })
                        }
                        Err(error) => {
                            self.error = Some(error.message().to_owned());
                            self.phase = AppLockSetupPhase::EnterNew { action };
                            Effect::changed(true)
                        }
                    }
                }
                _ => Effect::none(),
            },
        }
    }
}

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
    Activity {
        now: i64,
    },
    AutoLock {
        now: i64,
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
        now: i64,
    },
    RequestForgot,
    CancelForgot,
    LoggedOut {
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
    pub last_activity: i64,
    pub crypto_rx: Option<Receiver<AppLockCryptoResult>>,
    pub crypto_generation: u64,
    pub settings_error: Option<String>,
}

impl Default for AppLockUi {
    fn default() -> Self {
        Self {
            state: AppLockState::default(),
            input: secret_text_edit(),
            error: None,
            forgot_confirm: ConfirmPhase::default(),
            setup: AppLockSetupState::default(),
            last_activity: 0,
            crypto_rx: None,
            crypto_generation: 0,
            settings_error: None,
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
        self.state = AppLockState::Locked;
        Effect::changed(true)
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
        self.state = AppLockState::Disabled;
        changed
    }

    pub fn step(&mut self, event: AppLockEvent) -> Effect {
        match event {
            AppLockEvent::SettingsLoaded { has_password } => {
                let error_cleared = self.settings_error.take().is_some();
                if !has_password {
                    if matches!(self.state, AppLockState::Unknown | AppLockState::Disabled) {
                        return Effect::changed(self.disable() || error_cleared);
                    }
                    return Effect::changed(error_cleared);
                }
                if matches!(self.state, AppLockState::Unknown | AppLockState::Disabled) {
                    self.error = None;
                    self.state = AppLockState::Locked;
                    return Effect::changed(true);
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
            AppLockEvent::Activity { now } => {
                if matches!(self.state, AppLockState::Unlocked) {
                    self.last_activity = now;
                }
                Effect::none()
            }
            AppLockEvent::AutoLock {
                now,
                timeout_secs,
                has_password,
            } => {
                if has_password
                    && matches!(self.state, AppLockState::Unlocked)
                    && timeout_secs > 0
                    && now.saturating_sub(self.last_activity) >= timeout_secs as i64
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
            AppLockEvent::UnlockFinished { ok, now } => {
                if !matches!(self.state, AppLockState::Unlocking) {
                    return Effect::none();
                }
                if ok {
                    clear_secret_text(&mut self.input);
                    self.error = None;
                    self.forgot_confirm = ConfirmPhase::Closed;
                    self.last_activity = now;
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
            AppLockEvent::LoggedOut { has_password } => {
                if has_password {
                    let changed = self.state != AppLockState::Locked;
                    self.lock();
                    Effect::changed(changed)
                } else {
                    Effect::changed(self.disable())
                }
            }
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
        let effect = self.app_lock.step(event);
        self.apply_effect(effect)
    }

    pub fn app_lock_submit(&mut self) {
        let event = AppLockEvent::Submit {
            hash: self.settings.app_lock_hash.clone(),
            now: crate::ui::format::now_ts(),
            lockout_until: self.settings.app_lock_lockout_until,
        };
        self.app_lock_step(event);
    }

    pub fn app_lock_note_activity(&mut self) {
        if self.app_lock.state.is_unlocked() && self.app_lock_configured() {
            self.app_lock.last_activity = crate::ui::format::now_ts();
        }
    }

    pub fn app_lock_lock_now(&mut self) -> bool {
        let has_password = self.app_lock_configured();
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
        let current_hash = self.settings.app_lock_hash.clone();
        self.app_lock_setup_step(AppLockSetupEvent::Submit { current_hash });
    }

    pub fn app_lock_forgot_logout(&mut self) {
        if !matches!(self.app_lock.state, AppLockState::Locked) {
            return;
        }
        self.app_lock_setup_close();
        clear_secret_text(&mut self.app_lock.input);
        self.app_lock.error = None;
        self.app_lock.forgot_confirm = ConfirmPhase::Closed;
        self.app_lock.state = AppLockState::LoggingOut;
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
                    let changed = self.settings.app_lock_failed_attempts != 0
                        || self.settings.app_lock_lockout_until != 0;
                    if changed {
                        self.settings.app_lock_failed_attempts = 0;
                        self.settings.app_lock_lockout_until = 0;
                        let settings = self.settings.clone();
                        self.dispatch(UiCommand::UpdateSettings(settings));
                    }
                } else {
                    let (attempts, until) = app_lock_record_failure(
                        self.settings.app_lock_failed_attempts,
                        now,
                    );
                    self.settings.app_lock_failed_attempts = attempts;
                    self.settings.app_lock_lockout_until = until;
                    let settings = self.settings.clone();
                    self.dispatch(UiCommand::UpdateSettings(settings));
                }
                self.app_lock_step(AppLockEvent::UnlockFinished { ok, now })
            }
            (
                AppLockCryptoPurpose::VerifyCurrent(action),
                AppLockCryptoOutcome::Verified { ok },
            ) => {
                let _ = action;
                self.app_lock_setup_step(AppLockSetupEvent::CurrentVerified { ok })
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
        if self.app_lock.state.is_unlocked() && self.app_lock_configured() {
            let timeout_secs = self.settings.app_lock_timeout.secs();
            if timeout_secs > 0 {
                let elapsed = now.saturating_sub(self.app_lock.last_activity).max(0);
                let remaining = (timeout_secs as i64 - elapsed).max(0);
                if remaining == 0 {
                    changed |= self.app_lock_step(AppLockEvent::AutoLock {
                        now,
                        timeout_secs,
                        has_password: true,
                    });
                    tx.cancel_wake(APP_LOCK_WAKE_KEY);
                } else {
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
