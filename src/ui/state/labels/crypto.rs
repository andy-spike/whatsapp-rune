use zeroize::Zeroize;

use super::*;
use crate::domain::AppLockPasswordError;

pub enum ChatLockCryptoResult {
    Unlock {
        generation: u64,
        ok: bool,
        upgraded: Option<(String, String)>,
        error: Option<AppLockPasswordError>,
    },
    Save {
        generation: u64,
        mode: PasscodeDialogMode,
        verified: bool,
        hashed: Option<Result<(String, String), AppLockPasswordError>>,
        error: Option<AppLockPasswordError>,
    },
}

impl ChatLockCryptoResult {
    fn generation(&self) -> u64 {
        match self {
            Self::Unlock { generation, .. } | Self::Save { generation, .. } => *generation,
        }
    }
}

enum ChatLockCryptoRequest {
    Unlock {
        passcode: String,
        hash: String,
        salt: String,
    },
    Save {
        mode: PasscodeDialogMode,
        current: String,
        next: String,
        hash: Option<String>,
        salt: Option<String>,
    },
}

impl ChatLockCryptoRequest {
    fn zeroize_secrets(&mut self) {
        match self {
            Self::Unlock {
                passcode,
                hash,
                salt,
            } => {
                passcode.zeroize();
                hash.zeroize();
                salt.zeroize();
            }
            Self::Save {
                current,
                next,
                hash,
                salt,
                ..
            } => {
                current.zeroize();
                next.zeroize();
                if let Some(value) = hash {
                    value.zeroize();
                }
                if let Some(value) = salt {
                    value.zeroize();
                }
            }
        }
    }

    fn run(mut self, generation: u64) -> ChatLockCryptoResult {
        let result = match &self {
            Self::Unlock {
                passcode,
                hash,
                salt,
            } => {
                let ok = crate::domain::verify_chat_lock_passcode(passcode, hash, salt);
                let (upgraded, error) = if ok && crate::domain::is_legacy_chat_lock_hash(hash) {
                    match crate::domain::make_chat_lock_passcode_checked(passcode) {
                        Ok(pair) => (Some(pair), None),
                        Err(err) => (None, Some(err)),
                    }
                } else {
                    (None, None)
                };
                ChatLockCryptoResult::Unlock {
                    generation,
                    ok,
                    upgraded,
                    error,
                }
            }
            Self::Save {
                mode,
                current,
                next,
                hash,
                salt,
            } => {
                let verified = if *mode == PasscodeDialogMode::Set {
                    true
                } else {
                    match (hash.as_deref(), salt.as_deref()) {
                        (Some(h), Some(s)) => crate::domain::verify_chat_lock_passcode(current, h, s),
                        (None, None) => true,
                        _ => false,
                    }
                };
                let hashed = (verified && *mode != PasscodeDialogMode::Remove)
                    .then(|| crate::domain::make_chat_lock_passcode_checked(next));
                ChatLockCryptoResult::Save {
                    generation,
                    mode: *mode,
                    verified,
                    hashed,
                    error: None,
                }
            }
        };
        self.zeroize_secrets();
        result
    }
}

impl Drop for ChatLockCryptoRequest {
    fn drop(&mut self) {
        self.zeroize_secrets();
    }
}

fn chat_lock_lockout_message(remaining: i64) -> String {
    if remaining == 1 {
        "Too many attempts. Try again in 1 second.".to_owned()
    } else {
        format!("Too many attempts. Try again in {remaining} seconds.")
    }
}

impl AppUiState {
    pub fn cancel_chat_lock_crypto(&mut self) {
        self.labels.crypto_generation = self.labels.crypto_generation.wrapping_add(1);
        self.labels.crypto_rx = None;
        self.labels.verifying = false;
    }

    pub fn close_passcode_dialog_state(&mut self) {
        self.cancel_chat_lock_crypto();
        if let Some(dialog) = self.labels.passcode_dialog.as_mut() {
            clear_secret_text(&mut dialog.current);
            clear_secret_text(&mut dialog.next);
            clear_secret_text(&mut dialog.confirm);
        }
        self.labels.passcode_dialog.close();
    }

    pub(crate) fn clamp_persisted_chat_lockout(&mut self, now: i64) -> bool {
        let max_until = now.saturating_add(crate::domain::CHAT_LOCK_MAX_BACKOFF_SECS);
        if self.settings.chat_lock_lockout_until > max_until {
            self.settings.chat_lock_lockout_until = max_until;
            let settings = self.settings.clone();
            self.dispatch(UiCommand::UpdateSettings(settings));
            true
        } else {
            false
        }
    }

    fn reset_chat_lock_failures(&mut self) {
        if self.settings.chat_lock_failed_attempts != 0
            || self.settings.chat_lock_lockout_until != 0
        {
            self.settings.chat_lock_failed_attempts = 0;
            self.settings.chat_lock_lockout_until = 0;
            let settings = self.settings.clone();
            self.dispatch(UiCommand::UpdateSettings(settings));
        }
    }

    fn record_chat_lock_failure(&mut self, now: i64) -> String {
        let (attempts, until) =
            crate::domain::chat_lock_record_failure(self.settings.chat_lock_failed_attempts, now);
        self.settings.chat_lock_failed_attempts = attempts;
        self.settings.chat_lock_lockout_until = until;
        let settings = self.settings.clone();
        self.dispatch(UiCommand::UpdateSettings(settings));
        let wait = crate::domain::chat_lock_lockout_remaining(until, now);
        if wait > 0 {
            chat_lock_lockout_message(wait)
        } else {
            "Incorrect passcode".to_owned()
        }
    }

    fn spawn_chat_lock_crypto(&mut self, request: ChatLockCryptoRequest) {
        self.labels.crypto_generation = self.labels.crypto_generation.wrapping_add(1);
        let generation = self.labels.crypto_generation;
        let fallback_mode = match &request {
            ChatLockCryptoRequest::Unlock { .. } => None,
            ChatLockCryptoRequest::Save { mode, .. } => Some(*mode),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let fallback = tx.clone();
        self.labels.crypto_rx = Some(rx);
        self.labels.verifying = true;
        let waker = self.runtime.waker.clone();
        let spawned = std::thread::Builder::new()
            .name("chat-lock-crypto".into())
            .spawn(move || {
                let result = request.run(generation);
                let _ = tx.send(result);
                if let Some(waker) = waker {
                    waker();
                }
            });
        if spawned.is_err() {
            let result = match fallback_mode {
                None => ChatLockCryptoResult::Unlock {
                    generation,
                    ok: false,
                    upgraded: None,
                    error: Some(AppLockPasswordError::HashFailed),
                },
                Some(mode) => ChatLockCryptoResult::Save {
                    generation,
                    mode,
                    verified: false,
                    hashed: None,
                    error: Some(AppLockPasswordError::HashFailed),
                },
            };
            let _ = fallback.send(result);
        }
    }

    pub fn try_unlock_locked_chats(&mut self, mut passcode: String) {
        if self.labels.crypto_rx.is_some() {
            passcode.zeroize();
            return;
        }
        let now = crate::ui::format::now_ts();
        self.clamp_persisted_chat_lockout(now);
        let remaining =
            crate::domain::chat_lock_lockout_remaining(self.settings.chat_lock_lockout_until, now);
        if remaining > 0 {
            passcode.zeroize();
            let effect = self
                .labels
                .lock_access
                .step(LockAccessEvent::UnlockFailed(chat_lock_lockout_message(remaining)));
            self.apply_effect(effect);
            return;
        }
        let hash = self
            .settings
            .chat_lock_passcode_hash
            .as_deref()
            .filter(|h| !h.is_empty())
            .map(str::to_owned);
        let Some(hash) = hash else {
            passcode.zeroize();
            self.reset_chat_lock_failures();
            let effect = self.labels.lock_access.step(LockAccessEvent::UnlockSuccess);
            self.apply_effect(effect);
            self.push_toast("Locked chats unlocked", false);
            return;
        };
        let salt = self.settings.chat_lock_passcode_salt.clone();
        if crate::domain::is_legacy_chat_lock_hash(&hash) && salt.is_none() {
            passcode.zeroize();
            clear_secret_text(&mut self.labels.lock_gate_input);
            let effect = self.labels.lock_access.step(LockAccessEvent::UnlockFailed(
                "Chat lock passcode data is incomplete. Reset Chat Lock in Settings.".to_owned(),
            ));
            self.apply_effect(effect);
            return;
        }
        if passcode.is_empty() {
            passcode.zeroize();
            let effect = self
                .labels
                .lock_access
                .step(LockAccessEvent::UnlockFailed("Enter your passcode".to_owned()));
            self.apply_effect(effect);
            return;
        }
        let effect = self.labels.lock_access.step(LockAccessEvent::Lock);
        self.apply_effect(effect);
        self.spawn_chat_lock_crypto(ChatLockCryptoRequest::Unlock {
            passcode,
            hash,
            salt: salt.unwrap_or_default(),
        });
    }

    pub fn submit_passcode_dialog(&mut self) {
        if self.labels.crypto_rx.is_some() {
            return;
        }
        let Some(mode) = self.labels.passcode_dialog.as_ref().map(|d| d.mode) else {
            return;
        };
        if mode != PasscodeDialogMode::Set {
            let now = crate::ui::format::now_ts();
            self.clamp_persisted_chat_lockout(now);
            let remaining = crate::domain::chat_lock_lockout_remaining(
                self.settings.chat_lock_lockout_until,
                now,
            );
            if remaining > 0 {
                if let Some(dialog) = self.labels.passcode_dialog.as_mut() {
                    dialog.error = Some(chat_lock_lockout_message(remaining));
                }
                return;
            }
            if self
                .labels
                .passcode_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.current.text.is_empty())
            {
                if let Some(dialog) = self.labels.passcode_dialog.as_mut() {
                    dialog.error = Some("Enter your current passcode".to_owned());
                }
                return;
            }
        }
        let Some(dialog) = self.labels.passcode_dialog.as_ref() else {
            return;
        };
        if mode != PasscodeDialogMode::Remove
            && let Err(error) =
                crate::domain::validate_new_chat_lock_passcode(&dialog.next.text, &dialog.confirm.text)
        {
            let message = crate::domain::chat_lock_passcode_error_message(error).to_owned();
            if let Some(dialog) = self.labels.passcode_dialog.as_mut() {
                dialog.error = Some(message);
            }
            return;
        }
        let (current, next) = match self.labels.passcode_dialog.as_mut() {
            Some(dialog) => {
                let current = if mode == PasscodeDialogMode::Set {
                    String::new()
                } else {
                    std::mem::take(&mut dialog.current.text)
                };
                let next = if mode == PasscodeDialogMode::Remove {
                    String::new()
                } else {
                    std::mem::take(&mut dialog.next.text)
                };
                clear_secret_text(&mut dialog.current);
                clear_secret_text(&mut dialog.next);
                clear_secret_text(&mut dialog.confirm);
                dialog.error = None;
                (current, next)
            }
            None => return,
        };
        self.spawn_chat_lock_crypto(ChatLockCryptoRequest::Save {
            mode,
            current,
            next,
            hash: self.settings.chat_lock_passcode_hash.clone(),
            salt: self.settings.chat_lock_passcode_salt.clone(),
        });
    }

    fn apply_chat_lock_crypto(&mut self, result: ChatLockCryptoResult) -> bool {
        let now = crate::ui::format::now_ts();
        match result {
            ChatLockCryptoResult::Unlock {
                ok,
                upgraded,
                error,
                ..
            } => {
                if ok {
                    if let Some((hash, salt)) = upgraded {
                        self.settings.chat_lock_passcode_hash = Some(hash);
                        self.settings.chat_lock_passcode_salt = Some(salt);
                        self.settings.chat_lock_failed_attempts = 0;
                        self.settings.chat_lock_lockout_until = 0;
                        let settings = self.settings.clone();
                        self.dispatch(UiCommand::UpdateSettings(settings));
                    } else {
                        self.reset_chat_lock_failures();
                    }
                    let effect = self.labels.lock_access.step(LockAccessEvent::UnlockSuccess);
                    self.apply_effect(effect);
                    if let Some(err) = error {
                        self.push_toast(crate::domain::chat_lock_passcode_error_message(err), true);
                    } else {
                        self.push_toast("Locked chats unlocked", false);
                    }
                } else {
                    let message = if error.is_some() {
                        "Couldn't verify the passcode. Try again.".to_owned()
                    } else {
                        self.record_chat_lock_failure(now)
                    };
                    let effect = self
                        .labels
                        .lock_access
                        .step(LockAccessEvent::UnlockFailed(message));
                    self.apply_effect(effect);
                }
                true
            }
            ChatLockCryptoResult::Save {
                mode,
                verified,
                hashed,
                error,
                ..
            } => {
                if error.is_some() {
                    if let Some(dialog) = self.labels.passcode_dialog.as_mut() {
                        dialog.error = Some("Couldn't save the passcode. Try again.".to_owned());
                    }
                    return true;
                }
                if !verified {
                    let message = self.record_chat_lock_failure(now);
                    if let Some(dialog) = self.labels.passcode_dialog.as_mut() {
                        dialog.error = Some(message);
                    }
                    return true;
                }
                match mode {
                    PasscodeDialogMode::Set | PasscodeDialogMode::Change => match hashed {
                        Some(Ok((hash, salt))) => {
                            self.settings.chat_lock_passcode_hash = Some(hash);
                            self.settings.chat_lock_passcode_salt = Some(salt);
                            self.settings.chat_lock_failed_attempts = 0;
                            self.settings.chat_lock_lockout_until = 0;
                            let settings = self.settings.clone();
                            self.dispatch(UiCommand::UpdateSettings(settings));
                            clear_secret_text(&mut self.labels.lock_gate_input);
                            let _ = self.labels.lock_access.step(LockAccessEvent::UnlockSuccess);
                            self.close_passcode_dialog_state();
                            self.push_toast("Passcode saved", false);
                        }
                        Some(Err(err)) => {
                            self.reset_chat_lock_failures();
                            let message =
                                crate::domain::chat_lock_passcode_error_message(err).to_owned();
                            if let Some(dialog) = self.labels.passcode_dialog.as_mut() {
                                dialog.error = Some(message);
                            }
                        }
                        None => {
                            self.reset_chat_lock_failures();
                            let message = crate::domain::chat_lock_passcode_error_message(
                                AppLockPasswordError::HashFailed,
                            )
                            .to_owned();
                            if let Some(dialog) = self.labels.passcode_dialog.as_mut() {
                                dialog.error = Some(message);
                            }
                        }
                    },
                    PasscodeDialogMode::Remove => {
                        self.settings.chat_lock_passcode_hash = None;
                        self.settings.chat_lock_passcode_salt = None;
                        self.settings.chat_lock_failed_attempts = 0;
                        self.settings.chat_lock_lockout_until = 0;
                        let settings = self.settings.clone();
                        self.dispatch(UiCommand::UpdateSettings(settings));
                        self.lock_chat_access();
                        self.close_passcode_dialog_state();
                        self.push_toast("Passcode removed", false);
                    }
                }
                true
            }
        }
    }

    pub fn poll_chat_lock_crypto(&mut self) -> bool {
        let changed = self.clamp_persisted_chat_lockout(crate::ui::format::now_ts());
        let state = match self.labels.crypto_rx.as_ref() {
            Some(rx) => rx.try_recv(),
            None => return changed,
        };
        match state {
            Ok(result) => {
                self.labels.crypto_rx = None;
                self.labels.verifying = false;
                if result.generation() != self.labels.crypto_generation {
                    return true;
                }
                self.apply_chat_lock_crypto(result) || changed
            }
            Err(TryRecvError::Empty) => changed,
            Err(TryRecvError::Disconnected) => {
                self.labels.crypto_rx = None;
                self.labels.verifying = false;
                if let Some(dialog) = self.labels.passcode_dialog.as_mut() {
                    dialog.error = Some("Couldn't verify the passcode. Try again.".to_owned());
                } else {
                    let effect = self.labels.lock_access.step(LockAccessEvent::UnlockFailed(
                        "Couldn't verify the passcode. Try again.".to_owned(),
                    ));
                    self.apply_effect(effect);
                }
                true
            }
        }
    }
}
