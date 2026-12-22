use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::core::{Core, new_message_id};
use crate::whatsapp::jid;

use super::*;

struct Fixture {
    core: Arc<Core>,
    store: Arc<SqliteChatStore>,
    app: crate::bridge::AppBridge,
    chat: ChatId,
    original: MessageId,
}

fn fixture(cards: Vec<crate::domain::InteractiveCard>) -> Fixture {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = crate::bridge::channel(None);
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-out-interactive-{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let core = Arc::new(Core::new(store.clone(), worker.sink(), dir));
    let own = jid::parse("15559999999@s.whatsapp.net").unwrap();
    core.set_own(Some(&own), None);
    let chat = ChatId::new("15550001234@s.whatsapp.net");
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let original = MessageId::new("ORIG-1");
    let item = MessageItem {
        id: original.clone(),
        chat_id: chat.clone(),
        sender_id: UserId::new("15550001234@s.whatsapp.net"),
        sender_name: "Acme Coffee".into(),
        outgoing: false,
        timestamp: 1_700_000_000,
        kind: MessageKind::Interactive { cards },
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Read,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        link_preview: None,
    };
    store.upsert_message(&item).unwrap();
    Fixture {
        core,
        store,
        app,
        chat,
        original,
    }
}

impl Fixture {
    fn events(&self) -> Vec<BackendEvent> {
        let mut out = Vec::new();
        self.app.drain_events(&mut out);
        out
    }
}

fn quick_action(
    source: crate::domain::InteractiveSource,
    id: &str,
    label: &str,
    params: Option<&str>,
) -> crate::domain::InteractiveCard {
    crate::domain::InteractiveCard {
        header: crate::domain::InteractiveHeader::Text("Header".into()),
        body: Some("Body".into()),
        footer: None,
        actions: vec![crate::domain::InteractiveAction::QuickReply {
            id: id.into(),
            label: label.into(),
            params_json: params.map(str::to_owned),
            index: Some(2),
        }],
        source,
    }
}

#[test]
fn buttons_response_quotes_original_and_saves_optimistic_text() {
    let fx = fixture(vec![quick_action(
        crate::domain::InteractiveSource::Buttons,
        "yes-id",
        "Yes please",
        None,
    )]);
    let delivery = respond(&fx.core, &fx.chat, &fx.original, 0, 0, None).unwrap();
    assert_eq!(delivery.chat, fx.chat);
    let response = delivery
        .message
        .buttons_response_message
        .as_option()
        .unwrap();
    assert_eq!(response.selected_button_id.as_deref(), Some("yes-id"));
    assert_eq!(
        response.r#type,
        Some(wa::message::buttons_response_message::Type::DISPLAY_TEXT)
    );
    assert_eq!(
        response.response,
        Some(
            wa::message::buttons_response_message::Response::SelectedDisplayText(
                "Yes please".into()
            )
        )
    );
    let context = response.context_info.as_option().unwrap();
    assert_eq!(context.stanza_id.as_deref(), Some(fx.original.as_str()));
    assert_eq!(
        context.participant.as_deref(),
        Some("15550001234@s.whatsapp.net")
    );
    assert!(context.quoted_message.as_option().is_some());
    let stored = fx
        .store
        .get_message(&fx.chat, &delivery.id)
        .unwrap()
        .unwrap();
    assert!(stored.outgoing);
    assert_eq!(stored.kind, MessageKind::Text("Yes please".into()));
    assert_eq!(stored.receipt, ReceiptState::Pending);
    let quote = stored.reply_to.as_ref().unwrap();
    assert_eq!(quote.message_id, fx.original);
    assert_eq!(quote.sender_name, "Acme Coffee");
    assert_eq!(quote.preview, "Body");
    let raw = fx
        .store
        .get_raw_message(&fx.chat, &delivery.id)
        .unwrap()
        .unwrap();
    let decoded = whatsapp_rust::waproto::codec::message_decode(&raw).unwrap();
    assert_eq!(decoded, delivery.message);
}

#[test]
fn list_select_response_sets_title_and_row_id() {
    let fx = fixture(vec![crate::domain::InteractiveCard {
        header: crate::domain::InteractiveHeader::Text("Menu".into()),
        body: Some("Pick".into()),
        footer: None,
        actions: vec![crate::domain::InteractiveAction::SelectFromList {
            label: "View menu".into(),
            sections: vec![crate::domain::InteractiveListSection {
                title: Some("Hot".into()),
                rows: vec![crate::domain::InteractiveListRow {
                    id: "oat-latte".into(),
                    title: "Large oat latte".into(),
                    description: Some("Oat milk".into()),
                }],
            }],
        }],
        source: crate::domain::InteractiveSource::List,
    }]);
    let delivery = respond(&fx.core, &fx.chat, &fx.original, 0, 0, Some("oat-latte")).unwrap();
    let response = delivery.message.list_response_message.as_option().unwrap();
    assert_eq!(response.title.as_deref(), Some("Large oat latte"));
    assert_eq!(response.description.as_deref(), Some("Oat milk"));
    assert_eq!(
        response.list_type,
        Some(wa::message::list_response_message::ListType::SINGLE_SELECT)
    );
    assert_eq!(
        response
            .single_select_reply
            .as_option()
            .and_then(|reply| reply.selected_row_id.as_deref()),
        Some("oat-latte")
    );
    assert_eq!(
        response
            .context_info
            .as_option()
            .and_then(|c| c.stanza_id.as_deref()),
        Some(fx.original.as_str())
    );
    let stored = fx
        .store
        .get_message(&fx.chat, &delivery.id)
        .unwrap()
        .unwrap();
    assert_eq!(stored.kind, MessageKind::Text("Large oat latte".into()));
    assert!(stored.reply_to.is_some());
}

#[test]
fn list_select_missing_or_unknown_row_reports_error_and_persists_nothing() {
    let fx = fixture(vec![crate::domain::InteractiveCard {
        header: crate::domain::InteractiveHeader::Text("Menu".into()),
        body: Some("Pick".into()),
        footer: None,
        actions: vec![crate::domain::InteractiveAction::SelectFromList {
            label: "View menu".into(),
            sections: vec![crate::domain::InteractiveListSection {
                title: None,
                rows: vec![crate::domain::InteractiveListRow {
                    id: "oat-latte".into(),
                    title: "Large oat latte".into(),
                    description: None,
                }],
            }],
        }],
        source: crate::domain::InteractiveSource::List,
    }]);
    let _ = fx.events();
    assert!(respond(&fx.core, &fx.chat, &fx.original, 0, 0, None).is_none());
    assert!(respond(&fx.core, &fx.chat, &fx.original, 0, 0, Some("gone")).is_none());
    let events = fx.events();
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, BackendEvent::Error { .. }))
            .count(),
        2
    );
    assert!(
        fx.store
            .list_messages(&fx.chat, None, 50)
            .unwrap()
            .iter()
            .all(|m| m.id == fx.original)
    );
}

#[test]
fn template_response_sets_selected_id_index_and_carousel_card() {
    let fx = fixture(vec![
        quick_action(
            crate::domain::InteractiveSource::Template,
            "reserve",
            "Reserve a table",
            None,
        ),
        quick_action(
            crate::domain::InteractiveSource::Template,
            "other",
            "Other",
            None,
        ),
    ]);
    let delivery = respond(&fx.core, &fx.chat, &fx.original, 0, 0, None).unwrap();
    let response = delivery
        .message
        .template_button_reply_message
        .as_option()
        .unwrap();
    assert_eq!(response.selected_id.as_deref(), Some("reserve"));
    assert_eq!(
        response.selected_display_text.as_deref(),
        Some("Reserve a table")
    );
    assert_eq!(response.selected_index, Some(2));
    assert_eq!(response.selected_carousel_card_index, Some(0));
    assert_eq!(
        response
            .context_info
            .as_option()
            .and_then(|c| c.stanza_id.as_deref()),
        Some(fx.original.as_str())
    );
}

#[test]
fn template_response_without_carousel_leaves_card_index_unset() {
    let fx = fixture(vec![quick_action(
        crate::domain::InteractiveSource::Template,
        "reserve",
        "Reserve a table",
        None,
    )]);
    let delivery = respond(&fx.core, &fx.chat, &fx.original, 0, 0, None).unwrap();
    let response = delivery
        .message
        .template_button_reply_message
        .as_option()
        .unwrap();
    assert_eq!(response.selected_carousel_card_index, None);
    assert_eq!(response.selected_index, Some(2));
}

#[test]
fn native_flow_response_sets_body_native_name_params_and_version() {
    let fx = fixture(vec![quick_action(
        crate::domain::InteractiveSource::NativeFlow { version: 3 },
        "usual-1",
        "Reorder usual",
        Some("{\"id\":\"usual-1\"}"),
    )]);
    let delivery = respond(&fx.core, &fx.chat, &fx.original, 0, 0, None).unwrap();
    let response = delivery
        .message
        .interactive_response_message
        .as_option()
        .unwrap();
    let body = response.body.as_option().unwrap();
    assert_eq!(body.text.as_deref(), Some("Reorder usual"));
    assert_eq!(
        body.format,
        Some(wa::message::interactive_response_message::body::Format::DEFAULT)
    );
    let native = match response.interactive_response_message.as_ref().unwrap() {
        wa::message::interactive_response_message::InteractiveResponseMessage::NativeFlowResponseMessage(
            native,
        ) => native,
        other => panic!("unexpected native flow response {other:?}"),
    };
    assert_eq!(native.name.as_deref(), Some("usual-1"));
    assert_eq!(native.params_json.as_deref(), Some("{\"id\":\"usual-1\"}"));
    assert_eq!(native.version, Some(3));
    assert_eq!(
        response
            .context_info
            .as_option()
            .and_then(|c| c.stanza_id.as_deref()),
        Some(fx.original.as_str())
    );
}

#[test]
fn responding_to_missing_deleted_or_unsupported_messages_fails_cleanly() {
    let fx = fixture(vec![crate::domain::InteractiveCard {
        header: crate::domain::InteractiveHeader::Text("Unsupported".into()),
        body: None,
        footer: None,
        actions: vec![crate::domain::InteractiveAction::Unsupported {
            label: "Continue on your phone".into(),
        }],
        source: crate::domain::InteractiveSource::NativeFlow { version: 1 },
    }]);
    let _ = fx.events();
    assert!(respond(&fx.core, &fx.chat, &MessageId::new("missing"), 0, 0, None).is_none());
    assert!(respond(&fx.core, &fx.chat, &fx.original, 5, 0, None).is_none());
    assert!(respond(&fx.core, &fx.chat, &fx.original, 0, 0, None).is_none());
    let events = fx.events();
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, BackendEvent::Error { .. }))
            .count(),
        2
    );
    let mut original = fx
        .store
        .get_message(&fx.chat, &fx.original)
        .unwrap()
        .unwrap();
    original.deleted = true;
    fx.store.replace_message(&original).unwrap();
    assert!(respond(&fx.core, &fx.chat, &fx.original, 0, 0, None).is_none());
}

#[tokio::test]
async fn offline_delivery_marks_interactive_response_failed_with_friendly_error() {
    let fx = fixture(vec![quick_action(
        crate::domain::InteractiveSource::Buttons,
        "yes-id",
        "Yes please",
        None,
    )]);
    let delivery = respond(&fx.core, &fx.chat, &fx.original, 0, 0, None).unwrap();
    let sent_id = delivery.id.clone();
    let _ = fx.events();
    deliver(fx.core.clone(), None, delivery).await;
    let stored = fx.store.get_message(&fx.chat, &sent_id).unwrap().unwrap();
    assert_eq!(stored.receipt, ReceiptState::Failed);
    let events = fx.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("offline")
    )));
    assert!(fx.core.get_message(&fx.chat, &sent_id).is_some());
}

#[test]
fn response_row_ids_are_unique_and_do_not_overwrite_original() {
    let fx = fixture(vec![quick_action(
        crate::domain::InteractiveSource::Buttons,
        "yes-id",
        "Yes please",
        None,
    )]);
    let first = respond(&fx.core, &fx.chat, &fx.original, 0, 0, None).unwrap();
    let second = respond(&fx.core, &fx.chat, &fx.original, 0, 0, None).unwrap();
    assert_ne!(first.id, second.id);
    assert!(first.id.as_str().starts_with("3EB0"));
    assert_ne!(first.id, new_message_id());
    let original = fx
        .store
        .get_message(&fx.chat, &fx.original)
        .unwrap()
        .unwrap();
    assert_eq!(
        original.kind,
        MessageKind::Interactive {
            cards: vec![quick_action(
                crate::domain::InteractiveSource::Buttons,
                "yes-id",
                "Yes please",
                None,
            )]
        }
    );
    assert_eq!(fx.store.list_messages(&fx.chat, None, 50).unwrap().len(), 3);
}
