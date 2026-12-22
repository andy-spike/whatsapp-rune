use super::*;

use crate::domain::{ActiveCallState, CallLocalVideoState, CallPhaseUi};
use crate::ui::state::{
    AppLockSetupAction, AppLockState, CallViewMode, SettingsTab,
};

const FIXTURE_HASH: &str =
    "$argon2id$v=19$m=19456,t=2,p=1$Zml4dHVyZXNhbHRzb21lc2FsdA$Zml4dHVyZWhhc2hmaXh0dXJlaGFzaGZpeHR1cmVoYXNo";

fn locked_scene(s: &mut AppUiState, dark: bool) {
    workspace(s);
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    s.settings.app_lock_hash = Some(FIXTURE_HASH.to_owned());
    s.app_lock.state = AppLockState::Locked;
    s.app_lock.input = rune::TextEdit::new("fixture-password").secure();
    s.app_lock.error = Some("Incorrect password".to_owned());
}

pub fn app_lock_dark(s: &mut AppUiState) {
    locked_scene(s, true);
}

pub fn app_lock_light(s: &mut AppUiState) {
    locked_scene(s, false);
}

fn forgot_scene(s: &mut AppUiState, dark: bool) {
    locked_scene(s, dark);
    s.app_lock.input = rune::TextEdit::default();
    s.app_lock.error = None;
    s.app_lock.forgot_confirm = crate::ui::state::ConfirmPhase::Confirming;
}

pub fn app_lock_forgot_dark(s: &mut AppUiState) {
    forgot_scene(s, true);
}

pub fn app_lock_forgot_light(s: &mut AppUiState) {
    forgot_scene(s, false);
}

fn call_scene(s: &mut AppUiState, dark: bool) {
    locked_scene(s, dark);
    s.app_lock.input = rune::TextEdit::default();
    s.app_lock.error = None;
    s.calls.active = crate::ui::state::ActiveCallPhase::Active {
        call: ActiveCallState {
            call_id: "fixture-call".into(),
            peer_chat: None,
            title: "Ada Lovelace".into(),
            is_group: false,
            is_video: false,
            phase: CallPhaseUi::Connected,
            connected_at: Some(now_ts() - 65),
            muted: true,
            speaker_muted: false,
            participants: Vec::new(),
            hand_raised: false,
            waiting_room: None,
            call_link_url: None,
            video: Default::default(),
            video_prompt: 0,
            local_video_state: Default::default(),
            remote_screen_share: None,
        },
        mode: CallViewMode::Expanded,
        elapsed_secs: 65,
    };
}

fn incoming_scene(s: &mut AppUiState, dark: bool) {
    call_scene(s, dark);
    s.calls.active = crate::ui::state::ActiveCallPhase::default();
    s.calls.incoming =
        crate::ui::state::IncomingCallPhase::Ringing(crate::domain::IncomingCallAlert {
            call_id: "fixture-ringing".into(),
            caller: UserId::new(super::ADA),
            caller_name: "Ada Lovelace".into(),
            caller_avatar: None,
            group_jid: None,
            is_video: true,
            is_group: false,
            received_at: crate::ui::format::now_ts(),
        });
}

pub fn app_lock_incoming_dark(s: &mut AppUiState) {
    incoming_scene(s, true);
}

pub fn app_lock_incoming_light(s: &mut AppUiState) {
    incoming_scene(s, false);
}

pub fn app_lock_call_dark(s: &mut AppUiState) {
    call_scene(s, true);
}

pub fn app_lock_call_light(s: &mut AppUiState) {
    call_scene(s, false);
}

fn screen_share_scene(s: &mut AppUiState, dark: bool) {
    call_scene(s, dark);
    if let crate::ui::state::ActiveCallPhase::Active { call, .. } = &mut s.calls.active {
        call.local_video_state = CallLocalVideoState::Screen;
    }
}

pub fn app_lock_screen_share_dark(s: &mut AppUiState) {
    screen_share_scene(s, true);
}

pub fn app_lock_screen_share_light(s: &mut AppUiState) {
    screen_share_scene(s, false);
}

fn privacy_scene(s: &mut AppUiState, dark: bool, configured: bool) {
    workspace(s);
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    if configured {
        s.settings.app_lock_hash = Some(FIXTURE_HASH.to_owned());
    }
    s.settings.app_lock_timeout = crate::domain::AppLockTimeout::FifteenMinutes;
    let _ = s.settings_step(SettingsEvent::Open);
    let _ = s.settings_step(SettingsEvent::SelectTab(SettingsTab::Privacy));
    s.settings_ui.privacy_load = LoadState::Loaded;
}

pub fn settings_privacy_app_lock_dark(s: &mut AppUiState) {
    privacy_scene(s, true, true);
}

pub fn settings_privacy_app_lock_light(s: &mut AppUiState) {
    privacy_scene(s, false, true);
}

pub fn app_lock_setup_dark(s: &mut AppUiState) {
    privacy_scene(s, true, false);
    s.app_lock_setup_start(AppLockSetupAction::Set);
}

pub fn app_lock_setup_light(s: &mut AppUiState) {
    privacy_scene(s, false, false);
    s.app_lock_setup_start(AppLockSetupAction::Set);
}

pub fn app_lock_unknown_dark(s: &mut AppUiState) {
    workspace(s);
    s.settings.theme = ThemePreference::Dark;
    s.app_lock.state = AppLockState::Unknown;
}

pub fn app_lock_unknown_light(s: &mut AppUiState) {
    workspace(s);
    s.settings.theme = ThemePreference::Light;
    s.app_lock.state = AppLockState::Unknown;
}

fn load_failed_scene(s: &mut AppUiState, dark: bool) {
    workspace(s);
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    s.app_lock.state = AppLockState::Unknown;
    s.app_lock.settings_error = Some("Couldn't load your settings. Try again.".to_owned());
}

pub fn app_lock_load_failed_dark(s: &mut AppUiState) {
    load_failed_scene(s, true);
}

pub fn app_lock_load_failed_light(s: &mut AppUiState) {
    load_failed_scene(s, false);
}

fn logging_out_scene(s: &mut AppUiState, dark: bool) {
    locked_scene(s, dark);
    s.app_lock.input = rune::TextEdit::default();
    s.app_lock.error = None;
    s.app_lock.state = AppLockState::LoggingOut;
}

pub fn app_lock_logging_out_dark(s: &mut AppUiState) {
    logging_out_scene(s, true);
}

pub fn app_lock_logging_out_light(s: &mut AppUiState) {
    logging_out_scene(s, false);
}
