use super::*;
use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};

#[test]
fn favorites_labels_and_lock_events_ingest_into_the_store_and_refresh_ui() {
    use whatsapp_rust::types::events::{
        FavoritesUpdate, LabelAssociationUpdate, LabelEditUpdate, LockChatUpdate,
    };
    let rig = Rig::new();
    let ana = ChatId::new(ANA);
    let bob = ChatId::new(BOB);
    let group = ChatId::new(GROUP);
    for chat in [&ana, &bob, &group] {
        rig.store.upsert_chat(&rig.core.blank_chat(chat)).unwrap();
    }
    let ts = whatsapp_rust::time::from_secs_or_now(1_700_000_000);

    let mut favorites = wa::sync_action_value::FavoritesAction::default();
    for raw in [ANA, GROUP, "not a jid"] {
        let mut entry = wa::sync_action_value::favorites_action::Favorite::default();
        entry.id = Some(raw.to_owned());
        favorites.favorites.push(entry);
    }
    rig.events();
    ingest::handle(
        &rig.core,
        &Event::FavoritesUpdate(
            FavoritesUpdate::builder()
                .timestamp(ts)
                .action(Box::new(favorites))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(rig.chat(ANA).favorite);
    assert!(rig.chat(GROUP).favorite);
    assert!(!rig.chat(BOB).favorite);
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(chat) if chat.id == ana && chat.favorite
    )));

    ingest::handle(
        &rig.core,
        &Event::FavoritesUpdate(
            FavoritesUpdate::builder()
                .timestamp(ts)
                .action(Box::new(wa::sync_action_value::FavoritesAction::default()))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(!rig.chat(ANA).favorite);
    assert!(!rig.chat(GROUP).favorite);

    let mut action = wa::sync_action_value::LabelEditAction::default();
    action.name = Some("Work".into());
    action.color = Some(3);
    action.order_index = Some(1);
    action.deleted = Some(false);
    action.r#type = Some(wa::sync_action_value::label_edit_action::ListType::CUSTOM);
    rig.events();
    ingest::handle(
        &rig.core,
        &Event::LabelEditUpdate(
            LabelEditUpdate::builder()
                .label_id("work".into())
                .timestamp(ts)
                .action(Box::new(action))
                .from_full_sync(false)
                .build(),
        ),
    );
    let labels = rig.store.list_labels().unwrap();
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].id, "work");
    assert_eq!(labels[0].name, "Work");
    assert_eq!(labels[0].color, 3);
    assert_eq!(labels[0].order_index, 1);
    assert!(matches!(
        rig.events().as_slice(),
        [BackendEvent::LabelsLoaded(labels)] if labels.len() == 1
    ));

    let mut legacy = wa::sync_action_value::LabelEditAction::default();
    legacy.name = Some("Legacy".into());
    ingest::handle(
        &rig.core,
        &Event::LabelEditUpdate(
            LabelEditUpdate::builder()
                .label_id("legacy".into())
                .timestamp(ts)
                .action(Box::new(legacy))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert_eq!(rig.store.list_labels().unwrap().len(), 2);

    let mut predefined = wa::sync_action_value::LabelEditAction::default();
    predefined.name = Some("Unread".into());
    predefined.predefined_id = Some(1);
    predefined.r#type = Some(wa::sync_action_value::label_edit_action::ListType::UNREAD);
    ingest::handle(
        &rig.core,
        &Event::LabelEditUpdate(
            LabelEditUpdate::builder()
                .label_id("1".into())
                .timestamp(ts)
                .action(Box::new(predefined))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert_eq!(rig.store.list_labels().unwrap().len(), 2);

    let mut association = wa::sync_action_value::LabelAssociationAction::default();
    association.labeled = Some(true);
    rig.events();
    ingest::handle(
        &rig.core,
        &Event::LabelAssociationUpdate(
            LabelAssociationUpdate::builder()
                .label_id("work".into())
                .chat_jid(jid::parse(ANA).unwrap())
                .timestamp(ts)
                .action(Box::new(association.clone()))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert_eq!(rig.chat(ANA).label_ids, vec!["work".to_owned()]);
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(chat) if chat.id == ana && chat.label_ids == ["work"]
    )));

    rig.core.learn(
        jid::parse(BOB).as_ref().unwrap(),
        jid::parse("888888@lid").as_ref().unwrap(),
    );
    ingest::handle(
        &rig.core,
        &Event::LabelAssociationUpdate(
            LabelAssociationUpdate::builder()
                .label_id("work".into())
                .chat_jid(jid::parse("888888@lid").unwrap())
                .timestamp(ts)
                .action(Box::new(association.clone()))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert_eq!(rig.chat(BOB).label_ids, vec!["work".to_owned()]);

    association.labeled = Some(false);
    ingest::handle(
        &rig.core,
        &Event::LabelAssociationUpdate(
            LabelAssociationUpdate::builder()
                .label_id("work".into())
                .chat_jid(jid::parse(ANA).unwrap())
                .timestamp(ts)
                .action(Box::new(association))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(rig.chat(ANA).label_ids.is_empty());

    let mut lock = wa::sync_action_value::LockChatAction::default();
    lock.locked = Some(true);
    rig.events();
    ingest::handle(
        &rig.core,
        &Event::LockChatUpdate(
            LockChatUpdate::builder()
                .jid(jid::parse(ANA).unwrap())
                .timestamp(ts)
                .action(Box::new(lock.clone()))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(rig.chat(ANA).locked);
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(chat) if chat.id == ana && chat.locked
    )));
    lock.locked = Some(false);
    ingest::handle(
        &rig.core,
        &Event::LockChatUpdate(
            LockChatUpdate::builder()
                .jid(jid::parse(ANA).unwrap())
                .timestamp(ts)
                .action(Box::new(lock))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(!rig.chat(ANA).locked);

    let mut deleted = wa::sync_action_value::LabelEditAction::default();
    deleted.deleted = Some(true);
    rig.events();
    ingest::handle(
        &rig.core,
        &Event::LabelEditUpdate(
            LabelEditUpdate::builder()
                .label_id("work".into())
                .timestamp(ts)
                .action(Box::new(deleted))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(
        rig.store
            .list_labels()
            .unwrap()
            .iter()
            .all(|l| l.id != "work")
    );
    assert!(rig.chat(BOB).label_ids.is_empty());
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(chat) if chat.id == bob && chat.label_ids.is_empty()
    )));
}
