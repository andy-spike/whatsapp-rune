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

fn chat_lock_lockout_message(remaining: i64) -> String {
    if remaining == 1 {
        "Too many attempts. Try again in 1 second.".to_owned()
    } else {
        format!("Too many attempts. Try again in {remaining} seconds.")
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

    pub(crate) fn verify_chat_lock_passcode_checked(
        &mut self,
        passcode: &str,
        upgrade_legacy: bool,
    ) -> Result<(), String> {
        let now = crate::ui::format::now_ts();
        let remaining =
            crate::domain::chat_lock_lockout_remaining(self.labels.lock_lockout_until, now);
        if remaining > 0 {
            return Err(chat_lock_lockout_message(remaining));
        }
        let (verified, should_upgrade) = match (
            self.settings.chat_lock_passcode_hash.as_deref(),
            self.settings.chat_lock_passcode_salt.as_deref(),
        ) {
            (Some(hash), Some(salt)) => {
                let ok = crate::domain::verify_chat_lock_passcode(passcode, hash, salt);
                let upgrade =
                    ok && upgrade_legacy && crate::domain::is_legacy_chat_lock_hash(hash);
                (ok, upgrade)
            }
            _ => (true, false),
        };
        if verified {
            self.labels.lock_failed_attempts = 0;
            self.labels.lock_lockout_until = 0;
            if should_upgrade {
                let (hash, salt) = crate::domain::make_chat_lock_passcode(passcode);
                self.settings.chat_lock_passcode_hash = Some(hash);
                self.settings.chat_lock_passcode_salt = Some(salt);
                let settings = self.settings.clone();
                self.dispatch(UiCommand::UpdateSettings(settings));
            }
            Ok(())
        } else {
            let (attempts, until) =
                crate::domain::chat_lock_record_failure(self.labels.lock_failed_attempts, now);
            self.labels.lock_failed_attempts = attempts;
            self.labels.lock_lockout_until = until;
            let wait = crate::domain::chat_lock_lockout_remaining(until, now);
            if wait > 0 {
                Err(chat_lock_lockout_message(wait))
            } else {
                Err("Incorrect passcode".to_owned())
            }
        }
    }

    pub fn try_unlock_locked_chats(&mut self, passcode: &str) -> bool {
        let result = self.verify_chat_lock_passcode_checked(passcode, true);
        let effect = match &result {
            Ok(()) => self.labels.lock_access.step(LockAccessEvent::UnlockSuccess),
            Err(error) => self
                .labels
                .lock_access
                .step(LockAccessEvent::UnlockFailed(error.clone())),
        };
        self.apply_effect(effect);
        clear_secret_text(&mut self.labels.lock_gate_input);
        result.is_ok()
    }

    pub fn lock_chat_access(&mut self) {
        let effect = self.labels.lock_access.step(LockAccessEvent::Lock);
        self.apply_effect(effect);
        clear_secret_text(&mut self.labels.lock_gate_input);
        if self.locked_chats_accessible() {
            return;
        }
        let locked_ids: HashSet<ChatId> = self
            .chat_list
            .chats
            .iter()
            .filter(|c| c.locked)
            .map(|c| c.id.clone())
            .collect();
        if self.active_chat_summary().is_some_and(|c| c.locked) {
            if let Some(active_id) = self.chat.active_chat.id_cloned() {
                self.sync_draft_for(&active_id);
            }
            self.cancel_voice_recording(false);
            self.stop_audio_playback();
            self.close_video_lightbox();
            let effect = self.chat.active_chat.step(ActiveChatEvent::Close);
            self.apply_effect(effect);
            let effect = self.chat.info_drawer.step(InfoDrawerEvent::Close);
            self.apply_effect(effect);
            self.reset_active_chat_ephemeral();
            self.composer.composer_draft = TextEdit::default();
        }
        if !locked_ids.is_empty() {
            self.chat.messages.retain(|id, _| !locked_ids.contains(id));
            self.chat
                .messages_version
                .retain(|id, _| !locked_ids.contains(id));
            self.chat.history_loaded.retain(|id| !locked_ids.contains(id));
            self.chat
                .history_prefetched
                .retain(|id| !locked_ids.contains(id));
            self.chat.viewing_around.retain(|id| !locked_ids.contains(id));
            self.chat.has_more.retain(|id, _| !locked_ids.contains(id));
            self.chat.loading_older.retain(|id| !locked_ids.contains(id));
            self.chat
                .fetching_remote_history
                .retain(|id| !locked_ids.contains(id));
            self.chat
                .remote_history_exhausted
                .retain(|id| !locked_ids.contains(id));
            self.chat.timeline_rows_cache.borrow_mut().take();
            self.media
                .gallery_cache
                .retain(|id, _| !locked_ids.contains(id));
            if locked_ids
                .iter()
                .any(|id| self.media.gallery.is_for_chat(id))
            {
                self.close_gallery();
            }
            if self
                .starred
                .phase
                .chat()
                .is_some_and(|chat| locked_ids.contains(chat))
            {
                self.close_starred();
            } else {
                self.starred
                    .messages
                    .retain(|m| !locked_ids.contains(&m.chat_id));
            }
        }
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
    pub lock_failed_attempts: u32,
    pub lock_lockout_until: i64,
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
            lock_gate_input: secret_text_edit(),
            lock_failed_attempts: 0,
            lock_lockout_until: 0,
            passcode_dialog: DialogSlot::default(),
        }
    }
}
