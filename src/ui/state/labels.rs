use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasscodeDialogMode {
    Set,
    Change,
    Remove,
}

pub struct PasscodeDialogState {
    pub mode: PasscodeDialogMode,
    pub current: TextEdit,
    pub next: TextEdit,
    pub confirm: TextEdit,
    pub error: Option<String>,
}

pub struct ChatLabelsDialogState {
    pub chat: ChatId,
    pub new_name: TextEdit,
    pub new_color: i32,
}

pub struct MessageLabelsDialogState {
    pub chat: ChatId,
    pub message_id: MessageId,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ManageLabelsPhase {
    #[default]
    Closed,
    Open,
}

impl ManageLabelsPhase {
    pub fn is_open(self) -> bool {
        matches!(self, Self::Open)
    }
}

pub enum ManageLabelsEvent {
    Open,
    Close,
    Toggle,
}

impl ManageLabelsPhase {
    pub fn step(&mut self, event: ManageLabelsEvent) -> Effect {
        let next = match event {
            ManageLabelsEvent::Open => Self::Open,
            ManageLabelsEvent::Close => Self::Closed,
            ManageLabelsEvent::Toggle => {
                if self.is_open() {
                    Self::Closed
                } else {
                    Self::Open
                }
            }
        };
        let changed = *self != next;
        *self = next;
        Effect::changed(changed)
    }
}

#[derive(Default)]
pub enum LabelEditorTarget {
    #[default]
    New,
    Existing(String),
}

impl LabelEditorTarget {
    pub fn is_existing(&self) -> bool {
        matches!(self, Self::Existing(_))
    }

    pub fn id(&self) -> Option<&str> {
        match self {
            Self::New => None,
            Self::Existing(id) => Some(id),
        }
    }
}

#[derive(Default)]
pub enum LockAccessPhase {
    #[default]
    Locked,
    Unlocked,
    Failed(String),
}

impl LockAccessPhase {
    pub fn is_unlocked(&self) -> bool {
        matches!(self, Self::Unlocked)
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Failed(error) => Some(error),
            _ => None,
        }
    }
}

pub enum LockAccessEvent {
    UnlockSuccess,
    UnlockFailed(String),
    Lock,
}

impl LockAccessPhase {
    pub fn step(&mut self, event: LockAccessEvent) -> Effect {
        match event {
            LockAccessEvent::UnlockSuccess => {
                let changed = !matches!(self, Self::Unlocked);
                *self = Self::Unlocked;
                Effect::changed(changed)
            }
            LockAccessEvent::UnlockFailed(error) => {
                *self = Self::Failed(error);
                Effect::changed(true)
            }
            LockAccessEvent::Lock => {
                let changed = !matches!(self, Self::Locked);
                *self = Self::Locked;
                Effect::changed(changed)
            }
        }
    }
}

impl AppUiState {
    pub fn has_chat_lock_passcode(&self) -> bool {
        self.settings.chat_lock_passcode_hash.is_some()
            && self.settings.chat_lock_passcode_salt.is_some()
    }

    pub fn locked_chats_accessible(&self) -> bool {
        !self.has_chat_lock_passcode() || self.labels.lock_access.is_unlocked()
    }

    pub fn try_unlock_locked_chats(&mut self, passcode: &str) -> bool {
        let verified = match (
            self.settings.chat_lock_passcode_hash.as_deref(),
            self.settings.chat_lock_passcode_salt.as_deref(),
        ) {
            (Some(hash), Some(salt)) => {
                crate::domain::verify_chat_lock_passcode(passcode, hash, salt)
            }
            _ => true,
        };
        if verified {
            let effect = self.labels.lock_access.step(LockAccessEvent::UnlockSuccess);
            self.apply_effect(effect);
            self.labels.lock_gate_input = TextEdit::default();
        } else {
            let effect = self
                .labels
                .lock_access
                .step(LockAccessEvent::UnlockFailed("Incorrect passcode".into()));
            self.apply_effect(effect);
            self.labels.lock_gate_input = TextEdit::default();
        }
        verified
    }

    pub fn lock_chat_access(&mut self) {
        let effect = self.labels.lock_access.step(LockAccessEvent::Lock);
        self.apply_effect(effect);
        self.labels.lock_gate_input = TextEdit::default();
    }
}

pub struct LabelsState {
    pub items: Vec<ChatLabel>,
    pub load: LoadState,
    pub manage: ManageLabelsPhase,
    pub label_name_input: TextEdit,
    pub editor_target: LabelEditorTarget,
    pub label_editor_color: i32,
    pub chat_labels_dialog: DialogSlot<ChatLabelsDialogState>,
    pub message_labels_dialog: DialogSlot<MessageLabelsDialogState>,
    pub lock_access: LockAccessPhase,
    pub lock_gate_input: TextEdit,
    pub passcode_dialog: DialogSlot<PasscodeDialogState>,
}

impl Default for LabelsState {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            load: LoadState::Idle,
            manage: ManageLabelsPhase::default(),
            label_name_input: TextEdit::default(),
            editor_target: LabelEditorTarget::default(),
            label_editor_color: 0,
            chat_labels_dialog: DialogSlot::default(),
            message_labels_dialog: DialogSlot::default(),
            lock_access: LockAccessPhase::default(),
            lock_gate_input: TextEdit::default(),
            passcode_dialog: DialogSlot::default(),
        }
    }
}
