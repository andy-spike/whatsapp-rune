use super::*;

use crate::domain::{EventRsvp, EventRsvpStatus};
use crate::ui::state::ComposerEvent;

fn event_scene(s: &mut AppUiState, dark: bool) {
    workspace(s);
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    s.session.own_user_id = Some(UserId::new(ME));
    let start = now_ts() + 3_600;
    let mut item = msg(Msg {
        id: "m_event",
        from: BOB,
        name: "Bob Martínez",
        ago: 120,
        kind: MessageKind::Event {
            name: "Design critique".into(),
            description: Some("Bring your latest mockups and questions.".into()),
            start_time: start,
            end_time: Some(start + 3_600),
            location_name: Some("Studio B".into()),
            location_address: None,
            join_link: None,
            canceled: false,
            extra_guests_allowed: true,
            responses: vec![
                EventRsvp {
                    user_id: UserId::new(ADA),
                    user_name: Some("Ada Lovelace".into()),
                    status: EventRsvpStatus::Going,
                    extra_guests: 1,
                    timestamp: now_ts() - 60,
                },
                EventRsvp {
                    user_id: UserId::new(MIA),
                    user_name: Some("Mia Chen".into()),
                    status: EventRsvpStatus::Maybe,
                    extra_guests: 0,
                    timestamp: now_ts() - 40,
                },
            ],
        },
    });
    item.chat_id = ChatId::new(TEAM);
    let id = item.id.clone();
    s.chat.messages.entry(ChatId::new(TEAM)).or_default().push(item);
    let team = ChatId::new(TEAM);
    s.bump_messages_version(&team);
    let _ = id;
}

pub fn event_plus_one_dark(s: &mut AppUiState) {
    event_scene(s, true);
}

pub fn event_plus_one_light(s: &mut AppUiState) {
    event_scene(s, false);
}

fn event_dialog_scene(s: &mut AppUiState, dark: bool) {
    workspace(s);
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    s.composer_step(ComposerEvent::OpenEventDialog(
        crate::ui::state::EventDialogState {
            name: rune::TextEdit::new("Design critique"),
            description: rune::TextEdit::new("Bring your latest mockups."),
            start: rune::TextEdit::new("2026-12-23 18:00"),
            end: rune::TextEdit::default(),
            location: rune::TextEdit::new("Studio B"),
            join_link: rune::TextEdit::default(),
            extra_guests_allowed: true,
        },
    ));
}

pub fn event_dialog_dark(s: &mut AppUiState) {
    event_dialog_scene(s, true);
}

pub fn event_dialog_light(s: &mut AppUiState) {
    event_dialog_scene(s, false);
}
