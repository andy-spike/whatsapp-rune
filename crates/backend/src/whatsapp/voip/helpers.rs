use super::*;

use crate::domain::{CallOutcome, CallRecord};

pub(super) struct DropAction<T, F: FnOnce(T)> {
    inner: Option<(T, F)>,
}

impl<T, F: FnOnce(T)> DropAction<T, F> {
    pub(super) fn new(value: T, on_drop: F) -> Self {
        Self {
            inner: Some((value, on_drop)),
        }
    }

    pub(super) fn get(&self) -> &T {
        &self.inner.as_ref().expect("guard value active").0
    }

    pub(super) fn take(mut self) -> T {
        self.inner.take().expect("guard value active").0
    }
}

impl<T, F: FnOnce(T)> Drop for DropAction<T, F> {
    fn drop(&mut self) {
        if let Some((value, on_drop)) = self.inner.take() {
            on_drop(value);
        }
    }
}

pub(super) fn spawn_terminate_call(handle: CallHandle) {
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        rt.spawn(async move {
            let _ = handle.terminate().await;
        });
    }
}

pub(super) type CallHandleGuard = DropAction<CallHandle, fn(CallHandle)>;

pub(super) fn guard_call_handle(handle: CallHandle) -> CallHandleGuard {
    DropAction::new(handle, spawn_terminate_call)
}

pub(super) async fn open_audio_async(
    audio: Arc<dyn VoipAudioOpener>,
) -> Result<Box<dyn VoipAudioIo>, String> {
    let result = tokio::task::spawn_blocking(move || audio.open())
        .await
        .map_err(|_| "Couldn't start call audio. Check your microphone and speakers.".to_owned())?;
    result.map_err(|error| {
        tracing::warn!(%error, "could not start call audio");
        "Couldn't start call audio. Check your microphone and speakers.".to_owned()
    })
}

pub(super) fn stop_optional_media_inline(
    video: Option<Box<dyn VoipVideoIo>>,
    bridge: Option<Box<dyn VoipAudioIo>>,
) {
    if let Some(io) = video {
        io.stop();
    }
    if let Some(bridge) = bridge {
        bridge.stop();
    }
}

pub(super) fn spawn_stop_optional_media(
    video: Option<Box<dyn VoipVideoIo>>,
    bridge: Option<Box<dyn VoipAudioIo>>,
) -> Option<tokio::task::JoinHandle<()>> {
    if video.is_none() && bridge.is_none() {
        return None;
    }
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        Some(rt.spawn_blocking(move || stop_optional_media_inline(video, bridge)))
    } else {
        stop_optional_media_inline(video, bridge);
        None
    }
}

pub(super) async fn stop_optional_media_async(
    video: Option<Box<dyn VoipVideoIo>>,
    bridge: Option<Box<dyn VoipAudioIo>>,
) {
    if video.is_none() && bridge.is_none() {
        return;
    }
    let _ = tokio::task::spawn_blocking(move || stop_optional_media_inline(video, bridge)).await;
}

pub(super) fn spawn_stop_media(
    video: ActiveVideo,
    bridge: Box<dyn VoipAudioIo>,
) -> Option<tokio::task::JoinHandle<()>> {
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        Some(rt.spawn_blocking(move || {
            video.stop();
            bridge.stop();
        }))
    } else {
        video.stop();
        bridge.stop();
        None
    }
}

pub(super) struct MediaCleanupGuard {
    bridge: Option<Box<dyn VoipAudioIo>>,
    video: Option<Box<dyn VoipVideoIo>>,
}

impl MediaCleanupGuard {
    pub(super) fn new(bridge: Box<dyn VoipAudioIo>) -> Self {
        Self {
            bridge: Some(bridge),
            video: None,
        }
    }

    pub(super) fn set_video(&mut self, video: Box<dyn VoipVideoIo>) {
        self.video = Some(video);
    }

    pub(super) fn bridge(&self) -> &dyn VoipAudioIo {
        self.bridge.as_deref().expect("media bridge active")
    }

    pub(super) fn video(&self) -> Option<&dyn VoipVideoIo> {
        self.video.as_deref()
    }

    pub(super) fn take_video(&mut self) -> Option<Box<dyn VoipVideoIo>> {
        self.video.take()
    }

    pub(super) fn take(mut self) -> (Box<dyn VoipAudioIo>, Option<Box<dyn VoipVideoIo>>) {
        let bridge = self.bridge.take().expect("media bridge active");
        let video = self.video.take();
        (bridge, video)
    }

    pub(super) async fn stop(mut self) {
        let bridge = self.bridge.take();
        let video = self.video.take();
        stop_optional_media_async(video, bridge).await;
    }
}

impl Drop for MediaCleanupGuard {
    fn drop(&mut self) {
        let bridge = self.bridge.take();
        let video = self.video.take();
        if bridge.is_some() || video.is_some() {
            spawn_stop_optional_media(video, bridge);
        }
    }
}

pub(super) fn spawn_starting_call(
    core: Arc<Core>,
    inner: Arc<Mutex<VoipInner>>,
    seq: u64,
    cancelled_toast: Option<&'static str>,
    clear_active_on_cancel_or_error: bool,
    work: impl std::future::Future<Output = Result<(), String>> + Send + 'static,
) {
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
    {
        let mut inner_guard = lock_voip(&inner);
        if !matches!(
            inner_guard.slot.phase(),
            CallSlotState::Starting { seq: active } if active == seq
        ) {
            drop(inner_guard);
            if clear_active_on_cancel_or_error {
                core.emit(BackendEvent::ActiveCallUpdated(None));
            }
            return;
        }
        inner_guard.arm_cancel(seq, cancel_tx);
    }
    tokio::spawn(async move {
        let outcome = tokio::select! {
            _ = cancel_rx => None,
            result = work => Some(result),
        };
        {
            let mut guard = lock_voip(&inner);
            guard.disarm_cancel(seq);
        }
        match outcome {
            Some(Ok(())) => {}
            Some(Err(message)) => {
                release_starting(&inner, seq);
                if clear_active_on_cancel_or_error {
                    core.emit(BackendEvent::ActiveCallUpdated(None));
                }
                toast(&core, message, true);
            }
            None => {
                release_starting(&inner, seq);
                if clear_active_on_cancel_or_error {
                    core.emit(BackendEvent::ActiveCallUpdated(None));
                }
                if let Some(message) = cancelled_toast {
                    toast(&core, message, false);
                }
            }
        }
    });
}

pub(super) fn record_finished_call(core: &Core, active: &ActiveCall, local_hangup: bool) {
    record_finished_call_fields(
        core,
        &active.state,
        active.direction,
        active.started_at,
        active.epoch,
        local_hangup,
    );
}

pub(super) fn record_finished_call_fields(
    core: &Core,
    state: &ActiveCallState,
    direction: CallDirection,
    started_at: i64,
    epoch: u64,
    local_hangup: bool,
) {
    if core.is_fenced(epoch) {
        return;
    }
    let Some(chat_id) = state.peer_chat.clone() else {
        return;
    };
    let call_id = state.call_id.trim().to_owned();
    if call_id.is_empty() {
        return;
    }
    let (outcome, duration_secs) = if let Some(connected_at) = state.connected_at {
        (
            CallOutcome::Connected,
            Some(now().saturating_sub(connected_at).max(0) as u32),
        )
    } else if direction == CallDirection::Outgoing {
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
    let record = {
        let _guard = crate::whatsapp::core::lock(&core.writes);
        if core.is_fenced(epoch) {
            return;
        }
        let existing = crate::whatsapp::ingest::stored_call_log(core, &call_id);
        let mut record = existing.unwrap_or_else(|| {
            let peer_id = if state.is_group {
                state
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
                peer_name: state.title.clone(),
                chat_id: Some(chat_id.clone()),
                direction,
                is_video: state.is_video,
                is_group: state.is_group,
                outcome,
                started_at,
                duration_secs,
                participants: state
                    .participants
                    .iter()
                    .map(|participant| participant.user_id.clone())
                    .collect(),
            }
        });
        record.chat_id = Some(chat_id);
        if record.started_at <= 0 {
            record.started_at = started_at;
        }
        if record.peer_name.trim().is_empty() {
            record.peer_name = state.title.clone();
        }
        record.is_video = record.is_video || state.is_video;
        record.is_group = record.is_group || state.is_group;
        record.outcome = outcome;
        record.duration_secs = duration_secs;
        if core.checked(core.store.upsert_call_log(&record)).is_none() {
            return;
        }
        record
    };
    if core.is_fenced(epoch) {
        return;
    }
    crate::whatsapp::actions::load_call_logs(core);
    if core.is_fenced(epoch) {
        return;
    }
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
    inner.disarm_cancel(seq);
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
    let group = handle.group_state();
    let participants = map_snapshot_participants(core, &snapshot, group.as_ref());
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
