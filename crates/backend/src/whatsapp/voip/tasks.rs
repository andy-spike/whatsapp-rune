use super::*;

pub(super) async fn start_voice_call_task(
    core: &Arc<Core>,
    client: &Arc<Client>,
    chat: &ChatId,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    audio: Arc<dyn VoipAudioOpener>,
) -> Result<(), String> {
    let jid = jid_of(chat.as_str())?;
    let is_group = jid::kind_of(chat.as_str()) == ChatKind::Group;
    let title = chat_title(core, chat);
    let bridge = audio.open().map_err(|error| {
        tracing::warn!(%error, "could not start call audio");
        "Couldn't start call audio. Check your microphone and speakers.".to_owned()
    })?;
    let source = bridge.source();
    let sink = bridge.sink();
    let started_at = now();
    let started = if is_group {
        client
            .voip()
            .group_call_by_id(&jid)
            .audio_opus(source, sink)
            .start()
            .await
    } else {
        client
            .voip()
            .call(&jid)
            .audio_opus(source, sink)
            .start()
            .await
    };
    match started {
        Ok(handle) => {
            let (_, snapshot_title, participants) = snapshot_meta(core, &handle);
            let state = ActiveCallState {
                call_id: handle.call_id().to_owned(),
                peer_chat: Some(chat.clone()),
                title: snapshot_title.unwrap_or(title),
                is_group,
                is_video: false,
                phase: CallPhaseUi::Dialing,
                connected_at: None,
                muted: false,
                speaker_muted: false,
                participants,
                call_link_url: None,
            };
            install_active(
                core,
                inner,
                seq,
                state,
                handle,
                bridge,
                started_at,
                CallDirection::Outgoing,
            );
            Ok(())
        }
        Err(error) => {
            bridge.stop();
            tracing::warn!(%error, "could not start call");
            Err("Couldn't start the call. Check your connection and try again.".to_owned())
        }
    }
}

pub(super) async fn accept_call_task(
    core: &Arc<Core>,
    client: &Arc<Client>,
    incoming: IncomingCall,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    audio: Arc<dyn VoipAudioOpener>,
) -> Result<(), String> {
    let (call_id, is_video, is_group, peer_chat, title) = incoming_metadata(core, &incoming);
    if call_id.is_empty() {
        return Err("That call is no longer available".to_owned());
    }
    let bridge = audio.open().map_err(|error| {
        tracing::warn!(%error, "could not start call audio");
        "Couldn't start call audio. Check your microphone and speakers.".to_owned()
    })?;
    let source = bridge.source();
    let sink = bridge.sink();
    let started_at = now();
    let started = {
        let voip = client.voip();
        voip.accept(&incoming)
            .audio_opus(source, sink)
            .start()
            .await
    };
    match started {
        Ok(handle) => {
            let (_, snapshot_title, participants) = snapshot_meta(core, &handle);
            let state = ActiveCallState {
                call_id: if handle.call_id().is_empty() {
                    call_id
                } else {
                    handle.call_id().to_owned()
                },
                peer_chat,
                title: snapshot_title.unwrap_or(title),
                is_group,
                is_video,
                phase: CallPhaseUi::Connecting,
                connected_at: None,
                muted: false,
                speaker_muted: false,
                participants,
                call_link_url: None,
            };
            install_active(
                core,
                inner,
                seq,
                state,
                handle,
                bridge,
                started_at,
                CallDirection::Incoming,
            );
            Ok(())
        }
        Err(error) => {
            bridge.stop();
            tracing::warn!(%error, "could not answer call");
            Err("Couldn't answer the call.".to_owned())
        }
    }
}

pub(super) async fn join_call_link_task(
    core: &Arc<Core>,
    client: &Arc<Client>,
    token: String,
    link_url: String,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    audio: Arc<dyn VoipAudioOpener>,
) -> Result<(), String> {
    let bridge = audio.open().map_err(|error| {
        tracing::warn!(%error, "could not start call audio");
        "Couldn't start call audio. Check your microphone and speakers.".to_owned()
    })?;
    let source = bridge.source();
    let sink = bridge.sink();
    let started_at = now();
    let started = client
        .voip()
        .call_link(&token, CallLinkMedia::Audio)
        .audio_opus(source, sink)
        .start()
        .await;
    match started {
        Ok(handle) => {
            let (snapshot_chat, snapshot_title, participants) = snapshot_meta(core, &handle);
            let state = ActiveCallState {
                call_id: handle.call_id().to_owned(),
                peer_chat: snapshot_chat,
                title: snapshot_title.unwrap_or_else(|| "Call link".to_owned()),
                is_group: true,
                is_video: false,
                phase: CallPhaseUi::Connecting,
                connected_at: None,
                muted: false,
                speaker_muted: false,
                participants,
                call_link_url: Some(link_url),
            };
            install_active(
                core,
                inner,
                seq,
                state,
                handle,
                bridge,
                started_at,
                CallDirection::Outgoing,
            );
            Ok(())
        }
        Err(error) => {
            bridge.stop();
            tracing::warn!(%error, "could not join call link");
            Err("Couldn't join the call. Check your connection and try again.".to_owned())
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn install_active(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    state: ActiveCallState,
    handle: CallHandle,
    bridge: Box<dyn VoipAudioIo>,
    started_at: i64,
    direction: CallDirection,
) {
    let events = handle.take_events();
    let pump_handle = handle.clone();
    {
        let mut inner_guard = lock_voip(inner);
        let (next, effects) =
            step_call_slot(inner_guard.slot.phase(), CallSlotEvent::Install { seq });
        if !matches!(next, CallSlotState::Active { seq: active } if active == seq)
            || !effects
                .iter()
                .any(|effect| matches!(effect, CallSlotEffect::Installed))
        {
            return;
        }
        let phase = CallPhaseMachine::from_state(&state);
        inner_guard.slot = CallSlot::Active(Box::new(ActiveCall {
            state: state.clone(),
            phase,
            handle,
            bridge,
            pump: None,
            seq,
            started_at,
            direction,
        }));
    }
    core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
    let pump = tokio::spawn(run_call_pump(
        events,
        pump_handle,
        seq,
        inner.clone(),
        core.clone(),
    ));
    let mut inner_guard = lock_voip(inner);
    match &mut inner_guard.slot {
        CallSlot::Active(active) if active.seq == seq => active.pump = Some(pump),
        _ => pump.abort(),
    }
}

pub(super) fn update_active_state(
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    change: impl FnOnce(&mut ActiveCallState) -> bool,
) -> Option<ActiveCallState> {
    let mut inner = lock_voip(inner);
    let CallSlot::Active(active) = &mut inner.slot else {
        return None;
    };
    if active.seq != seq {
        return None;
    }
    change(&mut active.state).then(|| active.state.clone())
}

fn apply_phase_event(
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    event: CallPhaseEvent,
    now: i64,
) -> Option<ActiveCallState> {
    let mut inner = lock_voip(inner);
    let CallSlot::Active(active) = &mut inner.slot else {
        return None;
    };
    if active.seq != seq {
        return None;
    }
    let (next, effects) = step_call_phase(active.phase, event, now);
    if !effects
        .iter()
        .any(|effect| matches!(effect, CallPhaseEffect::Publish))
    {
        return None;
    }
    active.phase = next;
    next.apply_to_state(&mut active.state);
    Some(active.state.clone())
}

pub(super) fn sync_call_phase(
    handle: &CallHandle,
    seq: u64,
    inner: &Arc<Mutex<VoipInner>>,
    core: &Arc<Core>,
) {
    if let Some(state) =
        apply_phase_event(inner, seq, CallPhaseEvent::Remote(handle.phase()), now())
    {
        core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
    }
}

pub(super) fn apply_call_event(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    event: CallEvent,
) {
    match event {
        CallEvent::MediaConnected => {
            if let Some(state) =
                apply_phase_event(inner, seq, CallPhaseEvent::MediaConnected, now())
            {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
        }
        CallEvent::GroupUpdated(update) => {
            let participants = map_participants(core, &update);
            let state = update_active_state(inner, seq, move |state| {
                if state.participants == participants {
                    false
                } else {
                    state.participants = participants;
                    true
                }
            });
            if let Some(state) = state {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
        }
        _ => {}
    }
}

pub(super) fn finish_call(
    inner: &Arc<Mutex<VoipInner>>,
    core: &Arc<Core>,
    seq: u64,
    toast_message: Option<String>,
    local_hangup: bool,
) {
    let active = {
        let mut guard = lock_voip(inner);
        let (next, effects) = step_call_slot(guard.slot.phase(), CallSlotEvent::Finish { seq });
        apply_call_slot_transition(&mut guard.slot, next, &effects)
    };
    let Some(active) = active else {
        return;
    };
    record_finished_call(core, &active, local_hangup);
    let ActiveCall { bridge, .. } = active;
    bridge.stop();
    core.emit(BackendEvent::ActiveCallUpdated(None));
    if let Some(message) = toast_message {
        toast(core, message, false);
    }
}
