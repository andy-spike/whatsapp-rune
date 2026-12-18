use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};

#[test]
fn call_log_sync_uses_from_me_for_direction_and_resolves_peer() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), Some("Ana"));
    rig.events();
    let own = "15559999999@s.whatsapp.net";
    let mut outgoing = call_proto_record(
        "call-out",
        own,
        wa::call_log_record::CallResult::CONNECTED,
        1_700_000_000,
        Some(91),
        true,
        None,
        &[own, ANA],
    );
    outgoing.is_incoming = Some(true);
    ingest::handle(
        &rig.core,
        &call_sync_event("call-out", own, true, outgoing),
    );
    let stored = rig.store.list_call_logs(10).unwrap();
    assert_eq!(stored.len(), 1);
    let record = &stored[0];
    assert_eq!(record.call_id, "call-out");
    assert_eq!(record.direction, CallDirection::Outgoing);
    assert_eq!(record.peer_id, UserId::new(ANA));
    assert_eq!(record.peer_name, "Ana Lovelace");
    assert_eq!(record.chat_id, Some(ChatId::new(ANA)));
    assert!(!record.is_group);
    assert!(record.is_video);
    assert_eq!(record.outcome, CallOutcome::Connected);
    assert_eq!(record.started_at, 1_700_000_000);
    assert_eq!(record.duration_secs, Some(91));
    assert_eq!(
        record.participants,
        vec![UserId::new(own), UserId::new(ANA)]
    );
    let events = rig.events();
    assert!(matches!(
        events.as_slice(),
        [BackendEvent::CallLogsLoaded(list)] if list.len() == 1
    ));

    let mut incoming = call_proto_record(
        "call-in",
        ANA,
        wa::call_log_record::CallResult::MISSED,
        1_700_000_200,
        None,
        false,
        None,
        &[ANA, own],
    );
    incoming.is_incoming = Some(false);
    ingest::handle(
        &rig.core,
        &call_sync_event("call-in", ANA, false, incoming),
    );
    let stored = rig.store.list_call_logs(10).unwrap();
    assert_eq!(stored.len(), 2);
    let record = stored
        .iter()
        .find(|record| record.call_id == "call-in")
        .unwrap();
    assert_eq!(record.direction, CallDirection::Incoming);
    assert_eq!(record.peer_id, UserId::new(ANA));
    assert_eq!(record.peer_name, "Ana Lovelace");
    assert_eq!(record.outcome, CallOutcome::Missed);
    assert_eq!(record.duration_secs, None);
}

#[test]
fn call_log_history_maps_direct_and_group_records() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    rig.core
        .add_joined_groups(vec![(ChatId::new(GROUP), Some("Design Team".into()))]);
    rig.events();
    let group_record = call_proto_record(
        "hist-group",
        ANA,
        wa::call_log_record::CallResult::CONNECTED,
        1_700_000_000,
        Some(120),
        true,
        Some(GROUP),
        &[ANA, BOB],
    );
    ingest::handle(
        &rig.core,
        &call_history_event(Some(ANA), Some(false), group_record),
    );
    let direct_record = call_proto_record(
        "hist-direct",
        ANA,
        wa::call_log_record::CallResult::MISSED,
        1_700_000_500,
        None,
        false,
        None,
        &[ANA],
    );
    ingest::handle(
        &rig.core,
        &call_history_event(Some(ANA), Some(false), direct_record),
    );
    let stored = rig.store.list_call_logs(10).unwrap();
    assert_eq!(stored.len(), 2);
    let group = stored
        .iter()
        .find(|record| record.call_id == "hist-group")
        .unwrap();
    assert!(group.is_group);
    assert!(group.is_video);
    assert_eq!(group.chat_id, Some(ChatId::new(GROUP)));
    assert_eq!(group.peer_id, UserId::new(ANA));
    assert_eq!(group.peer_name, "Design Team");
    assert_eq!(group.direction, CallDirection::Incoming);
    assert_eq!(group.duration_secs, Some(120));
    assert_eq!(
        group.participants,
        vec![UserId::new(ANA), UserId::new(BOB)]
    );
    let direct = stored
        .iter()
        .find(|record| record.call_id == "hist-direct")
        .unwrap();
    assert!(!direct.is_group);
    assert_eq!(direct.peer_id, UserId::new(ANA));
    assert_eq!(direct.peer_name, "Ana Lovelace");
    assert_eq!(direct.chat_id, Some(ChatId::new(ANA)));
    assert_eq!(direct.outcome, CallOutcome::Missed);
    let events = rig.events();
    assert!(matches!(
        events.last(),
        Some(BackendEvent::CallLogsLoaded(list)) if list.len() == 2
    ));
}

#[test]
fn incoming_call_alert_missed_and_ended_elsewhere_update_log_and_core() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    rig.events();
    ingest::handle(
        &rig.core,
        &incoming_call_event("ring-1", ANA, Some("Ana"), true, None, 1_700_001_000),
    );
    assert!(rig.core.get_incoming_call("ring-1").is_some());
    let events = rig.events();
    let alert = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::IncomingCallRinging(alert) => Some(alert.clone()),
            _ => None,
        })
        .expect("ringing alert");
    assert_eq!(alert.call_id, "ring-1");
    assert_eq!(alert.caller, UserId::new(ANA));
    assert_eq!(alert.caller_name, "Ana Lovelace");
    assert!(alert.is_video);
    assert!(!alert.is_group);
    assert_eq!(alert.received_at, 1_700_001_000);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Notify(payload) if payload.body == "Incoming video call"
    )));
    let initial = rig
        .store
        .list_call_logs(10)
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(initial.outcome, CallOutcome::Ongoing);
    assert_eq!(initial.direction, CallDirection::Incoming);
    assert!(initial.is_video);

    let missed = whatsapp_rust::types::call::MissedCall::new(
        jid::parse(ANA).unwrap(),
        "ring-1".into(),
        whatsapp_rust::Timestamp::from_secs(1_700_001_020).unwrap(),
        whatsapp_rust::types::call::MissedReason::Remote,
    );
    ingest::handle(&rig.core, &Event::MissedCall(missed));
    assert!(rig.core.get_incoming_call("ring-1").is_none());
    let record = rig
        .store
        .list_call_logs(10)
        .unwrap()
        .into_iter()
        .find(|record| record.call_id == "ring-1")
        .unwrap();
    assert_eq!(record.outcome, CallOutcome::Missed);
    assert_eq!(record.started_at, 1_700_001_000);
    assert_eq!(record.duration_secs, None);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::IncomingCallEnded { call_id, reason }
            if call_id == "ring-1" && reason == "missed"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Notify(payload) if payload.body == "Missed video call"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::CallLogsLoaded(list)
            if list
                .iter()
                .any(|record| record.call_id == "ring-1" && record.outcome == CallOutcome::Missed)
    )));

    let mut settings = rig.core.settings();
    settings.notifications_enabled = false;
    rig.core.set_settings(settings);
    ingest::handle(
        &rig.core,
        &incoming_call_event("ring-2", ANA, None, false, None, 1_700_002_000),
    );
    assert!(rig.core.get_incoming_call("ring-2").is_some());
    let events = rig.events();
    assert!(!events
        .iter()
        .any(|event| matches!(event, BackendEvent::Notify(_))));
    let ended = whatsapp_rust::types::call::CallEndedElsewhere::new(
        jid::parse(ANA).unwrap(),
        "ring-2".into(),
        whatsapp_rust::Timestamp::from_secs(1_700_002_010).unwrap(),
        whatsapp_rust::types::call::ElsewhereOutcome::Accepted,
    );
    ingest::handle(&rig.core, &Event::CallEndedElsewhere(ended));
    assert!(rig.core.get_incoming_call("ring-2").is_none());
    let record = rig
        .store
        .list_call_logs(10)
        .unwrap()
        .into_iter()
        .find(|record| record.call_id == "ring-2")
        .unwrap();
    assert_eq!(record.outcome, CallOutcome::Connected);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::IncomingCallEnded { call_id, reason }
            if call_id == "ring-2" && reason == "accepted_elsewhere"
    )));
}
