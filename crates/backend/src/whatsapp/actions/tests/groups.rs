use super::*;
use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};

#[test]
fn group_settings_and_participant_notifications_update_cached_metadata() {
    use whatsapp_rust::types::events::GroupUpdate;
    use whatsapp_rust::wacore::stanza::groups::{GroupNotificationAction, GroupParticipantInfo};
    let rig = Rig::new();
    let chat = ChatId::new(GROUP);
    let admin = GroupParticipant {
        id: UserId::new(ANA),
        name: Some("Ana".into()),
        is_admin: true,
        is_super_admin: false,
        wire: Some(ANA.into()),
        label: None,
    };
    let bob = GroupParticipant {
        id: UserId::new(BOB),
        name: None,
        is_admin: false,
        is_super_admin: false,
        wire: None,
        label: None,
    };
    rig.store.upsert_chat(&rig.core.blank_chat(&chat)).unwrap();
    rig.store
        .upsert_group(&GroupInfo {
            id: chat.clone(),
            subject: "G".into(),
            description: None,
            owner: Some(UserId::new(ANA)),
            created_at: None,
            participants: vec![admin, bob],
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
            member_link_mode_all: false,
            member_share_history_all: false,
            allow_admin_reports: false,
            limit_sharing: false,
            has_group_history: false,
            participant_label_enabled: false,
            join_request_pending: false,
        })
        .unwrap();
    let update = |action: GroupNotificationAction| {
        Event::GroupUpdate(
            GroupUpdate::builder()
                .group_jid(jid::parse(GROUP).unwrap())
                .timestamp(whatsapp_rust::Timestamp::from_secs(1_700_000_000).unwrap())
                .is_lid_addressing_mode(false)
                .action(Box::new(action))
                .build(),
        )
    };
    let group = || rig.store.get_group(&chat).unwrap().unwrap();
    let last_loaded = |rig: &Rig| {
        rig.events()
            .into_iter()
            .rev()
            .find_map(|event| match event {
                BackendEvent::GroupInfoLoaded(group) => Some(group),
                _ => None,
            })
    };

    ingest::handle(
        &rig.core,
        &update(GroupNotificationAction::locked().build()),
    );
    assert!(group().locked);
    let loaded = last_loaded(&rig).expect("locked update emitted");
    assert!(loaded.locked);

    ingest::handle(&rig.core, &update(GroupNotificationAction::Unlocked));
    assert!(!group().locked);

    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::membership_approval_mode()
                .enabled(true)
                .build(),
        ),
    );
    assert!(group().membership_approval);
    assert!(last_loaded(&rig).unwrap().membership_approval);

    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::member_add_mode()
                .mode("all_member_add".into())
                .build(),
        ),
    );
    assert!(group().member_add_mode_all);
    assert!(last_loaded(&rig).unwrap().member_add_mode_all);

    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::member_add_mode()
                .mode("admin_add".into())
                .build(),
        ),
    );
    assert!(!group().member_add_mode_all);

    let lid = jid::parse("999000111@lid").unwrap();
    let lid_pn = jid::parse("15550004444@s.whatsapp.net").unwrap();
    let added = GroupParticipantInfo::builder()
        .jid(lid)
        .phone_number(lid_pn.clone())
        .build();
    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::add()
                .participants(vec![added.clone()])
                .build(),
        ),
    );
    let added_user = UserId::new(lid_pn.to_non_ad_string());
    let stored = group();
    assert!(
        stored
            .participants
            .iter()
            .any(|p| p.id == added_user && !p.is_admin)
    );

    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::promote()
                .participants(vec![added])
                .build(),
        ),
    );
    assert!(
        group()
            .participants
            .iter()
            .any(|p| p.id == added_user && p.is_admin)
    );

    let bob_info = GroupParticipantInfo::builder()
        .jid(jid::parse(BOB).unwrap())
        .build();
    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::demote()
                .participants(vec![bob_info.clone()])
                .build(),
        ),
    );
    assert!(
        group()
            .participants
            .iter()
            .any(|p| p.id == UserId::new(BOB) && !p.is_admin)
    );

    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::remove()
                .participants(vec![bob_info])
                .build(),
        ),
    );
    assert!(
        !group()
            .participants
            .iter()
            .any(|p| p.id == UserId::new(BOB))
    );

    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::subject()
                .subject("Renamed".into())
                .build(),
        ),
    );
    assert_eq!(group().subject, "Renamed");
    ingest::handle(
        &rig.core,
        &update(
            GroupNotificationAction::description()
                .id("d1".into())
                .description("Notes".into())
                .build(),
        ),
    );
    assert_eq!(group().description.as_deref(), Some("Notes"));
}

#[tokio::test]
async fn set_subject_and_set_description_roll_back_when_offline() {
    let rig = Rig::new();
    let chat = ChatId::new(GROUP);
    let mut summary = rig.core.blank_chat(&chat);
    summary.kind = ChatKind::Group;
    summary.title = "Original Name".into();
    rig.store.upsert_chat(&summary).unwrap();
    rig.store
        .upsert_group(&GroupInfo {
            id: chat.clone(),
            subject: "Original Name".into(),
            description: Some("Original Desc".into()),
            owner: None,
            created_at: None,
            participants: Vec::new(),
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
            member_link_mode_all: false,
            member_share_history_all: false,
            allow_admin_reports: false,
            limit_sharing: false,
            has_group_history: false,
            participant_label_enabled: false,
            join_request_pending: false,
        })
        .unwrap();
    let _ = rig.events();

    set_subject(rig.core.clone(), None, chat.clone(), "New Name".into()).await;
    assert_eq!(
        rig.store.get_group(&chat).unwrap().unwrap().subject,
        "Original Name"
    );
    assert_eq!(rig.chat(GROUP).title, "Original Name");

    set_description(
        rig.core.clone(),
        None,
        chat.clone(),
        Some("New Desc".into()),
    )
    .await;
    assert_eq!(
        rig.store
            .get_group(&chat)
            .unwrap()
            .unwrap()
            .description
            .as_deref(),
        Some("Original Desc")
    );
}

#[test]
fn apply_participant_change_responses_excludes_failed_jids() {
    use whatsapp_rust::ParticipantChangeResponse;
    use whatsapp_rust::wacore::protocol::ProtocolNode;
    use whatsapp_rust::wacore_binary::builder::NodeBuilder;
    let make_response = |jid_str: &str, status: &str, error: Option<&str>| {
        let mut builder = NodeBuilder::new("participant")
            .attr("jid", jid_str)
            .attr("type", status);
        if let Some(error) = error {
            builder = builder.attr("error", error);
        }
        let node = builder.build();
        ParticipantChangeResponse::try_from_node_ref(&node.as_node_ref()).unwrap()
    };
    let rig = Rig::new();
    let chat = ChatId::new(GROUP);
    let ana_lid = jid::parse("999000111@lid").unwrap();
    let ana_pn = jid::parse(ANA).unwrap();
    rig.core.learn(&ana_lid, &ana_pn);
    rig.store.upsert_chat(&rig.core.blank_chat(&chat)).unwrap();
    rig.store
        .upsert_group(&GroupInfo {
            id: chat.clone(),
            subject: "Team".into(),
            description: None,
            owner: None,
            created_at: None,
            participants: vec![GroupParticipant {
                id: UserId::new(BOB),
                name: Some("Bob".into()),
                is_admin: false,
                is_super_admin: false,
                wire: Some(BOB.into()),
                label: None,
            }],
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
            member_link_mode_all: false,
            member_share_history_all: false,
            allow_admin_reports: false,
            limit_sharing: false,
            has_group_history: false,
            participant_label_enabled: false,
            join_request_pending: false,
        })
        .unwrap();
    let ok_add = make_response("15550004444@s.whatsapp.net", "200", None);
    let fail_add = make_response("999000111@lid", "403", Some("forbidden"));
    let failures = apply_participant_change_responses(
        &rig.core,
        &chat,
        GroupParticipantAction::Add,
        &[UserId::new("15550004444@s.whatsapp.net"), UserId::new(ANA)],
        &[ok_add, fail_add],
    );
    assert_eq!(failures.len(), 1);
    let ids: Vec<String> = rig
        .store
        .get_group(&chat)
        .unwrap()
        .unwrap()
        .participants
        .into_iter()
        .map(|p| p.id.0)
        .collect();
    assert!(ids.contains(&"15550004444@s.whatsapp.net".to_owned()));
    assert!(!ids.contains(&ANA.to_owned()));

    let fail_remove = make_response(BOB, "404", Some("not-found"));
    let ok_promote = make_response("15550004444@s.whatsapp.net", "200", None);
    let fail_promote = make_response(BOB, "403", Some("forbidden"));
    apply_participant_change_responses(
        &rig.core,
        &chat,
        GroupParticipantAction::Remove,
        &[UserId::new(BOB)],
        &[fail_remove],
    );
    assert!(
        rig.store
            .get_group(&chat)
            .unwrap()
            .unwrap()
            .participants
            .iter()
            .any(|p| p.id == UserId::new(BOB))
    );
    apply_participant_change_responses(
        &rig.core,
        &chat,
        GroupParticipantAction::Promote,
        &[UserId::new("15550004444@s.whatsapp.net"), UserId::new(BOB)],
        &[ok_promote, fail_promote],
    );
    let group = rig.store.get_group(&chat).unwrap().unwrap();
    assert!(
        group
            .participants
            .iter()
            .find(|p| p.id == UserId::new("15550004444@s.whatsapp.net"))
            .unwrap()
            .is_admin
    );
    assert!(
        !group
            .participants
            .iter()
            .find(|p| p.id == UserId::new(BOB))
            .unwrap()
            .is_admin
    );
}
