use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::core::Core;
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
        seq: 0,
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
        ephemeral_start: 0,
        label_ids: Vec::new(),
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
fn native_flow_quick_reply_sends_template_button_reply() {
    let fx = fixture(vec![crate::domain::InteractiveCard {
        header: crate::domain::InteractiveHeader::Text("Choose".into()),
        body: Some("Pick one".into()),
        footer: None,
        actions: vec![crate::domain::InteractiveAction::QuickReply {
            id: "usual-1".into(),
            label: "Reorder usual".into(),
            params_json: Some("{\"id\":\"usual-1\"}".into()),
            index: None,
        }],
        source: crate::domain::InteractiveSource::NativeFlow { version: 3 },
    }]);
    let delivery = respond(&fx.core, &fx.chat, &fx.original, 0, 0, None).unwrap();
    assert!(!delivery.message.interactive_response_message.is_set());
    let response = delivery
        .message
        .template_button_reply_message
        .as_option()
        .unwrap();
    assert_eq!(response.selected_id.as_deref(), Some("usual-1"));
    assert_eq!(
        response.selected_display_text.as_deref(),
        Some("Reorder usual")
    );
    assert_eq!(response.selected_index, Some(0));
    assert_eq!(response.selected_carousel_card_index, None);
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
    assert_eq!(stored.kind, MessageKind::Text("Reorder usual".into()));
    assert!(stored.reply_to.is_some());
}

#[test]
fn native_flow_carousel_quick_reply_sets_card_and_button_index() {
    let card = |label: &str| crate::domain::InteractiveCard {
        header: crate::domain::InteractiveHeader::Text("Card".into()),
        body: Some("Body".into()),
        footer: None,
        actions: vec![
            crate::domain::InteractiveAction::QuickReply {
                id: "first".into(),
                label: "First".into(),
                params_json: None,
                index: None,
            },
            crate::domain::InteractiveAction::QuickReply {
                id: label.into(),
                label: "Second".into(),
                params_json: None,
                index: None,
            },
        ],
        source: crate::domain::InteractiveSource::NativeFlow { version: 1 },
    };
    let fx = fixture(vec![card("a"), card("b")]);
    let delivery = respond(&fx.core, &fx.chat, &fx.original, 1, 1, None).unwrap();
    let response = delivery
        .message
        .template_button_reply_message
        .as_option()
        .unwrap();
    assert_eq!(response.selected_id.as_deref(), Some("b"));
    assert_eq!(response.selected_index, Some(1));
    assert_eq!(response.selected_carousel_card_index, Some(1));
}

#[test]
fn native_flow_single_select_sends_menu_options_response() {
    let fx = fixture(vec![crate::domain::InteractiveCard {
        header: crate::domain::InteractiveHeader::Text("Menu".into()),
        body: Some("Pick".into()),
        footer: None,
        actions: vec![crate::domain::InteractiveAction::SelectFromList {
            label: "View menu".into(),
            sections: vec![crate::domain::InteractiveListSection {
                title: Some("Drinks".into()),
                rows: vec![
                    crate::domain::InteractiveListRow {
                        id: "oat-latte".into(),
                        title: "Oat latte".into(),
                        description: Some("Oat milk".into()),
                    },
                    crate::domain::InteractiveListRow {
                        id: "water".into(),
                        title: "Water".into(),
                        description: None,
                    },
                ],
            }],
        }],
        source: crate::domain::InteractiveSource::NativeFlow { version: 2 },
    }]);
    let delivery = respond(&fx.core, &fx.chat, &fx.original, 0, 0, Some("oat-latte")).unwrap();
    assert!(!delivery.message.list_response_message.is_set());
    let response = delivery
        .message
        .interactive_response_message
        .as_option()
        .unwrap();
    let body = response.body.as_option().unwrap();
    assert_eq!(body.text.as_deref(), Some("Oat latte"));
    assert_eq!(body.format, None);
    let native = match response.interactive_response_message.as_ref().unwrap() {
        wa::message::interactive_response_message::InteractiveResponseMessage::NativeFlowResponseMessage(
            native,
        ) => native,
        other => panic!("unexpected native flow response {other:?}"),
    };
    assert_eq!(native.name.as_deref(), Some("menu_options"));
    assert_eq!(native.version, None);
    let params: serde_json::Value =
        serde_json::from_str(native.params_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        params,
        serde_json::json!({"id": "oat-latte", "description": "Oat milk"})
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
    assert_eq!(stored.kind, MessageKind::Text("Oat latte".into()));

    let second = respond(&fx.core, &fx.chat, &fx.original, 0, 0, Some("water"));
    assert!(second.is_none());
    fx.core.finish_interactive_response(&delivery.id, true);
    let delivery = respond(&fx.core, &fx.chat, &fx.original, 0, 0, Some("water")).unwrap();
    let native = delivery
        .message
        .interactive_response_message
        .as_option()
        .and_then(|response| response.interactive_response_message.as_ref())
        .and_then(|inner| match inner {
            wa::message::interactive_response_message::InteractiveResponseMessage::NativeFlowResponseMessage(
                native,
            ) => Some(native.as_ref()),
            _ => None,
        })
        .unwrap();
    let params: serde_json::Value =
        serde_json::from_str(native.params_json.as_deref().unwrap()).unwrap();
    assert_eq!(params, serde_json::json!({"id": "water", "description": ""}));
}

#[test]
fn native_flow_single_select_rejects_params_over_abprop_limit() {
    let fx = fixture(vec![crate::domain::InteractiveCard {
        header: crate::domain::InteractiveHeader::Text("Menu".into()),
        body: None,
        footer: None,
        actions: vec![crate::domain::InteractiveAction::SelectFromList {
            label: "View menu".into(),
            sections: vec![crate::domain::InteractiveListSection {
                title: None,
                rows: vec![crate::domain::InteractiveListRow {
                    id: "huge".into(),
                    title: "Huge".into(),
                    description: Some("x".repeat(262_144)),
                }],
            }],
        }],
        source: crate::domain::InteractiveSource::NativeFlow { version: 1 },
    }]);
    let _ = fx.events();
    assert!(respond(&fx.core, &fx.chat, &fx.original, 0, 0, Some("huge")).is_none());
    let events = fx.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("too large")
    )));
    assert_eq!(fx.store.list_messages(&fx.chat, None, 50).unwrap().len(), 1);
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
async fn offline_delivery_queues_interactive_response_as_pending() {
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
    assert_eq!(stored.receipt, ReceiptState::Pending);
    assert!(fx.store.has_queued_offline_send(&fx.chat, &sent_id).unwrap());
    let events = fx.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: false } if message.contains("queued")
    )));
    assert!(fx.core.get_message(&fx.chat, &sent_id).is_some());
    let retry = respond(&fx.core, &fx.chat, &fx.original, 0, 0, None).unwrap();
    assert_ne!(retry.id, sent_id);
}

#[test]
fn response_row_ids_are_unique_and_do_not_overwrite_original() {
    let fx = fixture(vec![crate::domain::InteractiveCard {
        header: crate::domain::InteractiveHeader::Text("Menu".into()),
        body: None,
        footer: None,
        actions: vec![crate::domain::InteractiveAction::SelectFromList {
            label: "View menu".into(),
            sections: vec![crate::domain::InteractiveListSection {
                title: None,
                rows: vec![crate::domain::InteractiveListRow {
                    id: "row-1".into(),
                    title: "Row one".into(),
                    description: None,
                }],
            }],
        }],
        source: crate::domain::InteractiveSource::List,
    }]);
    let first = respond(&fx.core, &fx.chat, &fx.original, 0, 0, Some("row-1")).unwrap();
    fx.core.finish_interactive_response(&first.id, true);
    let second = respond(&fx.core, &fx.chat, &fx.original, 0, 0, Some("row-1")).unwrap();
    assert_ne!(first.id, second.id);
    assert!(first.id.as_str().starts_with("3EB0"));
    let original = fx.store.get_message(&fx.chat, &fx.original).unwrap().unwrap();
    assert!(matches!(original.kind, MessageKind::Interactive { .. }));
    assert_eq!(fx.store.list_messages(&fx.chat, None, 50).unwrap().len(), 3);
}

#[test]
fn quick_reply_duplicate_is_blocked_then_retry_after_failure_and_answered_after_success() {
    let fx = fixture(vec![quick_action(
        crate::domain::InteractiveSource::Buttons,
        "yes-id",
        "Yes please",
        None,
    )]);
    let first = respond(&fx.core, &fx.chat, &fx.original, 0, 0, None).unwrap();
    assert!(respond(&fx.core, &fx.chat, &fx.original, 0, 0, None).is_none());
    let events = fx.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("finish sending")
    )));
    fx.core.finish_interactive_response(&first.id, false);
    let retry = respond(&fx.core, &fx.chat, &fx.original, 0, 0, None).unwrap();
    assert_ne!(retry.id, first.id);
    fx.core.finish_interactive_response(&retry.id, true);
    assert!(respond(&fx.core, &fx.chat, &fx.original, 0, 0, None).is_none());
    let events = fx.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("already answered")
    )));
    assert_eq!(fx.store.list_messages(&fx.chat, None, 50).unwrap().len(), 3);
}

#[test]
fn legacy_list_selection_is_blocked_while_sending_and_allowed_again_after_success() {
    let fx = fixture(vec![crate::domain::InteractiveCard {
        header: crate::domain::InteractiveHeader::Text("Menu".into()),
        body: None,
        footer: None,
        actions: vec![crate::domain::InteractiveAction::SelectFromList {
            label: "View menu".into(),
            sections: vec![crate::domain::InteractiveListSection {
                title: None,
                rows: vec![crate::domain::InteractiveListRow {
                    id: "row-1".into(),
                    title: "Row one".into(),
                    description: None,
                }],
            }],
        }],
        source: crate::domain::InteractiveSource::List,
    }]);
    let first = respond(&fx.core, &fx.chat, &fx.original, 0, 0, Some("row-1")).unwrap();
    assert!(respond(&fx.core, &fx.chat, &fx.original, 0, 0, Some("row-1")).is_none());
    fx.core.finish_interactive_response(&first.id, false);
    let second = respond(&fx.core, &fx.chat, &fx.original, 0, 0, Some("row-1")).unwrap();
    fx.core.finish_interactive_response(&second.id, true);
    let third = respond(&fx.core, &fx.chat, &fx.original, 0, 0, Some("row-1")).unwrap();
    assert_ne!(second.id, third.id);
    assert_eq!(fx.store.list_messages(&fx.chat, None, 50).unwrap().len(), 4);
}

#[test]
fn forward_blocks_view_once_and_sanitizes_cloned_kind() {
    let fx = fixture(Vec::new());
    let dest = ChatId::new("15550009999@s.whatsapp.net");
    fx.store.upsert_chat(&fx.core.blank_chat(&dest)).unwrap();
    let raw = wa::Message::text("secret").encode_to_vec();

    let mut vo = fx.store.get_message(&fx.chat, &fx.original).unwrap().unwrap();
    vo.id = MessageId::new("VO-1");
    vo.view_once = true;
    vo.kind = MessageKind::Text("secret".into());
    fx.store.upsert_message(&vo).unwrap();
    fx.store.set_raw_message(&fx.chat, &vo.id, &raw).unwrap();
    let _ = fx.events();
    assert!(forward(&fx.core, &fx.chat, &[vo.id.clone()], std::slice::from_ref(&dest)).is_empty());
    assert!(fx.events().iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. }
            if message == "View-once messages cannot be forwarded"
    )));

    let mut poll = vo.clone();
    poll.id = MessageId::new("POLL-FWD");
    poll.view_once = false;
    poll.kind = MessageKind::Poll {
        question: "Pick".into(),
        options: vec![crate::domain::PollOption { name: "A".into() }],
        selectable_count: 1,
        is_quiz: false,
        correct_option: None,
        votes: vec![crate::domain::PollVote {
            voter_id: UserId::new("15550001234@s.whatsapp.net"),
            voter_name: Some("Ana".into()),
            selected: vec!["A".into()],
            timestamp: 10,
        }],
    };
    fx.store.upsert_message(&poll).unwrap();
    fx.store.set_raw_message(&fx.chat, &poll.id, &raw).unwrap();

    let mut evt = poll.clone();
    evt.id = MessageId::new("EVT-FWD");
    evt.kind = MessageKind::Event {
        name: "Meet".into(),
        description: None,
        start_time: 100,
        end_time: None,
        location_name: None,
        location_address: None,
        join_link: None,
        canceled: false,
        extra_guests_allowed: false,
        responses: vec![crate::domain::EventRsvp {
            user_id: UserId::new("15550001234@s.whatsapp.net"),
            user_name: Some("Ana".into()),
            status: crate::domain::EventRsvpStatus::Going,
            extra_guests: 0,
            timestamp: 10,
        }],
    };
    fx.store.upsert_message(&evt).unwrap();
    fx.store.set_raw_message(&fx.chat, &evt.id, &raw).unwrap();

    let mut img_local = poll.clone();
    img_local.id = MessageId::new("IMG-LOCAL");
    img_local.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            local_path: Some(PathBuf::from("/tmp/img.jpg")),
            status: MediaStatus::Failed("boom".into()),
            ..MediaMeta::default()
        },
        caption: None,
    };
    fx.store.upsert_message(&img_local).unwrap();
    fx.store.set_raw_message(&fx.chat, &img_local.id, &raw).unwrap();

    let mut img_remote = poll;
    img_remote.id = MessageId::new("IMG-REMOTE");
    img_remote.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            local_path: None,
            status: MediaStatus::Downloading(0.5),
            ..MediaMeta::default()
        },
        caption: None,
    };
    fx.store.upsert_message(&img_remote).unwrap();
    fx.store.set_raw_message(&fx.chat, &img_remote.id, &raw).unwrap();

    let deliveries = forward(
        &fx.core,
        &fx.chat,
        &[
            MessageId::new("POLL-FWD"),
            MessageId::new("EVT-FWD"),
            MessageId::new("IMG-LOCAL"),
            MessageId::new("IMG-REMOTE"),
        ],
        std::slice::from_ref(&dest),
    );
    assert_eq!(deliveries.len(), 4);
    match fx.store.get_message(&dest, &deliveries[0].id).unwrap().unwrap().kind {
        MessageKind::Poll { votes, .. } => assert!(votes.is_empty()),
        other => panic!("expected poll, got {other:?}"),
    }
    match fx.store.get_message(&dest, &deliveries[1].id).unwrap().unwrap().kind {
        MessageKind::Event { responses, .. } => assert!(responses.is_empty()),
        other => panic!("expected event, got {other:?}"),
    }
    match fx.store.get_message(&dest, &deliveries[2].id).unwrap().unwrap().kind {
        MessageKind::Image { media, .. } => assert_eq!(media.status, MediaStatus::Ready),
        other => panic!("expected image, got {other:?}"),
    }
    match fx.store.get_message(&dest, &deliveries[3].id).unwrap().unwrap().kind {
        MessageKind::Image { media, .. } => assert_eq!(media.status, MediaStatus::NotDownloaded),
        other => panic!("expected image, got {other:?}"),
    }
}

#[test]
fn upload_memory_permits_round_up_and_clamp() {
    assert_eq!(upload_memory_permits_for(0), 1);
    assert_eq!(upload_memory_permits_for(1), 1);
    assert_eq!(upload_memory_permits_for(1_048_576), 1);
    assert_eq!(upload_memory_permits_for(1_048_577), 2);
    assert_eq!(upload_memory_permits_for(512 * 1_048_576), 512);
    assert_eq!(upload_memory_permits_for(1024 * 1_048_576), 512);
}

#[test]
fn forward_poll_and_event_generate_distinct_message_secrets_per_destination() {
    let fx = fixture(Vec::new());
    let dest_a = ChatId::new("15550008888@s.whatsapp.net");
    let dest_b = ChatId::new("15550009999@s.whatsapp.net");
    fx.store.upsert_chat(&fx.core.blank_chat(&dest_a)).unwrap();
    fx.store.upsert_chat(&fx.core.blank_chat(&dest_b)).unwrap();
    let raw = wa::Message::text("orig").encode_to_vec();
    let mut poll = fx.store.get_message(&fx.chat, &fx.original).unwrap().unwrap();
    poll.id = MessageId::new("POLL-SEC");
    poll.kind = MessageKind::Poll {
        question: "Q".into(),
        options: vec![crate::domain::PollOption { name: "A".into() }],
        selectable_count: 1, is_quiz: false, correct_option: None, votes: Vec::new(),
    };
    let mut evt = poll.clone();
    evt.id = MessageId::new("EVT-SEC");
    evt.kind = MessageKind::Event {
        name: "E".into(), description: None, start_time: 100, end_time: None,
        location_name: None, location_address: None, join_link: None,
        canceled: false, extra_guests_allowed: false, responses: Vec::new(),
    };
    for m in [&poll, &evt] {
        fx.store.upsert_message(m).unwrap();
        fx.store.set_raw_message(&fx.chat, &m.id, &raw).unwrap();
    }
    let out = forward(&fx.core, &fx.chat, &[poll.id, evt.id], &[dest_a, dest_b]);
    assert_eq!(out.len(), 4);
    let mut secrets = std::collections::HashSet::new();
    for d in &out {
        let wire = d.message.message_context_info.as_option().and_then(|c| c.message_secret.as_deref()).unwrap();
        let saved = fx.store.get_message_secret(&d.chat, &d.id).unwrap().unwrap();
        assert_eq!(wire.len(), 32);
        assert_eq!(saved.as_slice(), wire);
        assert!(secrets.insert(saved));
    }
}
