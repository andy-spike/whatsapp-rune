use super::*;
use crate::whatsapp::test_support::*;
use crate::whatsapp::{actions, ingest, jid};

#[test]
fn contact_removed_and_number_changed_update_and_merge_chats() {
    use whatsapp_rust::types::events::{ContactNumberChanged, ContactRemoved};
    use whatsapp_rust::wacore::time::Timestamp;

    let rig = Rig::new();
    rig.core
        .update_contact(ANA, Some("Ana Saved"), Some("AnaPush"));
    let mut chat = rig.core.blank_chat(&ChatId::new(ANA));
    chat.title = "Ana Saved".into();
    rig.core.store.upsert_chat(&chat).unwrap();

    ingest::handle(
        &rig.core,
        &Event::ContactRemoved(
            ContactRemoved::builder()
                .jid(jid::parse(ANA).unwrap())
                .timestamp(Timestamp::from_secs(4_000).unwrap())
                .from_full_sync(false)
                .build(),
        ),
    );
    assert_eq!(rig.core.contact(ANA).and_then(|c| c.name), None);
    assert_eq!(rig.chat(ANA).title, "AnaPush");

    let new_pn = "573009999999@s.whatsapp.net";
    ingest::handle(
        &rig.core,
        &Event::ContactNumberChanged(
            ContactNumberChanged::builder()
                .old_jid(jid::parse(ANA).unwrap())
                .new_jid(jid::parse(new_pn).unwrap())
                .timestamp(Timestamp::from_secs(4_100).unwrap())
                .build(),
        ),
    );
    assert_eq!(
        rig.core.resolve_merged(&ChatId::new(ANA)),
        ChatId::new(new_pn)
    );
    assert!(rig.core.get_chat(&ChatId::new(new_pn)).is_some());
}

#[test]
fn unarchive_chats_setting_update_inverts_keep_chats_archived_and_persists() {
    use whatsapp_rust::types::events::UnarchiveChatsSettingUpdate;
    let rig = Rig::new();
    for unarchive in [true, false] {
        let mut action = wa::sync_action_value::UnarchiveChatsSetting::default();
        action.unarchive_chats = Some(unarchive);
        let update = UnarchiveChatsSettingUpdate::builder()
            .unarchive_chats(unarchive)
            .timestamp(whatsapp_rust::Timestamp::from_secs(1_700_000_000).unwrap())
            .action(Box::new(action))
            .from_full_sync(false)
            .build();
        ingest::handle(&rig.core, &Event::UnarchiveChatsSettingUpdate(update));
        assert_eq!(rig.core.settings().keep_chats_archived, !unarchive);
        assert_eq!(
            rig.store.load_settings().unwrap().keep_chats_archived,
            !unarchive
        );
        assert!(rig.events().iter().any(|event| matches!(
            event,
            BackendEvent::SettingsLoaded(settings)
                if settings.keep_chats_archived == !unarchive
        )));
    }
}

#[test]
fn contacts_and_starred_loads_return_sorted_and_scoped_results() {
    let rig = Rig::new();
    let zoe = ContactInfo {
        id: UserId::new(ANA),
        name: Some("Zoe".into()),
        push_name: None,
        phone: Some("15550001111".into()),
        about: None,
        avatar_path: None,
    username: None,
    };
    let ana = ContactInfo {
        id: UserId::new(BOB),
        name: Some("Ana".into()),
        push_name: None,
        phone: Some("15550002222".into()),
        about: None,
        avatar_path: None,
    username: None,
    };
    rig.store.upsert_contact(&zoe).unwrap();
    rig.store.upsert_contact(&ana).unwrap();
    actions::load_contacts(&rig.core);
    let events = rig.events();
    let contacts = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::ContactsLoaded(contacts) => Some(contacts.clone()),
            _ => None,
        })
        .expect("contacts event");
    assert_eq!(
        contacts
            .iter()
            .map(|c| c.display_name())
            .collect::<Vec<_>>(),
        ["Ana", "Zoe"]
    );

    let make = |id: &str, chat: &str, ts: i64, starred: bool| MessageItem {
        id: MessageId::new(id),
        chat_id: ChatId::new(chat),
        sender_id: UserId::new(chat),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: ts,
        seq: 0,
        kind: MessageKind::Text(id.into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Delivered,
        edited: false,
        deleted: false,
        starred,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    };
    let mut deleted = make("deleted", ANA, 90, true);
    deleted.deleted = true;
    rig.store
        .upsert_messages(&[
            make("old", ANA, 10, true),
            make("other", BOB, 20, true),
            make("new", ANA, 30, true),
            make("plain", ANA, 40, false),
            deleted,
        ])
        .unwrap();
    actions::load_starred(&rig.core, None, 10);
    let events = rig.events();
    let all = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::StarredMessagesLoaded {
                chat: None,
                messages,
            } => Some(messages.clone()),
            _ => None,
        })
        .expect("global starred event");
    assert_eq!(
        all.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["new", "other", "old"]
    );
    actions::load_starred(&rig.core, Some(ChatId::new(ANA)), 10);
    let events = rig.events();
    let scoped = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::StarredMessagesLoaded {
                chat: Some(chat),
                messages,
            } if chat.as_str() == ANA => Some(messages.clone()),
            _ => None,
        })
        .expect("chat starred event");
    assert_eq!(
        scoped.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["new", "old"]
    );
}

#[tokio::test]
async fn save_and_remove_contact_update_local_contact_and_chat() {
    let rig = Rig::new();
    actions::save_contact(
        rig.core.clone(),
        None,
        UserId::new(ANA),
        "Ana Saved".into(),
        "Ana".into(),
    )
    .await;
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ContactInfoLoaded(info)
            if info.id.as_str() == ANA && info.name.as_deref() == Some("Ana Saved")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(chat)
            if chat.id.as_str() == ANA && chat.title == "Ana Saved"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("offline")
    )));
    assert_eq!(
        rig.store
            .get_contact(&UserId::new(ANA))
            .unwrap()
            .unwrap()
            .name
            .as_deref(),
        Some("Ana Saved")
    );
    assert_eq!(rig.chat(ANA).title, "Ana Saved");

    let lid = "123456789@lid";
    rig.core
        .learn(&jid::parse(ANA).unwrap(), &jid::parse(lid).unwrap());
    actions::save_contact(
        rig.core.clone(),
        None,
        UserId::new(lid),
        "Ana Via Lid".into(),
        "Ana".into(),
    )
    .await;
    rig.events();
    assert_eq!(
        rig.store
            .get_contact(&UserId::new(ANA))
            .unwrap()
            .unwrap()
            .name
            .as_deref(),
        Some("Ana Via Lid")
    );
    assert!(rig.store.get_contact(&UserId::new(lid)).unwrap().is_none());

    let unknown_lid = UserId::new("999999@lid");
    actions::save_contact(
        rig.core.clone(),
        None,
        unknown_lid.clone(),
        "Nobody".into(),
        "Nobody".into(),
    )
    .await;
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("phone number")
    )));
    assert!(rig.store.get_contact(&unknown_lid).unwrap().is_none());

    actions::remove_contact(rig.core.clone(), None, UserId::new(ANA)).await;
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ContactInfoLoaded(info)
            if info.id.as_str() == ANA && info.name.is_none()
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(chat)
            if chat.id.as_str() == ANA && chat.title == "+15550001111"
    )));
    assert_eq!(rig.chat(ANA).title, "+15550001111");
    assert!(
        rig.store
            .get_contact(&UserId::new(ANA))
            .unwrap()
            .unwrap()
            .name
            .is_none()
    );
}

#[tokio::test]
async fn start_chat_by_phone_validates_number_and_requires_connection() {
    let rig = Rig::new();
    actions::start_chat_by_phone(rig.core.clone(), None, "123".into()).await;
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("country code")
    )));
    actions::start_chat_by_phone(rig.core.clone(), None, "+57 300 123 4567".into()).await;
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("offline")
    )));
    assert!(
        rig.store
            .get_chat(&ChatId::new("573001234567@s.whatsapp.net"))
            .unwrap()
            .is_none()
    );
}
