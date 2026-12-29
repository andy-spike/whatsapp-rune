use super::*;
use crate::whatsapp::{notification_policy, notifications};

pub fn incoming_call_event(core: &Core, incoming: &IncomingCall) -> Vec<Signal> {
    let call_id = incoming.action.call_id().trim().to_owned();
    if call_id.is_empty() {
        return Vec::new();
    }
    match &incoming.action {
        CallAction::Offer {
            caller_pn,
            call_creator,
            ..
        } => {
            if let Some(pn) = caller_pn {
                core.learn(&incoming.from, pn);
                if call_creator.is_lid() && call_creator != &incoming.from {
                    core.learn(call_creator, pn);
                }
            }
            ring_incoming_call(core, incoming, &call_id)
        }
        CallAction::OfferNotice { .. } => ring_incoming_call(core, incoming, &call_id),
        CallAction::Terminate { reason, duration, .. } => terminate_incoming_call(
            core,
            incoming,
            &call_id,
            reason.as_deref(),
            *duration,
        ),
        CallAction::Reject { reason, .. } => {
            reject_incoming_call(core, &call_id, reason.as_deref())
        }
        _ => Vec::new(),
    }
}

fn ring_incoming_call(core: &Core, incoming: &IncomingCall, call_id: &str) -> Vec<Signal> {
    let meta = incoming_meta(core, incoming);
    if let Some(notify) = incoming
        .notify
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        && !meta.caller.as_str().is_empty()
        && !is_raw_lid_text(&incoming.from.to_non_ad_string(), notify)
        && !is_raw_lid_text(meta.caller.as_str(), notify)
    {
        core.update_contact(meta.caller.as_str(), None, Some(notify));
    }
    if is_own_user(core, meta.caller.as_str()) {
        return Vec::new();
    }
    if core.get_incoming_call(call_id).is_some() {
        return Vec::new();
    }
    let mut record = live_call_record(
        core,
        call_id.to_owned(),
        Some(&meta),
        &meta.caller,
        CallOutcome::Ongoing,
        meta.received_at,
    );
    refresh_call_record(core, &mut record);
    core.remember_incoming_call(call_id.to_owned(), incoming.clone());
    let _ = core.checked(core.store.upsert_call_log(&record));
    core.emit(BackendEvent::IncomingCallRinging(IncomingCallAlert {
        call_id: call_id.to_owned(),
        caller: meta.caller.clone(),
        caller_name: meta.caller_name.clone(),
        caller_avatar: meta.caller_avatar.clone(),
        group_jid: meta.group_jid.clone(),
        is_video: meta.is_video,
        is_group: meta.is_group,
        received_at: meta.received_at,
    }));
    let title = if meta.is_group {
        record.peer_name.clone()
    } else {
        meta.caller_name.clone()
    };
    if let Some(payload) = notifications::call_payload(
        core,
        &record.chat_target(),
        title,
        call_notification_body(meta.is_group, meta.is_video, false),
        meta.caller_avatar.clone(),
        notification_policy::NotificationEvent::CallRinging,
        format!("call-ringing-{call_id}"),
        core.effective_now(),
    ) {
        core.emit(BackendEvent::Notify(payload));
    }
    super::actions::load_call_logs(core);
    Vec::new()
}

fn terminate_incoming_call(
    core: &Core,
    incoming: &IncomingCall,
    call_id: &str,
    reason: Option<&str>,
    duration: Option<u32>,
) -> Vec<Signal> {
    let ringing = core.take_incoming_call(call_id);
    let (outcome, end_reason) = match reason {
        Some("accepted_elsewhere") => (CallOutcome::AcceptedElsewhere, "accepted_elsewhere"),
        Some("rejected_elsewhere") => (CallOutcome::RejectedElsewhere, "rejected_elsewhere"),
        Some("cancelled") => (CallOutcome::Cancelled, "cancelled"),
        _ => (CallOutcome::Missed, "missed"),
    };
    let stored = stored_call_log(core, call_id);
    let should_update = ringing.is_some()
        || stored
            .as_ref()
            .is_some_and(|record| record.outcome == CallOutcome::Ongoing);
    if !should_update {
        core.emit(BackendEvent::IncomingCallEnded {
            call_id: call_id.to_owned(),
            reason: "ended".to_owned(),
        });
        return Vec::new();
    }
    let meta = ringing
        .as_ref()
        .map(|incoming| incoming_meta(core, incoming));
    let caller = meta
        .as_ref()
        .map(|meta| meta.caller.clone())
        .unwrap_or_else(|| UserId::new(core.canonical(&incoming.from, None)));
    let timestamp = incoming
        .timestamp
        .map(|ts| normalize_call_secs(ts.as_secs()))
        .filter(|&ts| ts > 0)
        .unwrap_or_else(now);
    let mut record = stored.unwrap_or_else(|| {
        live_call_record(
            core,
            call_id.to_owned(),
            meta.as_ref(),
            &caller,
            outcome,
            timestamp,
        )
    });
    if record.started_at <= 0 {
        record.started_at = timestamp;
    }
    if record.peer_id.as_str().is_empty() {
        record.peer_id = caller;
    }
    refresh_call_record(core, &mut record);
    record.outcome = outcome;
    if matches!(
        outcome,
        CallOutcome::Connected | CallOutcome::AcceptedElsewhere
    ) {
        if let Some(duration) = duration {
            record.duration_secs = Some(duration);
        }
    } else {
        record.duration_secs = None;
    }
    let _ = core.checked(core.store.upsert_call_log(&record));
    sync_call_to_chat_message(core, &record, true);
    core.emit(BackendEvent::IncomingCallEnded {
        call_id: call_id.to_owned(),
        reason: end_reason.to_owned(),
    });
    super::actions::load_call_logs(core);
    Vec::new()
}

fn reject_incoming_call(core: &Core, call_id: &str, reason: Option<&str>) -> Vec<Signal> {
    if matches!(reason, Some("busy" | "enc")) {
        return Vec::new();
    }
    let Some(ringing) = core.get_incoming_call(call_id) else {
        return Vec::new();
    };
    if incoming_meta(core, &ringing).is_group {
        return Vec::new();
    }
    let _ = core.take_incoming_call(call_id);
    if let Some(mut record) = stored_call_log(core, call_id)
        .filter(|record| record.outcome == CallOutcome::Ongoing)
    {
        record.outcome = CallOutcome::Declined;
        record.duration_secs = None;
        refresh_call_record(core, &mut record);
        let _ = core.checked(core.store.upsert_call_log(&record));
        sync_call_to_chat_message(core, &record, true);
    }
    core.emit(BackendEvent::IncomingCallEnded {
        call_id: call_id.to_owned(),
        reason: "declined".to_owned(),
    });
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
    sync_call_to_chat_message(core, &record, true);
    core.emit(BackendEvent::IncomingCallEnded {
        call_id: missed.call_id.clone(),
        reason: "missed".to_owned(),
    });
    if let Some(payload) = notifications::call_payload(
        core,
        &record.chat_target(),
        record.peer_name.clone(),
        call_notification_body(record.is_group, record.is_video, true),
        record_avatar_path(core, &record),
        notification_policy::NotificationEvent::MissedCall,
        format!("call-missed-{}", missed.call_id),
        core.effective_now(),
    ) {
        core.emit(BackendEvent::Notify(payload));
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
        CallOutcome::AcceptedElsewhere
    } else {
        CallOutcome::RejectedElsewhere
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
    if !accepted {
        record.duration_secs = None;
    }
    let _ = core.checked(core.store.upsert_call_log(&record));
    sync_call_to_chat_message(core, &record, true);
    core.emit(BackendEvent::IncomingCallEnded {
        call_id: ended.call_id.clone(),
        reason: reason.to_owned(),
    });
    super::actions::load_call_logs(core);
    Vec::new()
}
