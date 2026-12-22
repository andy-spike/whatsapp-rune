use super::*;

use crate::ui::state::SettingsTab;

fn spell_settings_scene(s: &mut AppUiState, dark: bool) {
    chat_dark(s);
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    s.settings.spell_check_enabled = true;
    let _ = s.settings_step(SettingsEvent::Open);
    let _ = s.settings_step(SettingsEvent::SelectTab(SettingsTab::General));
}

pub fn spell_check_settings_dark(s: &mut AppUiState) {
    spell_settings_scene(s, true);
}

pub fn spell_check_settings_light(s: &mut AppUiState) {
    spell_settings_scene(s, false);
}

fn spell_composer_scene(s: &mut AppUiState, dark: bool) {
    chat_dark(s);
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    s.settings.spell_check_enabled = true;
    s.composer.composer_draft = rune::TextEdit::new("Helo wrld, this is a speling test");
}

pub fn spell_check_composer_dark(s: &mut AppUiState) {
    spell_composer_scene(s, true);
}

pub fn spell_check_composer_light(s: &mut AppUiState) {
    spell_composer_scene(s, false);
}
