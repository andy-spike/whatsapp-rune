use crate::whatsapp::test_support::*;
use crate::whatsapp::{actions, ingest, jid, outgoing};
use super::*;

#[tokio::test]
async fn offline_comment_send_reports_clean_error_and_persists_nothing() {
    let rig = Rig::new();
    rig.receive(from("POST1", GROUP, ANA), wa::Message::text("Community post"));
    let _ = rig.events();
    let chat = ChatId::new(GROUP);
    let parent = MessageId::new("POST1");
    actions::send_message_comment(
        rig.core.clone(),
        None,
        chat.clone(),
        parent.clone(),
        "Nice post!".into(),
    )
    .await;
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("Not connected")
    )));
    assert!(rig.core.comments(&chat, &parent).is_empty());
}

#[test]
fn lid_mappings_and_wire_senders_survive_core_restart() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let dir = std::env::temp_dir().join("whatsapp-rune-test-media");
    let lid_str = "888000@lid";
    let pn_str = "15550009999@s.whatsapp.net";
    let lid_jid = jid::parse(lid_str).unwrap();
    let pn_jid = jid::parse(pn_str).unwrap();
    let group = "1203639999@g.us";
    let own = jid::parse("15559999999@s.whatsapp.net").unwrap();
    let stored_msg = {
        let (_app, worker) = bridge::channel(None);
        let core = Core::new(store.clone(), worker.sink(), dir.clone());
        core.set_own(Some(&own), None);
        core.learn(&lid_jid, &pn_jid);
        assert!(core.knows_lid(lid_str));
        assert_eq!(core.canonical(&lid_jid, None), pn_str);

        let source = MessageSource {
            chat: jid::parse(group).unwrap(),
            sender: lid_jid.clone(),
            is_group: true,
            ..MessageSource::default()
        };
        let info = MessageInfo {
            source,
            id: "GM1".into(),
            push_name: "Lid User".into(),
            ..MessageInfo::default()
        };
        let event = batch(wa::Message::text("group hello"), info);
        ingest::handle(&core, &event);
        let stored = core
            .get_message(&ChatId::new(group), &MessageId::new("GM1"))
            .unwrap();
        assert_eq!(stored.sender_id.as_str(), pn_str);
        assert_eq!(core.wire_sender(&stored), lid_str);
        stored
    };

    let (_app, worker) = bridge::channel(None);
    let core = Core::new(store.clone(), worker.sink(), dir);
    assert!(core.knows_lid(lid_str));
    assert_eq!(core.canonical(&lid_jid, None), pn_str);
    assert_eq!(core.wire_sender(&stored_msg), lid_str);
}

#[test]
fn joined_groups_without_messages_appear_once_and_a_backlog_stays_below_real_chats() {
    let rig = Rig::new();
    rig.receive(dm("M1"), wa::Message::text("hi"));
    let community = ChatId::new("1203631111@g.us");
    let existing = ChatId::new(GROUP);
    rig.core
        .add_joined_groups(vec![(existing.clone(), Some("Group".into()))]);
    let added = rig.core.add_joined_groups(vec![
        (community.clone(), Some("Book Club Community".into())),
        (existing.clone(), Some("Renamed".into())),
    ]);
    assert_eq!(added, 1);
    let joined = rig.store.get_chat(&community).unwrap().unwrap();
    assert_eq!(joined.title, "Book Club Community");
    assert!(joined.last_message_ts > 0);
    assert_eq!(
        rig.store.get_chat(&existing).unwrap().unwrap().title,
        "Group"
    );
    assert_eq!(
        rig.core
            .add_joined_groups(vec![(community.clone(), Some("Again".into()))]),
        0
    );

    let backlog: Vec<(ChatId, Option<String>)> = (0..10)
        .map(|n| (ChatId::new(format!("12036300{n}@g.us")), None))
        .collect();
    assert_eq!(rig.core.add_joined_groups(backlog.clone()), 10);
    for (id, _) in backlog {
        assert_eq!(rig.store.get_chat(&id).unwrap().unwrap().last_message_ts, 0);
    }
}

#[test]
fn updates_from_unknown_groups_add_the_chat_unless_we_left() {
    use whatsapp_rust::types::events::GroupUpdate;
    use whatsapp_rust::wacore::stanza::groups::{GroupNotificationAction, GroupParticipantInfo};
    let rig = Rig::new();
    let update = |group: &str, action: GroupNotificationAction| {
        Event::GroupUpdate(
            GroupUpdate::builder()
                .group_jid(jid::parse(group).unwrap())
                .timestamp(whatsapp_rust::Timestamp::from_secs(1_700_000_000).unwrap())
                .is_lid_addressing_mode(false)
                .action(Box::new(action))
                .build(),
        )
    };
    let me = || {
        GroupParticipantInfo::builder()
            .jid(jid::parse("15559999999@s.whatsapp.net").unwrap())
            .build()
    };
    let joined = ChatId::new("1203632222@g.us");
    let added = || {
        update(
            joined.as_str(),
            GroupNotificationAction::add()
                .participants(vec![me()])
                .build(),
        )
    };
    assert_eq!(
        ingest::handle(&rig.core, &added()),
        vec![ingest::Signal::JoinedGroup {
            chat: joined.clone(),
            at: 1_700_000_000
        }]
    );
    let removed = update(
        "1203633333@g.us",
        GroupNotificationAction::remove()
            .participants(vec![me()])
            .build(),
    );
    assert!(ingest::handle(&rig.core, &removed).is_empty());
    assert!(rig.core.add_joined_group(&joined, None, 1_700_000_000));
    assert!(ingest::handle(&rig.core, &added()).is_empty());
    assert_eq!(
        rig.store
            .get_chat(&joined)
            .unwrap()
            .unwrap()
            .last_message_ts,
        1_700_000_000
    );
}

#[test]
fn outgoing_contact_card_builds_vcard_and_saves_locally() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    let delivery = outgoing::contact_card(
        &rig.core,
        &chat,
        "Ada Lovelace".into(),
        "+1 (555) 123-4567".into(),
    )
    .unwrap();
    let contact_message = delivery
        .message
        .contact_message
        .as_option()
        .expect("contact message");
    assert_eq!(contact_message.display_name.as_deref(), Some("Ada Lovelace"));
    assert!(
        contact_message
            .vcard
            .as_deref()
            .is_some_and(|vcard| vcard.contains("VERSION:3.0")
                && vcard.contains("TEL;TYPE=CELL:+15551234567"))
    );
    let stored = rig.stored(ANA, delivery.id.as_str()).unwrap();
    let MessageKind::ContactCard { contacts } = &stored.kind else {
        panic!("contact card");
    };
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].display_name, "Ada Lovelace");
    assert_eq!(contacts[0].phones, vec!["15551234567"]);
}
