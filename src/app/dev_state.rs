use super::*;

#[derive(serde::Serialize, serde::Deserialize)]
struct DevStateSnapshot {
    active_chat: Option<String>,
    filter: ChatFilter,
    drafts: HashMap<String, String>,
    composer_draft: String,
    info_drawer_open: bool,
    settings_open: bool,
    search_input: String,
}

pub fn save_dev_state(s: &AppUiState) -> Vec<u8> {
    let mut drafts: HashMap<String, String> = s
        .composer
        .drafts
        .iter()
        .map(|(k, v)| (k.as_str().to_owned(), v.clone()))
        .collect();
    if let Some(active) = s.chat.active_chat.id() {
        if s.composer.composer_draft.text.is_empty() {
            drafts.remove(active.as_str());
        } else {
            drafts.insert(
                active.as_str().to_owned(),
                s.composer.composer_draft.text.clone(),
            );
        }
    }
    let snapshot = DevStateSnapshot {
        active_chat: s.chat.active_chat.id().map(|id| id.as_str().to_owned()),
        filter: s.chat_list.filter.clone(),
        drafts,
        composer_draft: s.composer.composer_draft.text.clone(),
        info_drawer_open: s.chat.info_drawer.is_open(),
        settings_open: s.settings_ui.is_open(),
        search_input: s.search.search_input.text.clone(),
    };
    serde_json::to_vec(&snapshot).unwrap_or_default()
}

pub fn restore_dev_state(s: &mut AppUiState, bytes: Vec<u8>) {
    let Ok(snapshot) = serde_json::from_slice::<DevStateSnapshot>(&bytes) else {
        return;
    };
    s.chat_list.filter = snapshot.filter;
    if let Some(chat) = snapshot.active_chat {
        let _ = s
            .chat
            .active_chat
            .step(ActiveChatEvent::Open(ChatId::new(chat)));
    } else {
        let _ = s.chat.active_chat.step(ActiveChatEvent::Close);
    }
    s.composer.drafts = snapshot
        .drafts
        .into_iter()
        .map(|(k, v)| (ChatId::new(k), v))
        .collect();
    s.composer.draft_entries = s
        .composer
        .drafts
        .iter()
        .map(|(chat, text)| {
            (
                chat.clone(),
                crate::domain::ChatDraft {
                    text: text.clone(),
                    ..crate::domain::ChatDraft::default()
                },
            )
        })
        .collect();
    s.composer.composer_draft = rune::TextEdit::new(snapshot.composer_draft);
    if snapshot.info_drawer_open {
        let _ = s.chat.info_drawer.step(InfoDrawerEvent::Open);
    } else {
        let _ = s.chat.info_drawer.step(InfoDrawerEvent::Close);
    }
    if snapshot.settings_open {
        let _ = s.settings_step(SettingsEvent::Open);
    } else {
        let _ = s.settings_step(SettingsEvent::Close);
    }
    s.search.search_input = rune::TextEdit::new(snapshot.search_input);
}
