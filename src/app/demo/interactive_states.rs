use super::interactive::{ACME_PHOTO, acme_chat, quick_reply, set_chat, show_messages};
use super::*;
use crate::domain::{
    InteractiveAction, InteractiveCard, InteractiveHeader, InteractiveListRow,
    InteractiveListSection, InteractiveSource,
};
use crate::ui::state::{CardAnswerPhase, CardKey};

fn state_preview_message(
    id: &'static str,
    ago: i64,
    source: InteractiveSource,
    actions: Vec<InteractiveAction>,
) -> MessageItem {
    set_chat(msg(Msg {
        id,
        from: ACME_PHOTO,
        name: "Acme Coffee",
        ago,
        kind: MessageKind::Interactive {
            cards: vec![InteractiveCard {
                header: InteractiveHeader::Text("State preview".into()),
                body: Some("Short body for the card state preview.".into()),
                footer: None,
                actions,
                source,
            }],
        },
    }))
}

fn open_demo_states(s: &mut AppUiState) {
    let list_action = InteractiveAction::SelectFromList {
        label: "View list".into(),
        sections: vec![InteractiveListSection {
            title: None,
            rows: vec![InteractiveListRow {
                id: "row-1".into(),
                title: "Row one".into(),
                description: None,
            }],
        }],
    };
    let messages = vec![
        state_preview_message(
            "state-answered",
            180,
            InteractiveSource::Buttons,
            vec![
                quick_reply("state-a", "Option A"),
                quick_reply("state-b", "Option B"),
            ],
        ),
        state_preview_message(
            "state-sending",
            120,
            InteractiveSource::List,
            vec![list_action],
        ),
        state_preview_message(
            "state-failed",
            60,
            InteractiveSource::NativeFlow { version: 1 },
            vec![quick_reply("state-retry", "Retry me")],
        ),
    ];
    show_messages(s, messages);
    let chat = acme_chat();
    s.interactive.card_answers.insert(
        CardKey {
            chat: chat.clone(),
            message_id: MessageId::new("state-answered"),
            card_index: 0,
        },
        CardAnswerPhase::Answered {
            action_index: 0,
            label: "Option A".into(),
        },
    );
    s.interactive.card_answers.insert(
        CardKey {
            chat: chat.clone(),
            message_id: MessageId::new("state-sending"),
            card_index: 0,
        },
        CardAnswerPhase::Sending {
            action_index: 0,
            label: "View list".into(),
            repeatable: true,
            response_id: None,
        },
    );
    s.interactive.card_answers.insert(
        CardKey {
            chat,
            message_id: MessageId::new("state-failed"),
            card_index: 0,
        },
        CardAnswerPhase::Failed,
    );
}

pub fn interactive_states(s: &mut AppUiState) {
    open_demo_states(s);
}

pub fn interactive_states_light(s: &mut AppUiState) {
    open_demo_states(s);
    s.settings.theme = ThemePreference::Light;
}
