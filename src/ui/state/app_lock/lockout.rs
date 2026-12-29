use std::time::Instant;

use super::{AppLockUi, AppUiState, UiCommand};
use crate::domain::{
    APP_LOCK_MAX_BACKOFF_SECS, ActiveCallState, CallLocalVideoState, app_lock_lockout_remaining,
    app_lock_record_failure,
};
use crate::ui::state::CallEvent;

pub(crate) fn locked_call_stop_event(call: &ActiveCallState) -> Option<CallEvent> {
    if matches!(
        call.local_video_state,
        CallLocalVideoState::Screen | CallLocalVideoState::StartingScreen { .. }
    ) {
        Some(CallEvent::StopScreenShare)
    } else if matches!(call.local_video_state, CallLocalVideoState::Camera)
        || call.video.local_camera_on()
    {
        Some(CallEvent::StopCallVideo)
    } else {
        None
    }
}

pub(crate) fn capture_call_video(
    state: &AppUiState,
    event: &crate::bridge::BackendEvent,
) -> Option<Option<(CallLocalVideoState, bool)>> {
    matches!(event, crate::bridge::BackendEvent::ActiveCallUpdated(Some(_))).then(|| {
        state
            .calls
            .active
            .call()
            .map(|call| (call.local_video_state, call.video.local_camera_on()))
    })
}

pub(crate) fn enforce_locked_call_video(
    state: &mut AppUiState,
    prev: Option<Option<(CallLocalVideoState, bool)>>,
) -> bool {
    let Some(prev) = prev else {
        return false;
    };
    if !state.is_app_lock_locked() {
        return false;
    }
    let Some(call) = state.calls.active.call() else {
        return false;
    };
    let next = (call.local_video_state, call.video.local_camera_on());
    if prev == Some(next) {
        return false;
    }
    let Some(stop_event) = locked_call_stop_event(call) else {
        return false;
    };
    state.calls_step(stop_event)
}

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
