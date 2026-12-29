use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};

#[test]
fn call_log_sync_uses_from_me_for_direction_and_resolves_peer() {
    let rig = Rig::new();
    rig.core
        .update_contact(ANA, Some("Ana Lovelace"), Some("Ana"));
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
    ingest::handle(&rig.core, &call_sync_event("call-out", own, true, outgoing));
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
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::CallLogsLoaded(list) if list.len() == 1
    )));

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
    ingest::handle(&rig.core, &call_sync_event("call-in", ANA, false, incoming));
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
    assert_eq!(group.participants, vec![UserId::new(ANA), UserId::new(BOB)]);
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
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BackendEvent::Notify(_)))
    );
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
    assert_eq!(record.outcome, CallOutcome::AcceptedElsewhere);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::IncomingCallEnded { call_id, reason }
            if call_id == "ring-2" && reason == "accepted_elsewhere"
    )));
}

#[test]
fn offer_rings_and_terminate_outcomes_finalize_without_rerering() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    rig.events();
    let cases = [
        (None, CallOutcome::Missed, "missed"),
        (Some("timeout"), CallOutcome::Missed, "missed"),
        (
            Some("accepted_elsewhere"),
            CallOutcome::AcceptedElsewhere,
            "accepted_elsewhere",
        ),
        (
            Some("rejected_elsewhere"),
            CallOutcome::RejectedElsewhere,
            "rejected_elsewhere",
        ),
        (Some("cancelled"), CallOutcome::Cancelled, "cancelled"),
    ];
    for (index, (reason, outcome, end_reason)) in cases.into_iter().enumerate() {
        let call_id = format!("term-{index}");
        let base = 1_700_010_000 + index as i64 * 100;
        ingest::handle(
            &rig.core,
            &incoming_call_event(&call_id, ANA, Some("Ana"), false, None, base),
        );
        let events = rig.events();
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::IncomingCallRinging(alert) if alert.call_id == call_id
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::Notify(payload) if payload.body == "Incoming voice call"
        )));
        assert_eq!(
            rig.store.get_call_log(&call_id).unwrap().unwrap().outcome,
            CallOutcome::Ongoing
        );
        ingest::handle(
            &rig.core,
            &call_terminate_event(&call_id, ANA, reason, base + 10),
        );
        assert!(rig.core.get_incoming_call(&call_id).is_none());
        let events = rig.events();
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::IncomingCallEnded { call_id: ended, reason }
                if ended == &call_id && reason.as_str() == end_reason
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            BackendEvent::CallLogsLoaded(list)
                if list
                    .iter()
                    .any(|record| record.call_id == call_id && record.outcome == outcome)
        )));
        assert!(!events.iter().any(|event| matches!(
            event,
            BackendEvent::IncomingCallRinging(_)
        )));
        assert!(!events.iter().any(|event| matches!(
            event,
            BackendEvent::Notify(payload) if payload.body.starts_with("Incoming")
        )));
        let stored = rig.store.get_call_log(&call_id).unwrap().unwrap();
        assert_eq!(stored.outcome, outcome);
        assert_eq!(stored.duration_secs, None);
    }
}

#[test]
fn terminate_after_missed_emits_ended_without_reclassifying() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    rig.events();
    let ts = 1_700_020_000;
    ingest::handle(
        &rig.core,
        &incoming_call_event("race-1", ANA, None, false, None, ts),
    );
    let missed = whatsapp_rust::types::call::MissedCall::new(
        jid::parse(ANA).unwrap(),
        "race-1".into(),
        whatsapp_rust::Timestamp::from_secs(ts + 10).unwrap(),
        whatsapp_rust::types::call::MissedReason::Remote,
    );
    ingest::handle(&rig.core, &Event::MissedCall(missed));
    rig.events();
    ingest::handle(
        &rig.core,
        &call_terminate_event("race-1", ANA, None, ts + 20),
    );
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::IncomingCallEnded { call_id, reason }
            if call_id == "race-1" && reason == "ended"
    )));
    assert!(!events.iter().any(|event| matches!(
        event,
        BackendEvent::IncomingCallRinging(_)
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BackendEvent::Notify(_)))
    );
    assert!(!events.iter().any(|event| matches!(
        event,
        BackendEvent::CallLogsLoaded(_)
    )));
    assert_eq!(
        rig.store
            .get_call_log("race-1")
            .unwrap()
            .unwrap()
            .outcome,
        CallOutcome::Missed
    );
}

#[test]
fn mid_call_signaling_and_busy_reject_never_ring_or_overwrite_logs() {
    use whatsapp_rust::types::call::CallAction;
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    rig.events();
    let ts = 1_700_030_000;
    let creator = jid::parse(ANA).unwrap();
    let signals = [
        CallAction::RelayLatency {
            call_id: "mid-1".into(),
            call_creator: creator.clone(),
        },
        CallAction::Transport {
            call_id: "mid-1".into(),
            call_creator: creator.clone(),
            p2p_cand_round: None,
            transport_message_type: Some("1".into()),
        },
        CallAction::PreAccept {
            call_id: "mid-1".into(),
            call_creator: creator.clone(),
            audio: Vec::new(),
        },
        CallAction::Accept {
            call_id: "mid-1".into(),
            call_creator: creator,
            audio: Vec::new(),
        },
    ];
    for action in signals {
        ingest::handle(
            &rig.core,
            &incoming_call_action_event(ANA, None, action, ts),
        );
        let events = rig.events();
        assert!(!events.iter().any(|event| matches!(
            event,
            BackendEvent::IncomingCallRinging(_)
        )));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, BackendEvent::Notify(_)))
        );
        assert!(!events.iter().any(|event| matches!(
            event,
            BackendEvent::CallLogsLoaded(_)
        )));
        assert!(rig.core.get_incoming_call("mid-1").is_none());
        assert!(rig.store.get_call_log("mid-1").unwrap().is_none());
    }
    ingest::handle(
        &rig.core,
        &incoming_call_event("busy-1", ANA, None, false, None, ts),
    );
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::IncomingCallRinging(_)
    )));
    ingest::handle(
        &rig.core,
        &call_reject_event("busy-1", ANA, Some("busy"), ts + 5),
    );
    let events = rig.events();
    assert!(events.is_empty());
    assert!(rig.core.get_incoming_call("busy-1").is_some());
    assert_eq!(
        rig.store
            .get_call_log("busy-1")
            .unwrap()
            .unwrap()
            .outcome,
        CallOutcome::Ongoing
    );
    ingest::handle(
        &rig.core,
        &call_reject_event("busy-1", ANA, Some("enc"), ts + 6),
    );
    let events = rig.events();
    assert!(events.is_empty());
    assert!(rig.core.get_incoming_call("busy-1").is_some());
    assert_eq!(
        rig.store
            .get_call_log("busy-1")
            .unwrap()
            .unwrap()
            .outcome,
        CallOutcome::Ongoing
    );
    ingest::handle(
        &rig.core,
        &call_reject_event("busy-1", ANA, None, ts + 10),
    );
    let events = rig.events();
    assert!(rig.core.get_incoming_call("busy-1").is_none());
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::IncomingCallEnded { call_id, reason }
            if call_id == "busy-1" && reason == "declined"
    )));
    assert_eq!(
        rig.store
            .get_call_log("busy-1")
            .unwrap()
            .unwrap()
            .outcome,
        CallOutcome::Declined
    );
}

#[test]
fn duplicate_offer_does_not_rerering_or_renotify() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    rig.events();
    let ts = 1_700_040_000;
    ingest::handle(
        &rig.core,
        &incoming_call_event("dup-1", ANA, Some("Ana"), false, None, ts),
    );
    let events = rig.events();
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, BackendEvent::IncomingCallRinging(_)))
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event,
                BackendEvent::Notify(payload) if payload.body == "Incoming voice call"
            ))
            .count(),
        1
    );
    ingest::handle(
        &rig.core,
        &incoming_call_event("dup-1", ANA, Some("Ana"), true, None, ts + 5),
    );
    let events = rig.events();
    assert!(!events.iter().any(|event| matches!(
        event,
        BackendEvent::IncomingCallRinging(_)
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BackendEvent::Notify(_)))
    );
    assert!(!events.iter().any(|event| matches!(
        event,
        BackendEvent::CallLogsLoaded(_)
    )));
    let stored = rig.store.get_call_log("dup-1").unwrap().unwrap();
    assert_eq!(stored.outcome, CallOutcome::Ongoing);
    assert!(!stored.is_video);
    assert_eq!(stored.started_at, ts);
}

#[test]
fn offer_with_caller_pn_learns_lid_and_unknown_lid_never_shows_digits() {
    const LID: &str = "123456789012345@lid";
    const UNKNOWN_LID: &str = "100000000000001@lid";
    let rig = Rig::new();
    rig.events();
    let ts = 1_700_050_000;
    ingest::handle(
        &rig.core,
        &incoming_offer_event(
            "lid-offer",
            LID,
            Some(ANA),
            Some("Ana Push"),
            false,
            None,
            ts,
        ),
    );
    assert_eq!(rig.core.canonical_str(LID), ANA);
    let events = rig.events();
    let alert = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::IncomingCallRinging(alert) => Some(alert),
            _ => None,
        })
        .expect("ringing alert");
    assert_eq!(alert.caller, UserId::new(ANA));
    assert_eq!(alert.caller_name, "Ana Push");
    let contact = rig.core.contact(ANA).expect("learned contact");
    assert_eq!(contact.push_name.as_deref(), Some("Ana Push"));
    let stored = rig.store.get_call_log("lid-offer").unwrap().unwrap();
    assert_eq!(stored.peer_id, UserId::new(ANA));
    assert_eq!(stored.chat_id, Some(ChatId::new(ANA)));
    assert_eq!(stored.peer_name, "Ana Push");
    assert_eq!(
        ingest::incoming_caller_name(&rig.core, &UserId::new(UNKNOWN_LID), None),
        "Unknown caller"
    );
    assert_eq!(
        ingest::incoming_caller_name(
            &rig.core,
            &UserId::new(UNKNOWN_LID),
            Some("100000000000001")
        ),
        "Unknown caller"
    );
    assert!(ingest::is_raw_lid_text(UNKNOWN_LID, "100000000000001"));
    assert!(ingest::is_raw_lid_text(UNKNOWN_LID, ""));
    assert!(!ingest::is_raw_lid_text(ANA, "15550001111"));
    assert!(!ingest::is_raw_lid_text(UNKNOWN_LID, "Ana"));
    ingest::handle(
        &rig.core,
        &incoming_offer_event(
            "lid-unknown",
            UNKNOWN_LID,
            None,
            None,
            false,
            None,
            ts + 10,
        ),
    );
    let events = rig.events();
    let alert = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::IncomingCallRinging(alert) => Some(alert),
            _ => None,
        })
        .expect("ringing alert");
    assert_eq!(alert.caller, UserId::new(UNKNOWN_LID));
    assert_eq!(alert.caller_name, "Unknown caller");
    let stored = rig.store.get_call_log("lid-unknown").unwrap().unwrap();
    assert_eq!(stored.peer_id, UserId::new(UNKNOWN_LID));
    assert_eq!(stored.peer_name, "Unknown caller");
    assert!(!events.iter().any(|event| matches!(
        event,
        BackendEvent::Notify(payload) if payload.title.contains("100000000000001")
    )));
}

#[test]
fn offer_with_caller_username_falls_back_to_at_handle() {
    use whatsapp_rust::types::call::{CallAction, IncomingCall};
    const LID: &str = "100000000000001@lid";
    let rig = Rig::new();
    rig.events();
    let ts = 1_700_060_000;
    let from = jid::parse(LID).unwrap();
    let incoming = IncomingCall::builder()
        .from(from.clone())
        .stanza_id("stanza-username".to_owned())
        .maybe_notify(None)
        .maybe_caller_username(Some("alice".to_owned()))
        .maybe_timestamp(whatsapp_rust::Timestamp::from_secs(ts))
        .offline(false)
        .action(CallAction::Offer {
            call_id: "username-offer".to_owned(),
            call_creator: from,
            caller_pn: None,
            caller_country_code: None,
            device_class: None,
            joinable: false,
            is_video: false,
            audio: Vec::new(),
            group_jid: None,
        })
        .build();
    ingest::handle(&rig.core, &Event::IncomingCall(Box::new(incoming)));
    let events = rig.events();
    let alert = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::IncomingCallRinging(alert) => Some(alert),
            _ => None,
        })
        .expect("ringing alert");
    assert_eq!(alert.caller, UserId::new(LID));
    assert_eq!(alert.caller_name, "@alice");
    let stored = rig
        .store
        .get_call_log("username-offer")
        .unwrap()
        .unwrap();
    assert_eq!(stored.peer_id, UserId::new(LID));
    assert_eq!(stored.peer_name, "@alice");
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Notify(payload)
            if payload.title == "@alice" && !payload.title.contains("100000000000001")
    )));
}

#[test]
fn group_offer_from_group_jid_does_not_bind_creator_lid_to_caller_pn() {
    use whatsapp_rust::types::call::{CallAction, IncomingCall};
    const LID: &str = "123456789012345@lid";
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    rig.events();
    let ts = 1_700_061_000;
    let group = jid::parse(GROUP).unwrap();
    let creator = jid::parse(LID).unwrap();
    let incoming = IncomingCall::builder()
        .from(group.clone())
        .stanza_id("stanza-group".to_owned())
        .maybe_notify(None)
        .maybe_caller_username(None)
        .maybe_timestamp(whatsapp_rust::Timestamp::from_secs(ts))
        .offline(false)
        .action(CallAction::Offer {
            call_id: "group-offer".to_owned(),
            call_creator: creator,
            caller_pn: Some(jid::parse(ANA).unwrap()),
            caller_country_code: None,
            device_class: None,
            joinable: false,
            is_video: false,
            audio: Vec::new(),
            group_jid: Some(group),
        })
        .build();
    ingest::handle(&rig.core, &Event::IncomingCall(Box::new(incoming)));
    assert_eq!(rig.core.canonical_str(LID), LID);
    let events = rig.events();
    let alert = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::IncomingCallRinging(alert) => Some(alert),
            _ => None,
        })
        .expect("ringing alert");
    assert_eq!(alert.caller, UserId::new(LID));
    assert_eq!(alert.caller_name, "Unknown caller");
    assert!(alert.is_group);
    assert_eq!(alert.group_jid, Some(ChatId::new(GROUP)));
    let stored = rig.store.get_call_log("group-offer").unwrap().unwrap();
    assert_eq!(stored.peer_id, UserId::new(LID));
    assert_eq!(stored.chat_id, Some(ChatId::new(GROUP)));
    assert!(stored.is_group);
}

#[test]
fn take_all_incoming_calls_drains_pending_calls() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    rig.events();
    ingest::handle(
        &rig.core,
        &incoming_call_event("drain-1", ANA, None, false, None, 1_700_055_000),
    );
    ingest::handle(
        &rig.core,
        &incoming_call_event("drain-2", ANA, None, false, None, 1_700_055_010),
    );
    let mut call_ids = rig.core.take_all_incoming_calls();
    call_ids.sort();
    assert_eq!(call_ids, vec!["drain-1".to_owned(), "drain-2".to_owned()]);
    assert!(rig.core.get_incoming_call("drain-1").is_none());
    assert!(rig.core.get_incoming_call("drain-2").is_none());
    assert!(rig.core.take_all_incoming_calls().is_empty());
}
