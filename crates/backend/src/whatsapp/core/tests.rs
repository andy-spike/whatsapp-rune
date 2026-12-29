use crate::whatsapp::jid;
use crate::whatsapp::test_support::*;
use std::path::PathBuf;
use std::sync::Arc;

use super::Core;
use super::paths::cache_hash;
use crate::bridge;
use crate::domain::{ChatId, MessageId};
use crate::storage::SqliteChatStore;

fn test_core() -> Core {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    Core::new(store, worker.sink(), PathBuf::from("/tmp/media-cache"))
}

fn is_lowercase_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[test]
fn cache_hash_is_deterministic_sha256_hex() {
    let hash = cache_hash("media", "chat", "message");
    assert_eq!(hash.len(), 64);
    assert!(is_lowercase_hex(&hash));
    assert_eq!(hash, cache_hash("media", "chat", "message"));
}

#[test]
fn cache_hash_length_prefixes_and_separates_domains() {
    assert_ne!(
        cache_hash("media", "a", "bc"),
        cache_hash("media", "ab", "c")
    );
    assert_ne!(
        cache_hash("media", "x", "y"),
        cache_hash("avatar", "x", "y")
    );
}

#[test]
fn media_and_avatar_paths_use_sha256_filenames() {
    let core = test_core();
    let chat = ChatId::new("123@s.whatsapp.net");
    let id = MessageId::new("ABC123");
    let base = PathBuf::from("/tmp/media-cache").join("wa");

    let media = core.media_path(&chat, &id, "JPG");
    let media_stem = cache_hash("media", chat.as_str(), id.as_str());
    assert_eq!(media, base.join(format!("{media_stem}.jpg")));
    assert_eq!(media.file_name().unwrap().len(), 68);
    assert!(is_lowercase_hex(&media_stem));

    assert_eq!(
        core.media_path(&chat, &id, ""),
        base.join(format!("{media_stem}.bin"))
    );
    assert_eq!(
        core.media_path(&chat, &id, "!!!"),
        base.join(format!("{media_stem}.bin"))
    );
    assert_eq!(
        core.media_path(&chat, &id, "VIDEO-MP4"),
        base.join(format!("{media_stem}.videomp4"))
    );

    let avatar = core.avatar_path(&chat, "pic-1");
    let avatar_stem = cache_hash("avatar", chat.as_str(), "pic-1");
    assert_eq!(
        avatar,
        base.join("avatars").join(format!("{avatar_stem}.jpg"))
    );
    assert_eq!(avatar.file_name().unwrap().len(), 68);
    assert!(is_lowercase_hex(&avatar_stem));
}

#[test]
fn merge_chats_with_pending_reads_and_deferred_flags_does_not_deadlock() {
    let rig = Rig::new();
    let lid_jid = jid::parse("999001@lid").unwrap();
    let pn_jid = jid::parse(ANA).unwrap();
    let lid = ChatId::new("999001@lid");
    let pn = ChatId::new(ANA);

    rig.core.set_flags(&lid, ChatFlags::pinned(true));
    rig.core
        .store
        .upsert_chat(&rig.core.blank_chat(&lid))
        .unwrap();
    crate::whatsapp::core::lock(&rig.core.pending_reads)
        .entry(lid.clone())
        .or_default()
        .push((None, vec!["m1".into()]));
    crate::whatsapp::core::lock(&rig.core.pending_unreads).insert(lid.clone());

    rig.core.learn(&lid_jid, &pn_jid);

    assert_eq!(rig.core.resolve_merged(&lid), pn);
    assert!(
        crate::whatsapp::core::lock(&rig.core.pending_reads)
            .get(&lid)
            .is_none()
    );
    assert_eq!(
        crate::whatsapp::core::lock(&rig.core.pending_reads)
            .get(&pn)
            .map(Vec::len),
        Some(1)
    );
    assert!(!crate::whatsapp::core::lock(&rig.core.pending_unreads).contains(&lid));
    assert!(crate::whatsapp::core::lock(&rig.core.pending_unreads).contains(&pn));
    assert!(rig.chat(ANA).pinned);
}

#[test]
fn linking_machine_suppresses_qr_while_awaiting_pairing_code() {
    use super::linking::{LinkingEffect, LinkingEvent, LinkingPhase, QrVisibility, step_linking};
    use crate::domain::AuthPrompt;

    let (phase, effects) = step_linking(LinkingPhase::Idle, LinkingEvent::RequestCode, 100);
    assert_eq!(
        phase,
        LinkingPhase::CodePreparing {
            pending_qr: None,
            visibility: QrVisibility::Visible
        }
    );
    assert_eq!(effects, vec![LinkingEffect::CodeReserved]);
    let (phase, effects) = step_linking(
        phase,
        LinkingEvent::QrCode {
            data: "qr-1".into(),
            expires_at: 200,
        },
        100,
    );
    assert_eq!(
        effects,
        vec![LinkingEffect::EmitAuth(AuthPrompt::QrCode {
            data: "qr-1".into(),
            expires_at: Some(200)
        })]
    );
    let (phase, effects) = step_linking(phase, LinkingEvent::CodeStarted, 100);
    assert_eq!(
        phase,
        LinkingPhase::CodeAwaiting {
            pending_qr: Some(("qr-1".into(), 200))
        }
    );
    assert!(effects.is_empty());
    let (phase, effects) = step_linking(
        phase,
        LinkingEvent::QrCode {
            data: "qr-2".into(),
            expires_at: 300,
        },
        110,
    );
    assert_eq!(
        phase,
        LinkingPhase::CodeAwaiting {
            pending_qr: Some(("qr-2".into(), 300))
        }
    );
    assert!(effects.is_empty());
    let (phase, effects) = step_linking(
        phase,
        LinkingEvent::CodeIssued {
            code: "ABCD-1234".into(),
        },
        120,
    );
    assert!(matches!(phase, LinkingPhase::CodeIssued { .. }));
    assert_eq!(
        effects,
        vec![LinkingEffect::EmitAuth(AuthPrompt::PairingCode {
            code: "ABCD-1234".into()
        })]
    );
    let (_, effects) = step_linking(
        LinkingPhase::CodeAwaiting { pending_qr: None },
        LinkingEvent::RequestCode,
        120,
    );
    assert_eq!(effects, vec![LinkingEffect::CodeRejected]);
    let (_, effects) = step_linking(
        LinkingPhase::CodeAwaiting { pending_qr: None },
        LinkingEvent::CodeFailed {
            already_linked: true,
        },
        120,
    );
    assert!(effects.is_empty());
    let (phase, effects) = step_linking(
        phase,
        LinkingEvent::CodeFailed {
            already_linked: true,
        },
        120,
    );
    assert_eq!(
        phase,
        LinkingPhase::CodeSettled {
            pending_qr: Some(("qr-2".into(), 300))
        }
    );
    assert!(effects.is_empty());
    let (phase, effects) = step_linking(phase, LinkingEvent::CancelCode, 130);
    assert_eq!(
        phase,
        LinkingPhase::Qr {
            data: "qr-2".into(),
            expires_at: 300
        }
    );
    assert_eq!(
        effects,
        vec![LinkingEffect::EmitAuth(AuthPrompt::QrCode {
            data: "qr-2".into(),
            expires_at: Some(300)
        })]
    );
    let (phase, effects) = step_linking(
        LinkingPhase::CodeAwaiting {
            pending_qr: Some(("qr-old".into(), 50)),
        },
        LinkingEvent::CodeFailed {
            already_linked: false,
        },
        100,
    );
    assert_eq!(phase, LinkingPhase::Idle);
    assert_eq!(effects, vec![LinkingEffect::EmitAuth(AuthPrompt::None)]);
}

#[test]
fn group_reads_hydrate_persisted_receipts_across_core_restart() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let dir = std::env::temp_dir().join("whatsapp-rune-group-reads-restart");
    let group = ChatId::new(GROUP);
    let msg_id = MessageId::new("GM-READ-1");
    let member = |id: &str| GroupParticipant {
        id: UserId::new(id),
        name: None,
        is_admin: false,
        is_super_admin: false,
        wire: None,
        label: None,
    };
    {
        let (_app, worker) = bridge::channel(None);
        let core = Core::new(store.clone(), worker.sink(), dir.clone());
        store
            .upsert_group(&GroupInfo {
                id: group.clone(),
                subject: "Team".into(),
                description: None,
                owner: None,
                created_at: None,
                participants: vec![member("me"), member(ANA), member(BOB)],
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
        let mut summary = core.blank_chat(&group);
        summary.last_message_ts = 100;
        summary.last_message_outgoing = true;
        summary.last_receipt = Some(ReceiptState::Delivered);
        store.upsert_chat(&summary).unwrap();
        store
            .upsert_message(&MessageItem {
                id: msg_id.clone(),
                chat_id: group.clone(),
                sender_id: UserId::new("me"),
                sender_name: "You".into(),
                outgoing: true,
                timestamp: 100,
                seq: 0,
                kind: MessageKind::Text("hi".into()),
                reply_to: None,
                reactions: Vec::new(),
                receipt: ReceiptState::Delivered,
                edited: false,
                deleted: false,
                starred: false,
                forwarded: false,
                mentions: Vec::new(),
                view_once: false,
                view_once_opened: false,
                kept: false,
                ephemeral_expiration: 0,
                ephemeral_start: 0,
                link_preview: None,
                label_ids: Vec::new(),
            })
            .unwrap();
        store
            .record_message_receipt(
                &group,
                &msg_id,
                &UserId::new(ANA),
                ReceiptState::Read,
                false,
                120,
            )
            .unwrap();
        let (ready, missing_group) =
            core.group_reads(&group, std::slice::from_ref(&msg_id), &UserId::new(ANA));
        assert!(!missing_group);
        assert!(ready.is_empty());
    }

    let (_app, worker) = bridge::channel(None);
    let restarted = Core::new(store.clone(), worker.sink(), dir);
    let (ready, missing_group) =
        restarted.group_reads(&group, std::slice::from_ref(&msg_id), &UserId::new(BOB));
    assert!(!missing_group);
    assert_eq!(ready, vec![msg_id.clone()]);
    restarted.receipts(&group, &ready, ReceiptState::Read);
    assert_eq!(
        store.get_message(&group, &msg_id).unwrap().unwrap().receipt,
        ReceiptState::Read
    );
}

#[test]
fn duplicate_redelivery_applies_pending_mutations_and_restores_wire_sender() {
    use crate::storage::{PendingMutation, PendingMutationKind};
    use crate::whatsapp::ingest;

    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let core = Core::new(
        store.clone(),
        worker.sink(),
        std::env::temp_dir().join("whatsapp-rune-dup-heal"),
    );
    let group = ChatId::new(GROUP);
    let id = MessageId::new("DUP-G1");
    let lid_sender = "888111@lid";
    core.learn(&jid::parse(lid_sender).unwrap(), &jid::parse(ANA).unwrap());

    let mut summary = core.blank_chat(&group);
    summary.last_message_ts = 100;
    store.upsert_chat(&summary).unwrap();
    store
        .upsert_message(&MessageItem {
            id: id.clone(),
            chat_id: group.clone(),
            sender_id: UserId::new(ANA),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: 100,
            seq: 0,
            kind: MessageKind::Text("initial".into()),
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Delivered,
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
            mentions: Vec::new(),
            view_once: false,
            view_once_opened: false,
            kept: false,
            ephemeral_expiration: 0,
            ephemeral_start: 0,
            link_preview: None,
            label_ids: Vec::new(),
        })
        .unwrap();
    store
        .save_pending_mutation(&PendingMutation {
            chat_id: group.clone(),
            target_id: id.clone(),
            author_id: UserId::new(ANA),
            from_me: false,
            timestamp: 110,
            kind: PendingMutationKind::Edit {
                body: "healed edit".into(),
            },
        })
        .unwrap();
    assert!(store.get_wire_sender(&group, &id).unwrap().is_none());

    let event = batch(
        wa::Message::text("initial"),
        MessageInfo {
            source: MessageSource {
                chat: jid::parse(GROUP).unwrap(),
                sender: jid::parse(lid_sender).unwrap(),
                is_group: true,
                ..MessageSource::default()
            },
            id: "DUP-G1".into(),
            push_name: "Ana".into(),
            ..MessageInfo::default()
        },
    );
    ingest::handle(&core, &event);
    let healed = store.get_message(&group, &id).unwrap().unwrap();
    assert_eq!(healed.kind, MessageKind::Text("healed edit".into()));
    assert!(healed.edited);
    assert_eq!(
        store.get_wire_sender(&group, &id).unwrap().as_deref(),
        Some(lid_sender)
    );
    assert!(
        store
            .take_pending_mutations(&group, &id)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn unpin_skips_redundant_emit_and_set_flags_resolves_merged_chat() {
    let rig = Rig::new();
    let pn = ChatId::new(ANA);
    let lid = ChatId::new("999002@lid");
    let mut summary = rig.core.blank_chat(&pn);
    summary.title = "Ana".into();
    rig.store.upsert_chat(&summary).unwrap();
    rig.core.learn(&jid::parse("999002@lid").unwrap(), &jid::parse(ANA).unwrap());
    let _ = rig.events();

    rig.core.set_flags(&lid, ChatFlags::pinned(true));
    assert!(rig.chat(ANA).pinned);

    let pinned_id = MessageId::new("PIN-1");
    let other_id = MessageId::new("PIN-2");
    rig.core.pin_chat_message(&lid, &pinned_id, 0, 100);
    let _ = rig.events();

    rig.core.unpin_chat_message(&lid, &other_id);
    assert!(
        !rig.events()
            .iter()
            .any(|event| matches!(event, BackendEvent::ChatUpserted(_)))
    );

    rig.core.unpin_chat_message(&lid, &pinned_id);
    assert!(
        rig.events()
            .iter()
            .any(|event| matches!(event, BackendEvent::ChatUpserted(chat) if chat.id == pn && chat.pinned_message_id.is_none()))
    );

    let mut legacy = rig.chat(ANA);
    legacy.pinned_messages.clear();
    legacy.pinned_message_id = Some(pinned_id.clone());
    rig.store.upsert_chat(&legacy).unwrap();
    let _ = rig.events();
    rig.core.unpin_chat_message(&pn, &pinned_id);
    assert!(
        rig.events()
            .iter()
            .any(|event| matches!(event, BackendEvent::ChatUpserted(chat) if chat.id == pn && chat.pinned_message_id.is_none()))
    );
}
