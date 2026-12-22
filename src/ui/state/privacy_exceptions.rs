use super::*;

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
