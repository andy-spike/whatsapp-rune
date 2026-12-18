use super::*;
use crate::whatsapp::test_support::*;
use crate::whatsapp::{actions, ingest, jid};

#[tokio::test]
async fn call_actions_decline_silence_delete_clear_and_resolve_names() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    rig.events();
    ingest::handle(
        &rig.core,
        &incoming_call_event("decline-1", ANA, None, false, None, 1_700_003_000),
    );
    assert!(rig.core.get_incoming_call("decline-1").is_some());
    rig.events();
    actions::decline_incoming_call(rig.core.clone(), None, "decline-1".into()).await;
    assert!(rig.core.get_incoming_call("decline-1").is_none());
    let record = rig
        .store
        .list_call_logs(10)
        .unwrap()
        .into_iter()
        .find(|record| record.call_id == "decline-1")
        .unwrap();
    assert_eq!(record.outcome, CallOutcome::Declined);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::IncomingCallEnded { call_id, reason }
            if call_id == "decline-1" && reason == "declined"
    )));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, BackendEvent::CallLogsLoaded(_)))
    );

    ingest::handle(
        &rig.core,
        &incoming_call_event("silence-1", ANA, None, false, None, 1_700_003_100),
    );
    assert!(rig.core.get_incoming_call("silence-1").is_some());
    rig.events();
    actions::silence_incoming_call(&rig.core, "silence-1".into());
    assert!(rig.core.get_incoming_call("silence-1").is_none());
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::IncomingCallEnded { call_id, reason }
            if call_id == "silence-1" && reason == "silenced"
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BackendEvent::CallLogsLoaded(_)))
    );
    let ongoing = rig
        .store
        .list_call_logs(10)
        .unwrap()
        .into_iter()
        .find(|record| record.call_id == "silence-1")
        .unwrap();
    assert_eq!(ongoing.outcome, CallOutcome::Ongoing);

    let mut renamed = ongoing;
    renamed.peer_name = "Old".into();
    rig.store.upsert_call_log(&renamed).unwrap();
    actions::load_call_logs(&rig.core);
    let events = rig.events();
    let loaded = events
        .into_iter()
        .find_map(|event| match event {
            BackendEvent::CallLogsLoaded(records) => Some(records),
            _ => None,
        })
        .expect("loaded call logs");
    assert!(
        loaded
            .iter()
            .any(|record| record.call_id == "silence-1" && record.peer_name == "Ana Lovelace")
    );

    actions::delete_call_log(&rig.core, "silence-1".into());
    assert!(
        rig.store
            .list_call_logs(10)
            .unwrap()
            .iter()
            .all(|record| record.call_id != "silence-1")
    );
    rig.events();
    actions::clear_call_logs(&rig.core);
    assert!(rig.store.list_call_logs(10).unwrap().is_empty());
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::CallLogsLoaded(list) if list.is_empty()
    )));
}

#[test]
fn resolved_call_record_canonicalizes_lid_and_replaces_raw_digits() {
    const LID: &str = "123456789012345@lid";
    const OTHER_LID: &str = "10000000000002@lid";
    const RAW_DIGITS: &str = "100000000000001";
    let rig = Rig::new();
    let record = CallRecord {
        call_id: "lid-upgrade".into(),
        peer_id: UserId::new(LID),
        peer_name: "123456789012345".into(),
        chat_id: Some(ChatId::new(LID)),
        direction: CallDirection::Incoming,
        is_video: false,
        is_group: false,
        outcome: CallOutcome::Missed,
        started_at: 1_700_060_000,
        duration_secs: None,
        participants: vec![UserId::new(LID)],
    };
    let unresolved = actions::resolved_call_record(&rig.core, record.clone());
    assert_eq!(unresolved.peer_name, "Unknown caller");
    let raw_named = CallRecord {
        call_id: "lid-raw".into(),
        peer_id: UserId::new(OTHER_LID),
        peer_name: RAW_DIGITS.into(),
        chat_id: Some(ChatId::new(OTHER_LID)),
        direction: CallDirection::Incoming,
        is_video: false,
        is_group: false,
        outcome: CallOutcome::Missed,
        started_at: 1_700_060_010,
        duration_secs: None,
        participants: vec![UserId::new(OTHER_LID)],
    };
    let resolved_raw = actions::resolved_call_record(&rig.core, raw_named);
    assert_eq!(resolved_raw.peer_name, "Unknown caller");

    rig.store.upsert_call_log(&record).unwrap();
    rig.core.update_contact(LID, Some("Lid Contact"), None);
    let contact_resolved = actions::resolved_call_record(&rig.core, record.clone());
    assert_eq!(contact_resolved.peer_name, "Lid Contact");

    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    rig.core
        .learn(&jid::parse(LID).unwrap(), &jid::parse(ANA).unwrap());
    rig.events();
    actions::load_call_logs(&rig.core);
    let events = rig.events();
    let loaded = events
        .into_iter()
        .find_map(|event| match event {
            BackendEvent::CallLogsLoaded(records) => Some(records),
            _ => None,
        })
        .expect("loaded call logs");
    let upgraded = loaded
        .iter()
        .find(|entry| entry.call_id == "lid-upgrade")
        .expect("upgraded call log");
    assert_eq!(upgraded.peer_id, UserId::new(ANA));
    assert_eq!(upgraded.chat_id, Some(ChatId::new(ANA)));
    assert_eq!(upgraded.participants, vec![UserId::new(ANA)]);
    assert_eq!(upgraded.peer_name, "Ana Lovelace");
}
