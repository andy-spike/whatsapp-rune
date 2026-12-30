use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    General,
    Privacy,
    Media,
    Shortcuts,
    Account,
    QuickReplies,
    About,
}

impl SettingsTab {
    pub const ALL: [Self; 7] = [
        Self::General,
        Self::Privacy,
        Self::Media,
        Self::Shortcuts,
        Self::Account,
        Self::QuickReplies,
        Self::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Privacy => "Privacy",
            Self::Media => "Media",
            Self::Shortcuts => "Shortcuts",
            Self::Account => "Account",
            Self::QuickReplies => "Replies",
            Self::About => "About",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeleteStarredChoice {
    #[default]
    Keep,
    Delete,
}

impl DeleteStarredChoice {
    pub fn is_delete(self) -> bool {
        matches!(self, Self::Delete)
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Keep => Self::Delete,
            Self::Delete => Self::Keep,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClearChatMode {
    #[default]
    Messages,
    MediaOnly,
}

impl ClearChatMode {
    pub fn is_media_only(self) -> bool {
        matches!(self, Self::MediaOnly)
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Messages => Self::MediaOnly,
            Self::MediaOnly => Self::Messages,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsDrawerPhase {
    #[default]
    Closed,
    Open {
        synced: bool,
    },
}

impl SettingsDrawerPhase {
    pub fn is_open(self) -> bool {
        matches!(self, Self::Open { .. })
    }

    pub fn is_synced(self) -> bool {
        matches!(self, Self::Open { synced: true })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DatabaseRecoveryPhase {
    #[default]
    Idle,
    CheckingIntegrity,
    BackingUp,
}

impl DatabaseRecoveryPhase {
    pub fn is_busy(self) -> bool {
        !matches!(self, Self::Idle)
    }
}

#[derive(Default)]
pub struct DatabaseRecoveryUiState {
    pub health: Option<DatabaseHealth>,
    pub load: LoadState,
    pub phase: DatabaseRecoveryPhase,
    pub confirm_reset_session: ConfirmPhase,
}

#[allow(clippy::large_enum_variant)]
pub enum SettingsEvent {
    Open,
    Close,
    ToggleOpen,
    SelectTab(SettingsTab),
    SyncOverlay,
    MountOverlay,
    PrivacyLoaded(PrivacySettings),
    SetPrivacyScope {
        kind: PrivacySettingKind,
        scope: PrivacyScope,
    },
    SetDefaultDisappearingSecs(u32),
    DatabaseHealthLoaded(DatabaseHealth),
    CheckDatabaseIntegrity,
    CreateDatabaseBackup,
    RequestResetSession,
    CancelResetSession,
    ConfirmResetSession,
    RequestLogout,
    CancelLogout,
    RequestDeleteChat(ChatId),
    CancelDeleteChat,
    RequestClearChat(ChatId),
    CancelClearChat,
    ToggleClearStarred,
    ToggleClearMediaOnly,
    RequestDeleteForEveryone(ChatId, MessageId),
    CancelDeleteForEveryone,
    RequestBulkDelete(ChatId, Vec<MessageId>),
    CancelBulkDelete,
}

pub struct SettingsUiState {
    pub drawer: SettingsDrawerPhase,
    pub settings_tab: SettingsTab,
    pub privacy: PrivacySettings,
    pub privacy_load: LoadState,
    pub privacy_exceptions_dialog: DialogSlot<PrivacyExceptionsDialogState>,
    pub db_recovery: DatabaseRecoveryUiState,
    pub confirm_logout: ConfirmPhase,
    pub confirm_delete_chat: DialogSlot<ChatId>,
    pub confirm_clear_chat: DialogSlot<ChatId>,
    pub clear_chat_delete_starred: DeleteStarredChoice,
    pub clear_chat_mode: ClearChatMode,
    pub confirm_delete_for_everyone: DialogSlot<(ChatId, MessageId)>,
    pub confirm_bulk_delete_for_everyone: DialogSlot<(ChatId, Vec<MessageId>)>,
}

impl Default for SettingsUiState {
    fn default() -> Self {
        Self {
            drawer: SettingsDrawerPhase::default(),
            settings_tab: SettingsTab::General,
            privacy: PrivacySettings::default(),
            privacy_load: LoadState::Idle,
            privacy_exceptions_dialog: DialogSlot::default(),
            db_recovery: DatabaseRecoveryUiState::default(),
            confirm_logout: ConfirmPhase::default(),
            confirm_delete_chat: DialogSlot::default(),
            confirm_clear_chat: DialogSlot::default(),
            clear_chat_delete_starred: DeleteStarredChoice::default(),
            clear_chat_mode: ClearChatMode::default(),
            confirm_delete_for_everyone: DialogSlot::default(),
            confirm_bulk_delete_for_everyone: DialogSlot::default(),
        }
    }
}

impl SettingsUiState {
    pub fn is_open(&self) -> bool {
        self.drawer.is_open()
    }

    fn start_privacy_request(&mut self) -> Effect {
        if self.privacy_load.is_loading() {
            return Effect::none();
        }
        self.privacy_load.step(LoadEvent::Start);
        self.privacy_load = LoadState::Loading;
        Effect::changed(true)
            .command(UiCommand::LoadPrivacySettings)
            .command(UiCommand::LoadBlocklist)
    }

    pub fn step(&mut self, event: SettingsEvent) -> Effect {
        match event {
            SettingsEvent::Open => {
                self.drawer = SettingsDrawerPhase::Open { synced: false };
                let mut effect = Effect::changed(true)
                    .command(UiCommand::LoadCallCameras)
                    .command(UiCommand::LoadStorageOverview);
                if self.settings_tab == SettingsTab::Media {
                    self.db_recovery.load = LoadState::Loading;
                    effect = effect.command(UiCommand::LoadDatabaseHealth);
                }
                effect
            }
            SettingsEvent::Close => {
                let changed = self.drawer.is_open()
                    || self.confirm_logout.is_open()
                    || self.db_recovery.confirm_reset_session.is_open()
                    || self.privacy_load.is_loading();
                self.drawer = SettingsDrawerPhase::Closed;
                self.confirm_logout = ConfirmPhase::Closed;
                self.db_recovery.confirm_reset_session = ConfirmPhase::Closed;
                self.privacy_load = LoadState::Idle;
                self.privacy_exceptions_dialog.close();
                Effect::changed(changed)
            }
            SettingsEvent::ToggleOpen => {
                if self.drawer.is_open() {
                    self.step(SettingsEvent::Close)
                } else {
                    self.step(SettingsEvent::Open)
                }
            }
            SettingsEvent::SelectTab(tab) => {
                let changed = self.settings_tab != tab;
                self.settings_tab = tab;
                if tab == SettingsTab::Privacy
                    && !self.privacy.loaded
                    && !self.privacy_load.is_loading()
                {
                    let mut effect = self.start_privacy_request();
                    effect.changed = true;
                    return effect;
                }
                if tab == SettingsTab::Media {
                    self.db_recovery.load = LoadState::Loading;
                    return Effect::changed(changed)
                        .command(UiCommand::LoadCallCameras)
                        .command(UiCommand::LoadStorageOverview)
                        .command(UiCommand::LoadDatabaseHealth);
                }
                Effect::changed(changed)
            }
            SettingsEvent::SyncOverlay => match self.drawer {
                SettingsDrawerPhase::Open { synced: false } => {
                    self.drawer = SettingsDrawerPhase::Open { synced: true };
                    let mut effect = self.start_privacy_request();
                    effect.changed = true;
                    effect
                }
                _ => Effect::none(),
            },
            SettingsEvent::MountOverlay => {
                if let SettingsDrawerPhase::Open { .. } = self.drawer {
                    self.drawer = SettingsDrawerPhase::Open { synced: false };
                    self.step(SettingsEvent::SyncOverlay)
                } else {
                    Effect::none()
                }
            }
            SettingsEvent::PrivacyLoaded(settings) => {
                let changed = self.privacy != settings || self.privacy_load.is_loading();
                self.privacy = settings;
                self.privacy_load = LoadState::Loaded;
                Effect::changed(changed)
            }
            SettingsEvent::SetPrivacyScope { kind, scope } => {
                self.privacy.set_scope(kind, Some(scope.clone()));
                Effect::changed(true).command(UiCommand::SetPrivacySetting { kind, scope })
            }
            SettingsEvent::SetDefaultDisappearingSecs(secs) => {
                self.privacy.default_disappearing_secs = secs;
                Effect::changed(true).command(UiCommand::SetDefaultDisappearingTimer { secs })
            }
            SettingsEvent::DatabaseHealthLoaded(health) => {
                let changed = self.db_recovery.health.as_ref() != Some(&health)
                    || self.db_recovery.phase != DatabaseRecoveryPhase::Idle
                    || self.db_recovery.load != LoadState::Loaded;
                self.db_recovery.health = Some(health);
                self.db_recovery.phase = DatabaseRecoveryPhase::Idle;
                self.db_recovery.load = LoadState::Loaded;
                Effect::changed(changed)
            }
            SettingsEvent::CheckDatabaseIntegrity => {
                if self.db_recovery.phase.is_busy() {
                    return Effect::none();
                }
                self.db_recovery.phase = DatabaseRecoveryPhase::CheckingIntegrity;
                Effect::changed(true).command(UiCommand::CheckDatabaseIntegrity)
            }
            SettingsEvent::CreateDatabaseBackup => {
                if self.db_recovery.phase.is_busy() {
                    return Effect::none();
                }
                self.db_recovery.phase = DatabaseRecoveryPhase::BackingUp;
                Effect::changed(true).command(UiCommand::CreateDatabaseBackup)
            }
            SettingsEvent::RequestResetSession => self
                .db_recovery
                .confirm_reset_session
                .step(ConfirmEvent::Request),
            SettingsEvent::CancelResetSession => self
                .db_recovery
                .confirm_reset_session
                .step(ConfirmEvent::Cancel),
            SettingsEvent::ConfirmResetSession => {
                let changed = self.db_recovery.confirm_reset_session.is_open();
                self.db_recovery.confirm_reset_session = ConfirmPhase::Closed;
                Effect::changed(changed).command(UiCommand::ResetWhatsAppSession)
            }
            SettingsEvent::RequestLogout => self.confirm_logout.step(ConfirmEvent::Request),
            SettingsEvent::CancelLogout => self.confirm_logout.step(ConfirmEvent::Cancel),
            SettingsEvent::RequestDeleteChat(chat) => {
                self.confirm_delete_chat.step(DialogEvent::Open(chat))
            }
            SettingsEvent::CancelDeleteChat => self.confirm_delete_chat.step(DialogEvent::Close),
            SettingsEvent::RequestClearChat(chat) => {
                self.confirm_clear_chat.step(DialogEvent::Open(chat.clone()));
                self.clear_chat_delete_starred = DeleteStarredChoice::Keep;
                self.clear_chat_mode = ClearChatMode::Messages;
                Effect::changed(true).command(UiCommand::LoadStorageChat { chat })
            }
            SettingsEvent::CancelClearChat => {
                let changed = self.confirm_clear_chat.close()
                    || self.clear_chat_delete_starred != DeleteStarredChoice::Keep
                    || self.clear_chat_mode != ClearChatMode::Messages;
                self.clear_chat_delete_starred = DeleteStarredChoice::Keep;
                self.clear_chat_mode = ClearChatMode::Messages;
                Effect::changed(changed)
            }
            SettingsEvent::ToggleClearStarred => {
                self.clear_chat_delete_starred = self.clear_chat_delete_starred.toggle();
                Effect::changed(true)
            }
            SettingsEvent::ToggleClearMediaOnly => {
                self.clear_chat_mode = self.clear_chat_mode.toggle();
                if self.clear_chat_mode.is_media_only() {
                    self.clear_chat_delete_starred = DeleteStarredChoice::Keep;
                }
                Effect::changed(true)
            }
            SettingsEvent::RequestDeleteForEveryone(chat, message_id) => self
                .confirm_delete_for_everyone
                .step(DialogEvent::Open((chat, message_id))),
            SettingsEvent::CancelDeleteForEveryone => {
                self.confirm_delete_for_everyone.step(DialogEvent::Close)
            }
            SettingsEvent::RequestBulkDelete(chat, ids) => self
                .confirm_bulk_delete_for_everyone
                .step(DialogEvent::Open((chat, ids))),
            SettingsEvent::CancelBulkDelete => self
                .confirm_bulk_delete_for_everyone
                .step(DialogEvent::Close),
        }
    }
}

impl AppUiState {
    pub fn settings_step(&mut self, event: SettingsEvent) -> bool {
        let was_loading = self.settings_ui.privacy_load.is_loading();
        let effect = self.settings_ui.step(event);
        if !was_loading && self.settings_ui.privacy_load.is_loading() {
            self.contacts.blocklist_load = LoadState::Idle;
        }
        let changed = self.apply_effect(effect);
        if self.settings_ui.drawer.is_open()
            && self.settings_ui.settings_tab == SettingsTab::Account
            && !self.notices.load.is_loaded()
            && !self.notices.load.is_loading()
        {
            self.request_account_notices();
        }
        changed
    }

    pub fn open_settings(&mut self) {
        self.settings_step(SettingsEvent::Open);
        self.sync_settings_overlay();
    }

    pub fn close_settings(&mut self) {
        self.settings_step(SettingsEvent::Close);
    }

    pub fn sync_settings_overlay(&mut self) -> bool {
        self.settings_step(SettingsEvent::SyncOverlay)
    }

    pub fn request_privacy_settings(&mut self) {
        if self.settings_ui.privacy_load.is_loading() {
            return;
        }
        self.contacts.blocklist_load = LoadState::Idle;
        self.settings_ui.privacy_load = LoadState::Loading;
        self.dispatch(UiCommand::LoadPrivacySettings);
        self.dispatch(UiCommand::LoadBlocklist);
    }

    pub fn update_app_settings(&mut self, f: impl FnOnce(&mut AppSettings)) {
        f(&mut self.settings);
        let settings = self.settings.clone();
        self.dispatch(UiCommand::UpdateSettings(settings));
    }

    pub fn set_keep_chats_archived(&mut self, keep: bool) {
        self.settings.keep_chats_archived = keep;
        self.dispatch(UiCommand::SetKeepChatsArchived(keep));
    }

    pub fn request_clear_chat(&mut self, chat: ChatId) {
        self.settings_step(SettingsEvent::RequestClearChat(chat));
    }

    pub fn cancel_clear_chat(&mut self) {
        self.settings_step(SettingsEvent::CancelClearChat);
    }

    pub fn toggle_clear_media_only(&mut self) {
        self.settings_step(SettingsEvent::ToggleClearMediaOnly);
    }
}

#[derive(Default)]
pub struct CallFavoritesDialogState {
    pub query: TextEdit,
}

impl AppUiState {
    pub fn open_call_favorites(&mut self) {
        self.calls.favorites_dialog.open(CallFavoritesDialogState {
            query: TextEdit::default(),
        });
        self.dispatch(UiCommand::LoadContacts);
    }

    pub fn close_call_favorites(&mut self) {
        self.calls.favorites_dialog.close();
    }

    pub fn toggle_call_favorite(&mut self, user_id: &UserId) -> bool {
        let added = self.settings.toggle_call_favorite(user_id.as_str());
        let settings = self.settings.clone();
        self.dispatch(UiCommand::UpdateSettings(settings));
        added
    }
}

pub struct PrivacyExceptionsDialogState {
    pub kind: PrivacySettingKind,
    pub query: TextEdit,
    pub selected: HashSet<UserId>,
}

impl AppUiState {
    pub fn open_privacy_exceptions(&mut self, kind: PrivacySettingKind) {
        if !PrivacySettings::supports_exceptions(kind) {
            return;
        }
        let selected = self
            .settings_ui
            .privacy
            .exceptions(kind)
            .iter()
            .cloned()
            .collect();
        self.settings_ui
            .privacy_exceptions_dialog
            .open(PrivacyExceptionsDialogState {
                kind,
                query: TextEdit::default(),
                selected,
            });
        self.dispatch(UiCommand::LoadContacts);
        if self.settings_ui.privacy.exception_load(kind) == crate::domain::PrivacyListLoadState::NotLoaded {
            self.dispatch(UiCommand::LoadPrivacyExceptions { kind });
        }
    }

    pub fn retry_privacy_exceptions(&mut self, kind: PrivacySettingKind) {
        self.dispatch(UiCommand::LoadPrivacyExceptions { kind });
    }

    pub fn close_privacy_exceptions(&mut self) {
        self.settings_ui.privacy_exceptions_dialog.close();
    }

    pub fn toggle_privacy_exception(&mut self, user: &UserId) {
        if let Some(dialog) = self.settings_ui.privacy_exceptions_dialog.as_mut()
            && !dialog.selected.remove(user)
        {
            dialog.selected.insert(user.clone());
        }
    }

    pub fn save_privacy_exceptions(&mut self) {
        let Some(dialog) = self.settings_ui.privacy_exceptions_dialog.take() else {
            return;
        };
        let mut users: Vec<UserId> = dialog.selected.into_iter().collect();
        users.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        self.dispatch(UiCommand::SetPrivacyExceptions {
            kind: dialog.kind,
            users,
        });
    }
}
