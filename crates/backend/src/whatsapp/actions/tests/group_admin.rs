use super::*;
use crate::storage::SqliteChatStore;
use whatsapp_rust::{GroupMetadata, MemberAddMode, ParticipantType};

pub fn core() -> (Arc<Core>, AppBridgeForTest) {
    let (app, worker) = crate::bridge::channel(None);
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let core = Arc::new(Core::new(store, worker.sink(), std::env::temp_dir()));
    (core, app)
}

pub type AppBridgeForTest = crate::bridge::AppBridge;

#[test]
pub fn invite_codes_parse_from_links_queries_and_raw_codes() {
    for (input, expected) in [
        ("https://chat.whatsapp.com/AbCdEfGh", "AbCdEfGh"),
        ("http://chat.whatsapp.com/AbCdEfGh", "AbCdEfGh"),
        ("chat.whatsapp.com/AbCdEfGh?mode=join", "AbCdEfGh"),
        (
            "https://chat.whatsapp.com/AbCdEfGh?mode=...&utm_source=x",
            "AbCdEfGh",
        ),
        ("https://chat.whatsapp.com/AbCdEfGh/", "AbCdEfGh"),
        ("https://chat.whatsapp.com/invite/AbCdEfGh", "AbCdEfGh"),
        (
            "https://www.chat.whatsapp.com/invite/AbCdEfGh?x=1",
            "AbCdEfGh",
        ),
        (
            "https://web.whatsapp.com/accept?code=AbCdEfGh&other=1",
            "AbCdEfGh",
        ),
        ("whatsapp://chat/?code=AbCdEfGh", "AbCdEfGh"),
        ("whatsapp://chat?code=AbCdEfGh&extra=y", "AbCdEfGh"),
        ("  AbCdEfGh  ", "AbCdEfGh"),
        ("AbCdEfGh/", "AbCdEfGh"),
        ("AbCd1234", "AbCd1234"),
    ] {
        assert_eq!(
            parse_group_invite_code(input).as_deref(),
            Some(expected),
            "{input}"
        );
    }
    for input in [
        "",
        "   ",
        "https://chat.whatsapp.com/",
        "https://chat.whatsapp.com/invite/",
        "https://www.chat.whatsapp.com/",
        "https://example.com/AbCdEfGh",
        "https://web.whatsapp.com/accept?code=",
        "whatsapp://chat/?code=&other=1",
        "not a code",
        "AbCd-EfGh",
        "AbCd/EfGh",
        "AbCd?mode=x",
    ] {
        assert_eq!(parse_group_invite_code(input), None, "{input}");
    }
}

#[test]
pub fn metadata_projects_admin_flags_canonical_lids_and_preserves_invite_link() {
    let (core, _app) = core();
    let chat = ChatId::new("1203630001@g.us");
    let group_jid = jid_of(chat.as_str()).unwrap();
    let lid: Jid = "999000111@lid".parse().unwrap();
    let phone: Jid = "15551234567@s.whatsapp.net".parse().unwrap();
    let mut metadata = GroupMetadata::new(group_jid.clone());
    metadata.subject = Some("Design Team".into());
    metadata.description = Some("Planning".into());
    metadata.is_locked = true;
    metadata.is_announcement = true;
    metadata.membership_approval = true;
    metadata.member_add_mode = Some(MemberAddMode::AllMemberAdd);
    metadata.creator = Some(lid.clone());
    metadata.creator_pn = Some(phone.clone());
    metadata.creation_time = Some(1_700_000_000);
    let mut member = whatsapp_rust::GroupParticipant::new(lid);
    member.phone_number = Some(phone);
    member.participant_type = ParticipantType::Admin;
    metadata.participants = vec![member];
    core.store
        .upsert_group(&GroupInfo {
            id: chat.clone(),
            subject: "Old".into(),
            description: None,
            owner: None,
            created_at: None,
            participants: Vec::new(),
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: Some("https://chat.whatsapp.com/AbCdEfGh".into()),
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

    let group = group_info_from_metadata(&core, &chat, &metadata);
    assert_eq!(group.subject, "Design Team");
    assert_eq!(group.description.as_deref(), Some("Planning"));
    assert!(group.locked);
    assert!(group.membership_approval);
    assert!(group.member_add_mode_all);
    assert!(group.admins_only);
    assert_eq!(
        group.invite_link.as_deref(),
        Some("https://chat.whatsapp.com/AbCdEfGh")
    );
    assert_eq!(
        group.owner.as_ref().map(UserId::as_str),
        Some("15551234567@s.whatsapp.net")
    );
    assert_eq!(group.participants.len(), 1);
    assert_eq!(
        group.participants[0].id.as_str(),
        "15551234567@s.whatsapp.net"
    );
    assert!(group.participants[0].is_admin);
    assert_eq!(group.participants[0].wire.as_deref(), Some("999000111@lid"));
    assert_eq!(group.created_at, Some(1_700_000_000));
}
