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
