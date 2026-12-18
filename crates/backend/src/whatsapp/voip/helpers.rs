use super::*;

use crate::domain::{CallOutcome, CallRecord};

pub(super) fn record_finished_call(core: &Core, active: &ActiveCall, local_hangup: bool) {
    let Some(chat_id) = active.state.peer_chat.clone() else {
        return;
    };
    let call_id = active.state.call_id.trim().to_owned();
    if call_id.is_empty() {
        return;
    }
    let (outcome, duration_secs) = if let Some(connected_at) = active.state.connected_at {
        (
            CallOutcome::Connected,
            Some(now().saturating_sub(connected_at).max(0) as u32),
        )
    } else if active.direction == CallDirection::Outgoing {
        (
            if local_hangup {
                CallOutcome::Cancelled
            } else {
                CallOutcome::Missed
            },
            None,
        )
    } else {
        (CallOutcome::Missed, None)
    };
    let existing = crate::whatsapp::ingest::stored_call_log(core, &call_id);
    let mut record = existing.unwrap_or_else(|| {
        let peer_id = if active.state.is_group {
            active
                .state
                .participants
                .iter()
                .find(|participant| !core.own().is(participant.user_id.as_str()))
                .map(|participant| participant.user_id.clone())
                .unwrap_or_else(|| UserId::new(chat_id.as_str()))
        } else {
            UserId::new(chat_id.as_str())
        };
        CallRecord {
            call_id: call_id.clone(),
            peer_id,
            peer_name: active.state.title.clone(),
            chat_id: Some(chat_id.clone()),
            direction: active.direction,
            is_video: active.state.is_video,
            is_group: active.state.is_group,
            outcome,
            started_at: active.started_at,
            duration_secs,
            participants: active
                .state
                .participants
                .iter()
                .map(|participant| participant.user_id.clone())
                .collect(),
        }
    });
    record.chat_id = Some(chat_id);
    if record.started_at <= 0 {
        record.started_at = active.started_at;
    }
    if record.peer_name.trim().is_empty() {
        record.peer_name = active.state.title.clone();
    }
    record.is_video = record.is_video || active.state.is_video;
    record.is_group = record.is_group || active.state.is_group;
    record.outcome = outcome;
    record.duration_secs = duration_secs;
    let _ = core.checked(core.store.upsert_call_log(&record));
    crate::whatsapp::actions::load_call_logs(core);
    crate::whatsapp::ingest::sync_call_to_chat_message(core, &record, true);
}

pub(super) fn lock_voip(inner: &Mutex<VoipInner>) -> MutexGuard<'_, VoipInner> {
    inner.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn online_client(core: &Core, client: &Option<Arc<Client>>) -> Option<Arc<Client>> {
    match client
        .as_ref()
        .filter(|client| client.is_socket_connected())
        .cloned()
    {
        Some(client) => Some(client),
        None => {
            toast(core, "Connect to WhatsApp before starting a call", true);
            None
        }
    }
}

pub(super) fn toast(core: &Core, message: impl Into<String>, is_error: bool) {
    core.emit(BackendEvent::Toast {
        message: message.into(),
        is_error,
    });
}

pub(super) fn release_starting(inner: &Arc<Mutex<VoipInner>>, seq: u64) {
    let mut inner = lock_voip(inner);
    let (next, effects) = step_call_slot(inner.slot.phase(), CallSlotEvent::Release { seq });
    if effects
        .iter()
        .any(|effect| matches!(effect, CallSlotEffect::Released))
    {
        apply_call_slot_transition(&mut inner.slot, next, &[]);
    }
}

pub(super) fn is_video_call_link(input: &str) -> bool {
    input.trim().starts_with("https://call.whatsapp.com/video/")
}

pub(super) fn chat_title_opt(core: &Core, chat: &ChatId) -> Option<String> {
    core.get_chat(chat)
        .map(|summary| summary.title)
        .filter(|title| {
            !title.trim().is_empty()
                && !crate::whatsapp::ingest::is_raw_lid_text(chat.as_str(), title)
        })
}

pub(super) fn chat_title(core: &Core, chat: &ChatId) -> String {
    let canonical = ChatId::new(core.canonical_str(chat.as_str()));
    if let Some(title) =
        chat_title_opt(core, chat).or_else(|| chat_title_opt(core, &canonical))
    {
        return title;
    }
    if jid::kind_of(canonical.as_str()) == ChatKind::Group {
        return "Group".to_owned();
    }
    crate::whatsapp::ingest::incoming_caller_name(core, &UserId::new(canonical.as_str()), None)
}

pub(super) fn participant_name(core: &Core, user_id: &UserId) -> String {
    let id = user_id.as_str();
    if core.own().is(id) {
        return "You".to_owned();
    }
    let canonical = core.canonical_str(id);
    if core.own().is(&canonical) {
        return "You".to_owned();
    }
    crate::whatsapp::ingest::incoming_caller_name(core, user_id, None)
}

pub(super) fn map_participants(
    core: &Core,
    update: &GroupCallUpdate,
) -> Vec<ActiveCallParticipant> {
    update
        .participants
        .iter()
        .map(|participant| {
            let user_id = UserId::new(core.canonical(&participant.jid, participant.pn.as_ref()));
            let name = participant_name(core, &user_id);
            ActiveCallParticipant {
                user_id,
                name,
                muted: false,
                connected: participant.is_connected(),
            }
        })
        .collect()
}

pub(super) fn snapshot_meta(
    core: &Core,
    handle: &CallHandle,
) -> (Option<ChatId>, Option<String>, Vec<ActiveCallParticipant>) {
    let Some(snapshot) = handle
        .group_state()
        .and_then(|state| state.snapshot().cloned())
    else {
        return (None, None, Vec::new());
    };
    let chat = snapshot
        .group_jid
        .as_ref()
        .map(|jid| ChatId::new(core.canonical(jid, None)));
    let title = chat.as_ref().and_then(|chat| chat_title_opt(core, chat));
    let participants = map_participants(core, &snapshot);
    (chat, title, participants)
}

pub(super) fn close_reason_toast(reason: &MediaCloseReason) -> String {
    match reason {
        MediaCloseReason::Local => "Call ended".to_owned(),
        MediaCloseReason::RelayDisconnected => "Call ended: connection lost".to_owned(),
        MediaCloseReason::SendFailed(error) => {
            tracing::warn!(%error, "call media send failed");
            "Call ended: connection lost".to_owned()
        }
        MediaCloseReason::SetupFailed(error) => {
            tracing::warn!(%error, "call media setup failed");
            "Call ended: couldn't connect the call".to_owned()
        }
        _ => "Call ended".to_owned(),
    }
}

pub(super) fn incoming_metadata(
    core: &Core,
    incoming: &IncomingCall,
) -> (String, bool, bool, Option<ChatId>, String) {
    let (call_id, is_video, group_jid, caller_pn, action_is_group) = match &incoming.action {
        CallAction::Offer {
            call_id,
            is_video,
            group_jid,
            caller_pn,
            ..
        } => (
            call_id.clone(),
            *is_video,
            group_jid.clone(),
            caller_pn.clone(),
            group_jid.is_some(),
        ),
        CallAction::OfferNotice {
            call_id,
            is_video,
            is_group,
            ..
        } => (call_id.clone(), *is_video, None, None, *is_group),
        _ => (
            incoming.action.call_id().to_owned(),
            false,
            None,
            None,
            false,
        ),
    };
    let group_jid = group_jid.or_else(|| {
        incoming
            .group
            .as_ref()
            .and_then(|group| group.group_jid.clone())
    });
    let is_group = action_is_group || incoming.group.is_some() || group_jid.is_some();
    let caller = UserId::new(core.canonical(&incoming.from, caller_pn.as_ref()));
    let peer_chat = if is_group {
        group_jid
            .as_ref()
            .map(|group| ChatId::new(core.canonical(group, None)))
    } else {
        Some(ChatId::new(caller.as_str()))
    };
    let title = if is_group {
        peer_chat
            .as_ref()
            .and_then(|chat| chat_title_opt(core, chat))
            .unwrap_or_else(|| "Group call".to_owned())
    } else {
        crate::whatsapp::ingest::incoming_caller_name(
            core,
            &caller,
            incoming.notify.as_deref(),
        )
    };
    (call_id, is_video, is_group, peer_chat, title)
}
