use super::*;

pub fn incoming_call_event(core: &Core, incoming: &IncomingCall) -> Vec<Signal> {
    let call_id = incoming.action.call_id().trim().to_owned();
    if call_id.is_empty() {
        return Vec::new();
    }
    let meta = incoming_meta(core, incoming);
    let mut record = live_call_record(
        core,
        call_id.clone(),
        Some(&meta),
        &meta.caller,
        CallOutcome::Ongoing,
        meta.received_at,
    );
    refresh_call_record(core, &mut record);
    core.remember_incoming_call(call_id.clone(), incoming.clone());
    let _ = core.checked(core.store.upsert_call_log(&record));
    core.emit(BackendEvent::IncomingCallRinging(IncomingCallAlert {
        call_id: call_id.clone(),
        caller: meta.caller.clone(),
        caller_name: meta.caller_name.clone(),
        caller_avatar: meta.caller_avatar.clone(),
        group_jid: meta.group_jid.clone(),
        is_video: meta.is_video,
        is_group: meta.is_group,
        received_at: meta.received_at,
    }));
    if core.settings().notifications_enabled {
        core.emit(BackendEvent::Notify(NotificationPayload {
            chat_id: record.chat_target(),
            message_id: MessageId::new(format!("call-ringing-{call_id}")),
            title: if meta.is_group {
                record.peer_name.clone()
            } else {
                meta.caller_name.clone()
            },
            body: call_notification_body(meta.is_group, meta.is_video, false),
            avatar_path: meta.caller_avatar.clone(),
        }));
    }
    super::actions::load_call_logs(core);
    Vec::new()
}

pub fn missed_call_event(core: &Core, missed: &MissedCall) -> Vec<Signal> {
    let ended = core.take_incoming_call(&missed.call_id);
    let meta = ended.as_ref().map(|incoming| incoming_meta(core, incoming));
    let caller = meta
        .as_ref()
        .map(|meta| meta.caller.clone())
        .unwrap_or_else(|| UserId::new(core.canonical(&missed.from, None)));
    let ended_ts = normalize_call_secs(missed.timestamp.as_secs()).max(0);
    let mut record = stored_call_log(core, &missed.call_id).unwrap_or_else(|| {
        live_call_record(
            core,
            missed.call_id.clone(),
            meta.as_ref(),
            &caller,
            CallOutcome::Missed,
            ended_ts,
        )
    });
    if record.started_at <= 0 {
        record.started_at = if ended_ts > 0 { ended_ts } else { now() };
    }
    if record.peer_id.as_str().is_empty() {
        record.peer_id = caller;
    }
    refresh_call_record(core, &mut record);
    record.outcome = CallOutcome::Missed;
    record.duration_secs = None;
    let _ = core.checked(core.store.upsert_call_log(&record));
    core.emit(BackendEvent::IncomingCallEnded {
        call_id: missed.call_id.clone(),
        reason: "missed".to_owned(),
    });
    if core.settings().notifications_enabled {
        core.emit(BackendEvent::Notify(NotificationPayload {
            chat_id: record.chat_target(),
            message_id: MessageId::new(format!("call-missed-{}", missed.call_id)),
            title: record.peer_name.clone(),
            body: call_notification_body(record.is_group, record.is_video, true),
            avatar_path: record_avatar_path(core, &record),
        }));
    }
    super::actions::load_call_logs(core);
    Vec::new()
}

pub fn call_ended_elsewhere_event(core: &Core, ended: &CallEndedElsewhere) -> Vec<Signal> {
    let ringing = core.take_incoming_call(&ended.call_id);
    let meta = ringing
        .as_ref()
        .map(|incoming| incoming_meta(core, incoming));
    let caller = meta
        .as_ref()
        .map(|meta| meta.caller.clone())
        .unwrap_or_else(|| UserId::new(core.canonical(&ended.from, None)));
    let accepted = ended.outcome == ElsewhereOutcome::Accepted;
    let outcome = if accepted {
        CallOutcome::Connected
    } else {
        CallOutcome::Declined
    };
    let reason = if accepted {
        "accepted_elsewhere"
    } else {
        "rejected_elsewhere"
    };
    let ended_ts = normalize_call_secs(ended.timestamp.as_secs()).max(0);
    let mut record = stored_call_log(core, &ended.call_id).unwrap_or_else(|| {
        live_call_record(
            core,
            ended.call_id.clone(),
            meta.as_ref(),
            &caller,
            outcome,
            ended_ts,
        )
    });
    if record.started_at <= 0 {
        record.started_at = if ended_ts > 0 { ended_ts } else { now() };
    }
    if record.peer_id.as_str().is_empty() {
        record.peer_id = caller;
    }
    refresh_call_record(core, &mut record);
    record.outcome = outcome;
    if outcome == CallOutcome::Declined {
        record.duration_secs = None;
    }
    let _ = core.checked(core.store.upsert_call_log(&record));
    core.emit(BackendEvent::IncomingCallEnded {
        call_id: ended.call_id.clone(),
        reason: reason.to_owned(),
    });
    super::actions::load_call_logs(core);
    Vec::new()
}
