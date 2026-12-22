use super::*;

#[derive(Default)]
pub struct NoticesState {
    pub notices: AccountNotices,
    pub load: LoadState,
}

impl AppUiState {
    pub fn request_account_notices(&mut self) {
        if self.notices.load.is_loading() {
            return;
        }
        self.notices.load = LoadState::Loading;
        self.dispatch(UiCommand::LoadAccountNotices);
    }

    pub fn apply_account_notices(&mut self, notices: AccountNotices) -> bool {
        let changed = self.notices.notices != notices || self.notices.load.is_loading();
        self.notices.notices = notices;
        self.notices.load = LoadState::Loaded;
        changed
    }

    pub fn account_notice_lines(&self) -> Vec<String> {
        self.notices
            .notices
            .plain_lines(crate::ui::format::now_ts())
    }
}
