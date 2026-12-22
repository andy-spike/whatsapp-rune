use super::*;

use crate::domain::{ArchivedStatus, StatusContent, StatusItem, StatusViewerEntry};
use crate::ui::state::NavSection;

fn viewer(id: &str, name: &str, viewed_at: i64, reaction: Option<&str>) -> StatusViewerEntry {
    StatusViewerEntry {
        user_id: UserId::new(id),
        name: name.to_owned(),
        avatar_path: None,
        viewed_at: Some(viewed_at),
        reaction: reaction.map(str::to_owned),
        reacted_at: reaction.map(|_| viewed_at + 120),
    }
}

fn archived_entry(id: &str, text: &str, timestamp: i64, viewers: Vec<StatusViewerEntry>) -> ArchivedStatus {
    ArchivedStatus {
        status: StatusItem {
            id: MessageId::new(id),
            author: UserId::new(ME),
            author_name: "You".into(),
            wire_author: Some(ME.to_owned()),
            outgoing: true,
            timestamp,
            content: StatusContent::Text {
                text: text.to_owned(),
                background_argb: 0xFF1E6E4F,
                font: 0,
            },
            viewed: true,
            raw_proto: None,
            audience: None,
        },
        viewers,
    }
}

fn archive_scene(s: &mut AppUiState, dark: bool) {
    workspace(s);
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    s.settings.status_archive_enabled = true;
    s.chat_list.nav_section = NavSection::Status;
    s.status.load = LoadState::Loaded;
    let now = now_ts();
    s.status.archived = vec![
        archived_entry(
            "archive-1",
            "Launch day recap for the design team",
            now - 2 * 86_400,
            vec![
                viewer(ADA, "Ada Lovelace", now - 2 * 86_400 + 200, Some("❤️")),
                viewer(BOB, "Bob Martínez", now - 2 * 86_400 + 900, Some("🔥")),
                viewer(MIA, "Mia Chen", now - 2 * 86_400 + 1_800, None),
            ],
        ),
        archived_entry(
            "archive-2",
            "Sunset from the climbing trip",
            now - 5 * 86_400,
            vec![viewer(ADA, "Ada Lovelace", now - 5 * 86_400 + 600, None)],
        ),
    ];
}

pub fn status_archive_dark(s: &mut AppUiState) {
    archive_scene(s, true);
}

pub fn status_archive_light(s: &mut AppUiState) {
    archive_scene(s, false);
}

fn archive_detail_scene(s: &mut AppUiState, dark: bool) {
    archive_scene(s, dark);
    s.open_archived_status(MessageId::new("archive-1"));
}

pub fn status_archive_detail_dark(s: &mut AppUiState) {
    archive_detail_scene(s, true);
}

pub fn status_archive_detail_light(s: &mut AppUiState) {
    archive_detail_scene(s, false);
}

fn settings_status_scene(s: &mut AppUiState, dark: bool) {
    archive_scene(s, dark);
    let _ = s.settings_step(SettingsEvent::Open);
    let _ = s.settings_step(SettingsEvent::SelectTab(crate::ui::state::SettingsTab::Privacy));
    s.settings_ui.privacy_load = LoadState::Idle;
}

pub fn settings_privacy_status_dark(s: &mut AppUiState) {
    settings_status_scene(s, true);
}

pub fn settings_privacy_status_light(s: &mut AppUiState) {
    settings_status_scene(s, false);
}
