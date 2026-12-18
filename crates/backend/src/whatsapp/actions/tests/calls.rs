use super::*;
use crate::whatsapp::test_support::*;
use crate::whatsapp::{actions, ingest};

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
