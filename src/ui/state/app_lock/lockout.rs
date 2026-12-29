use std::time::Instant;

use super::{AppLockUi, AppUiState, UiCommand};
use crate::domain::{
    APP_LOCK_MAX_BACKOFF_SECS, app_lock_lockout_remaining, app_lock_record_failure,
};

impl AppLockUi {
    pub(super) fn record_activity(&mut self) {
        self.last_activity_at = Some(Instant::now());
        self.last_activity_wall = Some(crate::ui::format::now_ts());
    }

    pub(super) fn clear_activity(&mut self) {
        self.last_activity_at = None;
        self.last_activity_wall = None;
    }

    pub(super) fn idle_elapsed_secs(&self, now: i64) -> Option<u64> {
        let mono_elapsed = self.last_activity_at?.elapsed().as_secs();
        let wall_elapsed = self
            .last_activity_wall
            .map_or(0, |prev| now.saturating_sub(prev).max(0) as u64);
        Some(mono_elapsed.max(wall_elapsed))
    }
}

impl AppUiState {
    pub fn clamp_persisted_app_lockout(&mut self, now: i64) -> bool {
        let max_until = now.saturating_add(APP_LOCK_MAX_BACKOFF_SECS);
        if self.settings.app_lock_lockout_until > max_until {
            self.settings.app_lock_lockout_until = max_until;
            let settings = self.settings.clone();
            self.dispatch(UiCommand::UpdateSettings(settings));
            true
        } else {
            false
        }
    }

    pub(super) fn reset_app_lock_failures(&mut self) {
        if self.settings.app_lock_failed_attempts != 0
            || self.settings.app_lock_lockout_until != 0
        {
            self.settings.app_lock_failed_attempts = 0;
            self.settings.app_lock_lockout_until = 0;
            let settings = self.settings.clone();
            self.dispatch(UiCommand::UpdateSettings(settings));
        }
    }

    pub(super) fn record_app_lock_failure(&mut self, now: i64) -> i64 {
        let (attempts, until) =
            app_lock_record_failure(self.settings.app_lock_failed_attempts, now);
        self.settings.app_lock_failed_attempts = attempts;
        self.settings.app_lock_lockout_until = until;
        let settings = self.settings.clone();
        self.dispatch(UiCommand::UpdateSettings(settings));
        app_lock_lockout_remaining(until, now)
    }
}
