use super::*;

use crate::ui::state::NavSection;

fn ensure_contact(s: &mut AppUiState, id: &str, name: &str, phone: &str) {
    let user = UserId::new(id);
    s.contacts.items.entry(user.clone()).or_insert_with(|| ContactInfo {
        id: user,
        name: Some(name.to_owned()),
        push_name: None,
        phone: Some(phone.to_owned()),
        about: None,
        avatar_path: None,
        username: None,
    });
}

fn favorites_scene(s: &mut AppUiState, dark: bool) {
    workspace(s);
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    ensure_contact(s, BOB, "Bob Martínez", "15551230002");
    ensure_contact(s, MIA, "Mia Chen", "15551230003");
    s.settings.call_favorite_contacts = vec![ADA.to_owned(), BOB.to_owned(), MIA.to_owned()];
    s.chat_list.nav_section = NavSection::Calls;
}

pub fn calls_favorites_dark(s: &mut AppUiState) {
    favorites_scene(s, true);
}

pub fn calls_favorites_light(s: &mut AppUiState) {
    favorites_scene(s, false);
}

fn favorites_dialog_scene(s: &mut AppUiState, dark: bool) {
    favorites_scene(s, dark);
    s.open_call_favorites();
}

pub fn calls_favorites_dialog_dark(s: &mut AppUiState) {
    favorites_dialog_scene(s, true);
}

pub fn calls_favorites_dialog_light(s: &mut AppUiState) {
    favorites_dialog_scene(s, false);
}
