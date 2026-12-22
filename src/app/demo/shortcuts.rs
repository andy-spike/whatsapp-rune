use super::*;

use crate::ui::state::SettingsTab;

fn shortcuts_scene(s: &mut AppUiState, dark: bool) {
    chat_dark(s);
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    let _ = s.settings_step(SettingsEvent::Open);
    let _ = s.settings_step(SettingsEvent::SelectTab(SettingsTab::Shortcuts));
}

pub fn shortcuts_settings_dark(s: &mut AppUiState) {
    shortcuts_scene(s, true);
}

pub fn shortcuts_settings_light(s: &mut AppUiState) {
    shortcuts_scene(s, false);
}
