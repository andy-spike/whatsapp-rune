use super::*;
use crate::whatsapp::test_support::*;
use crate::whatsapp::{actions, ingest};
use whatsapp_rust::{BusinessHourMode, BusinessProfile, DayOfWeek};

#[test]
fn quick_reply_sync_events_upsert_update_and_delete() {
    let rig = Rig::new();
    let ts = whatsapp_rust::time::from_secs_or_now(1_700_000_000);
    let mut action = wa::sync_action_value::QuickReplyAction::default();
    action.shortcut = Some("greet".into());
    action.message = Some("Hi there".into());
    action.keywords = vec!["hello".into()];
    action.count = Some(2);
    action.deleted = Some(false);
    rig.events();
    ingest::handle(
        &rig.core,
        &Event::QuickReplyUpdate(
            whatsapp_rust::types::events::QuickReplyUpdate::builder()
                .id("qr-1".into())
                .timestamp(ts)
                .action(Box::new(action))
                .from_full_sync(false)
                .build(),
        ),
    );
    let replies = rig.store.list_quick_replies().unwrap();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].id, "qr-1");
    assert_eq!(replies[0].shortcut, "greet");
    assert_eq!(replies[0].message, "Hi there");
    assert_eq!(replies[0].keywords, vec!["hello".to_string()]);
    assert_eq!(replies[0].count, 2);
    assert!(matches!(
        rig.events().as_slice(),
        [BackendEvent::QuickRepliesLoaded(items)] if items == &replies
    ));

    let mut updated = wa::sync_action_value::QuickReplyAction::default();
    updated.shortcut = Some("greet".into());
    updated.message = Some("Hello again".into());
    updated.count = Some(5);
    updated.deleted = Some(false);
    ingest::handle(
        &rig.core,
        &Event::QuickReplyUpdate(
            whatsapp_rust::types::events::QuickReplyUpdate::builder()
                .id("qr-1".into())
                .timestamp(ts)
                .action(Box::new(updated))
                .from_full_sync(false)
                .build(),
        ),
    );
    let replies = rig.store.list_quick_replies().unwrap();
    assert_eq!(replies[0].message, "Hello again");
    assert_eq!(replies[0].count, 5);

    let mut malformed = wa::sync_action_value::QuickReplyAction::default();
    malformed.shortcut = Some("".into());
    malformed.message = Some("Missing shortcut".into());
    malformed.deleted = Some(false);
    rig.events();
    ingest::handle(
        &rig.core,
        &Event::QuickReplyUpdate(
            whatsapp_rust::types::events::QuickReplyUpdate::builder()
                .id("qr-bad".into())
                .timestamp(ts)
                .action(Box::new(malformed))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert_eq!(rig.store.list_quick_replies().unwrap().len(), 1);
    assert!(rig.events().is_empty());

    let mut deleted = wa::sync_action_value::QuickReplyAction::default();
    deleted.deleted = Some(true);
    ingest::handle(
        &rig.core,
        &Event::QuickReplyUpdate(
            whatsapp_rust::types::events::QuickReplyUpdate::builder()
                .id("qr-1".into())
                .timestamp(ts)
                .action(Box::new(deleted))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(rig.store.list_quick_replies().unwrap().is_empty());
    assert!(matches!(
        rig.events().as_slice(),
        [BackendEvent::QuickRepliesLoaded(items)] if items.is_empty()
    ));
}

#[tokio::test]
async fn save_quick_reply_validates_and_reports_offline_without_persisting() {
    let rig = Rig::new();
    for (shortcut, message) in [
        ("", "Hi there"),
        ("with space", "Hi there"),
        ("greet", "   "),
    ] {
        rig.events();
        actions::save_quick_reply(
            rig.core.clone(),
            None,
            None,
            shortcut.into(),
            message.into(),
        )
        .await;
        let events = rig.events();
        assert!(
            events
                .iter()
                .any(|event| matches!(event, BackendEvent::Error { .. }))
        );
        assert!(!events.iter().any(|event| matches!(event, BackendEvent::Error { message, .. } if message.contains("offline"))));
        assert!(rig.store.list_quick_replies().unwrap().is_empty());
    }
    rig.events();
    actions::save_quick_reply(
        rig.core.clone(),
        None,
        None,
        " /greet ".into(),
        "Hi there".into(),
    )
    .await;
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("offline")
    )));
    assert!(rig.store.list_quick_replies().unwrap().is_empty());

    rig.store
        .upsert_quick_reply(&QuickReply {
            id: "existing".into(),
            shortcut: "greet".into(),
            message: "Hi".into(),
            keywords: Vec::new(),
            count: 0,
        })
        .unwrap();
    rig.events();
    actions::save_quick_reply(
        rig.core.clone(),
        None,
        None,
        "GREET".into(),
        "Another".into(),
    )
    .await;
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("already in use")
    )));
    assert_eq!(rig.store.list_quick_replies().unwrap().len(), 1);
}

#[tokio::test]
async fn delete_quick_reply_offline_keeps_saved_reply_and_reports_error() {
    let rig = Rig::new();
    rig.store
        .upsert_quick_reply(&QuickReply {
            id: "qr-1".into(),
            shortcut: "greet".into(),
            message: "Hi".into(),
            keywords: Vec::new(),
            count: 0,
        })
        .unwrap();
    rig.events();
    actions::delete_quick_reply(rig.core.clone(), None, "qr-1".into()).await;
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("offline")
    )));
    assert_eq!(rig.store.list_quick_replies().unwrap().len(), 1);
    actions::delete_quick_reply(rig.core.clone(), None, "  ".into()).await;
    assert_eq!(rig.store.list_quick_replies().unwrap().len(), 1);
}

#[test]
fn business_profile_conversion_trims_fields_and_maps_hours() {
    let mut wire = BusinessProfile::default();
    wire.description = "  Small batch roastery  ".into();
    wire.email = Some("  hello@acme-coffee.example  ".into());
    wire.website = vec!["  https://acme-coffee.example  ".into(), "   ".into()];
    wire.address = Some("  12 Main Street  ".into());
    wire.business_hours.timezone = Some("  America/New_York  ".into());
    wire.business_hours.business_config = Some(vec![
        whatsapp_rust::BusinessHoursConfig::with_hours(
            DayOfWeek::Monday,
            BusinessHourMode::SpecificHours,
            9 * 60,
            17 * 60,
        ),
        whatsapp_rust::BusinessHoursConfig::new(DayOfWeek::Sunday, BusinessHourMode::Open24H),
        whatsapp_rust::BusinessHoursConfig::new(
            DayOfWeek::Saturday,
            BusinessHourMode::AppointmentOnly,
        ),
    ]);
    let profile = actions::convert_business_profile(&wire);
    assert_eq!(profile.description, "Small batch roastery");
    assert_eq!(profile.email.as_deref(), Some("hello@acme-coffee.example"));
    assert_eq!(
        profile.website,
        vec!["https://acme-coffee.example".to_string()]
    );
    assert_eq!(profile.address.as_deref(), Some("12 Main Street"));
    assert_eq!(profile.timezone.as_deref(), Some("America/New_York"));
    assert_eq!(profile.hours.len(), 3);
    assert_eq!(profile.hours[0].day, "Monday");
    assert_eq!(
        profile.hours[0].kind,
        crate::domain::BusinessHoursKind::Specific {
            open_minutes: 540,
            close_minutes: 1020,
        }
    );
    assert_eq!(
        profile.hours[1].kind,
        crate::domain::BusinessHoursKind::Open24Hours
    );
    assert_eq!(
        profile.hours[2].kind,
        crate::domain::BusinessHoursKind::AppointmentOnly
    );
    assert!(!profile.is_empty());
    let empty = actions::convert_business_profile(&BusinessProfile::default());
    assert!(empty.is_empty());
    let mut blank_text = BusinessProfile::default();
    blank_text.description = "   ".into();
    blank_text.email = Some("  ".into());
    blank_text.address = Some(" ".into());
    assert!(actions::convert_business_profile(&blank_text).is_empty());
}

#[tokio::test]
async fn fetch_business_profile_offline_and_missing_emit_empty_result() {
    let rig = Rig::new();
    let user = UserId::new(ANA);
    rig.events();
    actions::fetch_business_profile(rig.core.clone(), None, user.clone()).await;
    assert!(matches!(
        rig.events().as_slice(),
        [BackendEvent::BusinessProfileLoaded { user: loaded, profile: None }] if loaded == &user
    ));
    rig.events();
    actions::fetch_business_profile(rig.core.clone(), None, UserId::new("not an address")).await;
    assert!(matches!(
        rig.events().as_slice(),
        [BackendEvent::BusinessProfileLoaded { profile: None, .. }]
    ));
}

#[tokio::test]
async fn load_order_details_reports_offline_and_invalid_messages() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    rig.receive(
        dm("ORD-1"),
        order_test_message("order-1001", Some("token-abc")),
    );
    rig.receive(dm("TXT-1"), wa::Message::text("hello"));
    rig.receive(dm("ORD-2"), order_test_message("order-1002", None));
    let _ = rig.events();

    actions::load_order_details(
        rig.core.clone(),
        None,
        chat.clone(),
        MessageId::new("ORD-1"),
    )
    .await;
    let events = rig.events();
    assert!(matches!(
        events.as_slice(),
        [BackendEvent::OrderDetailsLoaded { chat: c, message_id, result: Err(message) }]
            if c == &chat && message_id == &MessageId::new("ORD-1") && message.contains("offline")
    ));

    actions::load_order_details(
        rig.core.clone(),
        None,
        chat.clone(),
        MessageId::new("TXT-1"),
    )
    .await;
    assert!(matches!(
        rig.events().as_slice(),
        [BackendEvent::OrderDetailsLoaded { result: Err(message), .. }] if message.contains("not an order")
    ));

    actions::load_order_details(
        rig.core.clone(),
        None,
        chat.clone(),
        MessageId::new("missing"),
    )
    .await;
    assert!(matches!(
        rig.events().as_slice(),
        [BackendEvent::OrderDetailsLoaded { result: Err(message), .. }] if message.contains("no longer available")
    ));

    actions::load_order_details(
        rig.core.clone(),
        None,
        chat.clone(),
        MessageId::new("ORD-2"),
    )
    .await;
    assert!(matches!(
        rig.events().as_slice(),
        [BackendEvent::OrderDetailsLoaded { result: Err(message), .. }] if message.contains("aren't available")
    ));
}

fn order_test_message(order_id: &str, token: Option<&str>) -> wa::Message {
    let mut order = wa::message::OrderMessage::default();
    order.order_id = Some(order_id.into());
    order.token = token.map(str::to_owned);
    order.item_count = Some(2);
    order.total_amount1000 = Some(2_500);
    order.total_currency_code = Some("USD".into());
    let mut message = wa::Message::default();
    message.order_message = MessageField::some(order);
    message
}
