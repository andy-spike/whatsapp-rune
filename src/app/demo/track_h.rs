use super::*;
use crate::domain::{ChatId, ThemePreference};
use crate::ui::state::{CameraEvent, SettingsTab};

pub fn camera_preview(s: &mut AppUiState) {
    chat_dark(s);
    let _ = s
        .chat
        .active_chat
        .step(ActiveChatEvent::Open(ChatId::new(ADA)));
    let _ = s.camera.step(CameraEvent::Open {
        chat: ChatId::new(ADA),
    });
    let _ = s.camera.step(CameraEvent::FirstFrame);
}

pub fn camera_preview_light(s: &mut AppUiState) {
    chat_light(s);
    let _ = s
        .chat
        .active_chat
        .step(ActiveChatEvent::Open(ChatId::new(ADA)));
    let _ = s.camera.step(CameraEvent::Open {
        chat: ChatId::new(ADA),
    });
    let _ = s.camera.step(CameraEvent::FirstFrame);
}

pub fn camera_captured(s: &mut AppUiState) {
    camera_preview(s);
    let _ = s.camera.step(CameraEvent::TakePhoto);
    let _ = s.camera.step(CameraEvent::PhotoTaken {
        path: std::path::PathBuf::from("/tmp/whatsapp-rune-demo-camera.png"),
    });
}

pub fn camera_captured_light(s: &mut AppUiState) {
    camera_preview_light(s);
    let _ = s.camera.step(CameraEvent::TakePhoto);
    let _ = s.camera.step(CameraEvent::PhotoTaken {
        path: std::path::PathBuf::from("/tmp/whatsapp-rune-demo-camera.png"),
    });
}

pub fn camera_failed(s: &mut AppUiState) {
    chat_dark(s);
    let _ = s
        .chat
        .active_chat
        .step(ActiveChatEvent::Open(ChatId::new(ADA)));
    let _ = s.camera.step(CameraEvent::Open {
        chat: ChatId::new(ADA),
    });
    let _ = s.camera.step(CameraEvent::Failed {
        message: "Couldn't open the camera. It may be in use by another app.".to_owned(),
    });
}

pub fn camera_failed_light(s: &mut AppUiState) {
    chat_light(s);
    let _ = s
        .chat
        .active_chat
        .step(ActiveChatEvent::Open(ChatId::new(ADA)));
    let _ = s.camera.step(CameraEvent::Open {
        chat: ChatId::new(ADA),
    });
    let _ = s.camera.step(CameraEvent::Failed {
        message: "Couldn't open the camera. It may be in use by another app.".to_owned(),
    });
}

pub fn settings_media_light(s: &mut AppUiState) {
    chat_light(s);
    s.settings.theme = ThemePreference::Light;
    let _ = s.settings_step(SettingsEvent::Open);
    let _ = s.settings_step(SettingsEvent::SelectTab(SettingsTab::Media));
}
