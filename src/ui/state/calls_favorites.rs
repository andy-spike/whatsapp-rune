use super::*;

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
