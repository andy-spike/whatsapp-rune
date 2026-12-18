use super::*;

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
    input
        .trim()
        .starts_with("https://call.whatsapp.com/video/")
}

pub(super) fn chat_title_opt(core: &Core, chat: &ChatId) -> Option<String> {
    core.get_chat(chat)
        .map(|summary| summary.title)
        .filter(|title| !title.trim().is_empty())
}

pub(super) fn chat_title(core: &Core, chat: &ChatId) -> String {
    chat_title_opt(core, chat).unwrap_or_else(|| jid::fallback_name(chat.as_str()))
}

pub(super) fn participant_name(core: &Core, user_id: &UserId) -> String {
    let id = user_id.as_str();
    if core.own().is(id) {
        return "You".to_owned();
    }
    core.contact(id)
        .map(|contact| contact.display_name())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| core.name_of(id))
}

pub(super) fn map_participants(core: &Core, update: &GroupCallUpdate) -> Vec<ActiveCallParticipant> {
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
        MediaCloseReason::SendFailed(error) | MediaCloseReason::SetupFailed(error) => {
            format!("Call ended: {error}")
        }
        _ => "Call ended".to_owned(),
    }
}

pub(super) fn incoming_metadata(
    core: &Core,
    incoming: &IncomingCall,
) -> (String, bool, bool, Option<ChatId>, String) {
    let (call_id, is_video, group_jid, caller_pn) = match &incoming.action {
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
        ),
        _ => (
            incoming.action.call_id().to_owned(),
            false,
            None,
            None,
        ),
    };
    let group_jid = group_jid.or_else(|| {
        incoming
            .group
            .as_ref()
            .and_then(|group| group.group_jid.clone())
    });
    let is_group = incoming.group.is_some() || group_jid.is_some();
    let peer_chat = if let Some(group) = group_jid.as_ref() {
        Some(ChatId::new(core.canonical(group, None)))
    } else {
        Some(ChatId::new(
            core.canonical(&incoming.from, caller_pn.as_ref()),
        ))
    };
    let title = if is_group {
        peer_chat
            .as_ref()
            .and_then(|chat| chat_title_opt(core, chat))
            .unwrap_or_else(|| "Group call".to_owned())
    } else {
        incoming
            .notify
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                peer_chat
                    .as_ref()
                    .map(|chat| core.name_of(chat.as_str()))
                    .unwrap_or_else(|| "Unknown".to_owned())
            })
    };
    (call_id, is_video, is_group, peer_chat, title)
}
