use super::*;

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

