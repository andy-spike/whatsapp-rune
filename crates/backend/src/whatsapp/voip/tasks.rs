use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OutgoingCallKind {
    Voice,
    Video,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn start_outgoing_call_task(
    core: &Arc<Core>,
    client: &Arc<Client>,
    chat: &ChatId,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    epoch: u64,
    audio: Arc<dyn VoipAudioOpener>,
    video: Arc<dyn VoipVideoOpener>,
    kind: OutgoingCallKind,
) -> Result<(), String> {
    let jid = jid_of(chat.as_str())?;
    let is_group = jid::kind_of(chat.as_str()) == ChatKind::Group;
    let title = chat_title(core, chat);
    let bridge = open_audio_async(audio).await?;
    let mut media = MediaCleanupGuard::new(bridge);
    let (video_failures, video_failures_rx) =
        whatsapp_rust::async_channel::bounded::<VoipVideoError>(8);
    let mut video_state = VideoState::Off;
    let mut is_video_call = false;
    if matches!(kind, OutgoingCallKind::Video) {
        match open_call_video_async(core, &video, Some(video_failures.clone())).await {
            Ok(io) => {
                media.set_video(io);
                video_state = VideoState::On(PeerVideo::On);
                is_video_call = true;
            }
            Err(message) => {
                video_state = VideoState::Failed(PeerVideo::Off);
                toast(
                    core,
                    format!("{message} Calling with voice instead."),
                    true,
                );
            }
        }
    }
    let source = media.bridge().source();
    let sink = media.bridge().sink();
    let started_at = core.effective_now();
    let started = match (is_group, media.video()) {
        (true, Some(io)) => {
            client
                .voip()
                .group_call_by_id(&jid)
                .audio_opus(source.clone(), sink.clone())
                .video(io.source(), io.sink())
                .start()
                .await
        }
        (true, None) => {
            client
                .voip()
                .group_call_by_id(&jid)
                .audio_opus(source.clone(), sink.clone())
                .start()
                .await
        }
        (false, Some(io)) => {
            client
                .voip()
                .call(&jid)
                .audio_opus(source.clone(), sink.clone())
                .video(io.source(), io.sink())
                .start()
                .await
        }
        (false, None) => {
            client
                .voip()
                .call(&jid)
                .audio_opus(source.clone(), sink.clone())
                .start()
                .await
        }
    };
    match started {
        Ok(handle) => {
            let handle = guard_call_handle(handle);
            let (_, snapshot_title, participants) = snapshot_meta(core, handle.get());
            let camera_on = media.video().is_some() && matches!(video_state, VideoState::On(_));
            let state = ActiveCallState {
                call_id: handle.get().call_id().to_owned(),
                peer_chat: Some(chat.clone()),
                title: snapshot_title.unwrap_or(title),
                is_group,
                is_video: is_video_call,
                phase: CallPhaseUi::Dialing,
                connected_at: None,
                muted: false,
                speaker_muted: false,
                participants,
                hand_raised: false,
                waiting_room: waiting_room_from_handle(core, handle.get()),
                call_link_url: None,
                video: video_state.to_domain(),
                video_prompt: 0,
                local_video_state: initial_local_video(camera_on).to_domain(),
                remote_screen_share: None,
            };
            let (bridge, video_io) = media.take();
            install_active(
                core,
                inner,
                seq,
                epoch,
                state,
                handle.take(),
                bridge,
                video_io,
                video_state,
                video_failures,
                video_failures_rx,
                started_at,
                CallDirection::Outgoing,
            );
            Ok(())
        }
        Err(error) => {
            media.stop().await;
            tracing::warn!(%error, "could not start call");
            Err("Couldn't start the call. Check your connection and try again.".to_owned())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AcceptVideoOpen {
    WithCamera,
    DeferredNoCamera,
    None,
}

pub(super) fn effective_accept_is_video(is_video: bool, is_group: bool, has_video_io: bool) -> bool {
    has_video_io || (is_group && is_video)
}

pub(super) fn apply_remote_screen_share_event(
    core: &Core,
    state: &mut ActiveCallState,
    participant: &whatsapp_rust::Jid,
    started: bool,
) -> bool {
    if is_own_jid(core, participant) {
        return false;
    }
    if started {
        let user_id = canonical_user(core, participant);
        let name = participant_name(core, &user_id);
        let sharer = crate::domain::CallScreenSharer {
            user_id,
            name,
            call_jid: Some(participant.to_string()),
        };
        let changed = state.remote_screen_share.as_ref() != Some(&sharer);
        if changed {
            state.remote_screen_share = Some(sharer);
        }
        return changed;
    }
    let matches = state
        .remote_screen_share
        .as_ref()
        .is_some_and(|sharer| matches_jid(core, &sharer.user_id, participant));
    if matches {
        state.remote_screen_share = None;
    }
    matches
}

pub(super) fn accept_video_open_mode(
    is_video: bool,
    is_group: bool,
    with_video: bool,
) -> AcceptVideoOpen {
    match (is_video, is_group, with_video) {
        (true, _, true) => AcceptVideoOpen::WithCamera,
        (true, true, false) => AcceptVideoOpen::DeferredNoCamera,
        _ => AcceptVideoOpen::None,
    }
}

pub(super) async fn open_accept_call_video(
    core: &Arc<Core>,
    video: &Arc<dyn VoipVideoOpener>,
    failures: &Sender<VoipVideoError>,
    is_video: bool,
    is_group: bool,
    with_video: bool,
) -> (Option<Box<dyn VoipVideoIo>>, VideoState) {
    match accept_video_open_mode(is_video, is_group, with_video) {
        AcceptVideoOpen::WithCamera => {
            match open_call_video_async(core, video, Some(failures.clone())).await {
                Ok(io) => (Some(io), VideoState::On(PeerVideo::On)),
                Err(message) => {
                    toast(core, format!("{message} Answering with voice instead."), true);
                    (None, VideoState::Failed(PeerVideo::Off))
                }
            }
        }
        AcceptVideoOpen::DeferredNoCamera => {
            match open_call_video_deferred_async(core, video, Some(failures.clone())).await {
                Ok(io) => (Some(io), VideoState::Off),
                Err(message) => {
                    toast(core, format!("{message} Answering with voice only."), true);
                    (None, VideoState::Failed(PeerVideo::Off))
                }
            }
        }
        AcceptVideoOpen::None => (None, VideoState::Off),
    }
}

pub(super) async fn restart_boxed_camera_async(
    io: Box<dyn VoipVideoIo>,
    camera: Option<String>,
) -> (Option<Box<dyn VoipVideoIo>>, Result<(), String>) {
    match tokio::task::spawn_blocking(move || {
        let result = io
            .restart_camera(camera)
            .map_err(|error| error.message().to_owned());
        (io, result)
    })
    .await
    {
        Ok((io, result)) => (Some(io), result),
        Err(_) => (None, Err("Couldn't turn on video. Please try again.".to_owned())),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn accept_call_task(
    core: &Arc<Core>,
    client: &Arc<Client>,
    incoming: IncomingCall,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    epoch: u64,
    audio: Arc<dyn VoipAudioOpener>,
    video: Arc<dyn VoipVideoOpener>,
    with_video: bool,
) -> Result<(), String> {
    let (call_id, is_video, is_group, peer_chat, title) = incoming_metadata(core, &incoming);
    if call_id.is_empty() {
        return Err("That call is no longer available".to_owned());
    }
    let bridge = open_audio_async(audio).await?;
    let mut media = MediaCleanupGuard::new(bridge);
    let (video_failures, video_failures_rx) =
        whatsapp_rust::async_channel::bounded::<VoipVideoError>(8);
    let (video_io, video_state) =
        open_accept_call_video(core, &video, &video_failures, is_video, is_group, with_video).await;
    if let Some(io) = video_io {
        media.set_video(io);
    }
    let source = media.bridge().source();
    let sink = media.bridge().sink();
    let started_at = core.effective_now();
    let started = {
        let voip = client.voip();
        let builder = voip.accept(&incoming).audio_opus(source, sink);
        match media.video() {
            Some(io) => builder.video(io.source(), io.sink()).start().await,
            None => builder.start().await,
        }
    };
    match started {
        Ok(handle) => {
            let handle = guard_call_handle(handle);
            let (_, snapshot_title, participants) = snapshot_meta(core, handle.get());
            let camera_on = media.video().is_some() && matches!(video_state, VideoState::On(_));
            let state = ActiveCallState {
                call_id: if handle.get().call_id().is_empty() {
                    call_id
                } else {
                    handle.get().call_id().to_owned()
                },
                peer_chat,
                title: snapshot_title.unwrap_or(title),
                is_group,
                is_video: effective_accept_is_video(is_video, is_group, media.video().is_some()),
                phase: CallPhaseUi::Connecting,
                connected_at: None,
                muted: false,
                speaker_muted: false,
                participants,
                hand_raised: false,
                waiting_room: waiting_room_from_handle(core, handle.get()),
                call_link_url: None,
                video: video_state.to_domain(),
                video_prompt: 0,
                local_video_state: initial_local_video(camera_on).to_domain(),
                remote_screen_share: None,
            };
            let (bridge, video_io) = media.take();
            install_active(
                core,
                inner,
                seq,
                epoch,
                state,
                handle.take(),
                bridge,
                video_io,
                video_state,
                video_failures,
                video_failures_rx,
                started_at,
                CallDirection::Incoming,
            );
            Ok(())
        }
        Err(error) => {
            media.stop().await;
            tracing::warn!(%error, "could not answer call");
            Err("Couldn't answer the call.".to_owned())
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn join_call_link_task(
    core: &Arc<Core>,
    client: &Arc<Client>,
    token: String,
    link_url: String,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    epoch: u64,
    audio: Arc<dyn VoipAudioOpener>,
    video: Arc<dyn VoipVideoOpener>,
    is_video: bool,
    waiting_room: bool,
) -> Result<(), String> {
    let bridge = open_audio_async(audio).await?;
    let mut media = MediaCleanupGuard::new(bridge);
    let (video_failures, video_failures_rx) =
        whatsapp_rust::async_channel::bounded::<VoipVideoError>(8);
    let mut video_state = VideoState::Off;
    let deferred_camera = waiting_room && is_video;
    if is_video {
        let opened = if deferred_camera {
            open_call_video_deferred_async(core, &video, Some(video_failures.clone())).await
        } else {
            open_call_video_async(core, &video, Some(video_failures.clone())).await
        };
        match opened {
            Ok(io) => {
                media.set_video(io);
                if !deferred_camera {
                    video_state = VideoState::On(PeerVideo::On);
                }
            }
            Err(message) => {
                media.stop().await;
                return Err(format!("{message} Couldn't join this video call."));
            }
        }
    }
    let source = media.bridge().source();
    let sink = media.bridge().sink();
    let started_at = core.effective_now();
    let media_kind = if is_video {
        CallLinkMedia::Video
    } else {
        CallLinkMedia::Audio
    };
    let started = {
        let voip = client.voip();
        let builder = voip.call_link(&token, media_kind).audio_opus(source, sink);
        match media.video() {
            Some(io) => builder.video(io.source(), io.sink()).start().await,
            None => builder.start().await,
        }
    };
    match started {
        Ok(handle) => {
            let handle = guard_call_handle(handle);
            if deferred_camera
                && let Some(io) = media.take_video()
            {
                let (io, result) =
                    restart_boxed_camera_async(io, core.settings().video_camera).await;
                if let Some(io) = io {
                    media.set_video(io);
                }
                match result {
                    Ok(()) => video_state = VideoState::On(PeerVideo::On),
                    Err(message) => {
                        video_state = VideoState::Failed(PeerVideo::Off);
                        toast(core, format!("{message} Joined with voice instead."), true);
                    }
                }
            }
            let (snapshot_chat, snapshot_title, participants) = snapshot_meta(core, handle.get());
            let camera_on = media.video().is_some() && matches!(video_state, VideoState::On(_));
            let state = ActiveCallState {
                call_id: handle.get().call_id().to_owned(),
                peer_chat: snapshot_chat,
                title: snapshot_title.unwrap_or_else(|| "Call link".to_owned()),
                is_group: true,
                is_video,
                phase: CallPhaseUi::Connecting,
                connected_at: None,
                muted: false,
                speaker_muted: false,
                participants,
                hand_raised: false,
                waiting_room: waiting_room_from_handle(core, handle.get()),
                call_link_url: Some(link_url),
                video: video_state.to_domain(),
                video_prompt: 0,
                local_video_state: initial_local_video(camera_on).to_domain(),
                remote_screen_share: None,
            };
            let (bridge, video_io) = media.take();
            install_active(
                core,
                inner,
                seq,
                epoch,
                state,
                handle.take(),
                bridge,
                video_io,
                video_state,
                video_failures,
                video_failures_rx,
                started_at,
                CallDirection::Outgoing,
            );
            Ok(())
        }
        Err(error) => {
            media.stop().await;
            tracing::warn!(%error, "could not join call link");
            let ended_during_setup =
                matches!(error, whatsapp_rust::client::CallError::CallEndedDuringSetup);
            Err(join_link_failure_message(waiting_room, ended_during_setup).to_owned())
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn install_active(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    epoch: u64,
    mut state: ActiveCallState,
    handle: CallHandle,
    bridge: Box<dyn VoipAudioIo>,
    video_io: Option<Box<dyn VoipVideoIo>>,
    video_state: VideoState,
    video_failures: Sender<VoipVideoError>,
    video_failures_rx: Receiver<VoipVideoError>,
    started_at: i64,
    direction: CallDirection,
) {
    state.video = video_state.to_domain();
    if let Some(io) = video_io.as_deref() {
        attach_keyframe_requester(&handle, io);
        io.update_peer_participants(
            state
                .participants
                .iter()
                .filter_map(|participant| participant.call_jid.clone())
                .collect(),
        );
        io.set_screen_sharer(
            state
                .remote_screen_share
                .as_ref()
                .and_then(|sharer| sharer.call_jid.clone()),
        );
    }
    let events = handle.take_events();
    let pump_handle = handle.clone();
    let rejected = {
        let mut inner_guard = lock_voip(inner);
        if core.is_fenced(epoch) {
            let (next, effects) =
                step_call_slot(inner_guard.slot.phase(), CallSlotEvent::Release { seq });
            if effects
                .iter()
                .any(|effect| matches!(effect, CallSlotEffect::Released))
            {
                apply_call_slot_transition(&mut inner_guard.slot, next, &[]);
                inner_guard.disarm_cancel(seq);
            }
            Some((bridge, video_io))
        } else {
            let (next, effects) =
                step_call_slot(inner_guard.slot.phase(), CallSlotEvent::Install { seq });
            let ok = matches!(next, CallSlotState::Active { seq: active } if active == seq)
                && effects
                    .iter()
                    .any(|effect| matches!(effect, CallSlotEffect::Installed));
            if ok {
                inner_guard.disarm_cancel(seq);
                let camera_on = video_io.is_some() && matches!(video_state, VideoState::On(_));
                let phase = CallPhaseMachine::from_state(&state);
                inner_guard.slot = CallSlot::Active(Box::new(ActiveCall {
                    state: state.clone(),
                    phase,
                    handle,
                    bridge,
                    video: ActiveVideo::new(video_state, video_io, video_failures),
                    pump: None,
                    seq,
                    epoch,
                    started_at,
                    direction,
                    local_video: initial_local_video(camera_on),
                    screen_cancel: ScreenStartCancel::Idle,
                }));
                None
            } else {
                Some((bridge, video_io))
            }
        }
    };
    if let Some((bridge, video_io)) = rejected {
        spawn_stop_optional_media(video_io, Some(bridge));
        spawn_terminate_call(pump_handle);
        return;
    }
    core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
    let pump = tokio::spawn(run_call_pump(
        events,
        pump_handle,
        seq,
        epoch,
        inner.clone(),
        core.clone(),
        Some(video_failures_rx),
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

pub(super) async fn apply_call_event(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    handle: &CallHandle,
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
            let group = handle.group_state();
            let mapped = map_participants(core, &update);
            let participant_jids: Vec<String> = mapped
                .iter()
                .filter_map(|participant| participant.call_jid.clone())
                .collect();
            let state = update_active_state(inner, seq, move |state| {
                let participants = merge_participants(
                    core,
                    &state.participants,
                    mapped,
                    group.as_ref(),
                );
                if state.participants == participants {
                    false
                } else {
                    state.participants = participants;
                    true
                }
            });
            if let Some(io) = active_video_io(inner, seq) {
                io.update_peer_participants(participant_jids);
            }
            if let Some(state) = state {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
        }
        CallEvent::ScreenShareChanged {
            participant,
            screen_share,
        } => {
            if is_own_jid(core, &participant) {
                return;
            }
            let started = screen_share.state == whatsapp_rust::voip::ScreenShareState::Started;
            let state = update_active_state(inner, seq, |state| {
                apply_remote_screen_share_event(core, state, &participant, started)
            });
            let current_sharer = {
                let guard = lock_voip(inner);
                match &guard.slot {
                    CallSlot::Active(active) if active.seq == seq => active
                        .state
                        .remote_screen_share
                        .as_ref()
                        .and_then(|sharer| sharer.call_jid.clone()),
                    _ => None,
                }
            };
            if let Some(io) = active_video_io(inner, seq) {
                io.set_screen_sharer(current_sharer);
            }
            if let Some(state) = state {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
        }
        CallEvent::PeerVideoStateChanged {
            state,
            upgrade_token,
            ..
        } => {
            handle_peer_video_state(core, inner, seq, state, upgrade_token).await;
        }
        CallEvent::HandRaised { participant, raised } => {
            let state = update_active_state(inner, seq, |state| {
                apply_hand_raised(core, state, &participant, raised)
            });
            if let Some(state) = state {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
        }
        CallEvent::PeerMuteChanged { participant, muted } => {
            let state = update_active_state(inner, seq, |state| {
                apply_peer_mute(core, state, &participant, muted)
            });
            if let Some(state) = state {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
        }
        CallEvent::WaitingRoomUpdated(room) => {
            let mapped = map_waiting_room(core, &room);
            let state = update_active_state(inner, seq, move |state| {
                if state.waiting_room.as_ref() == Some(&mapped) {
                    false
                } else {
                    state.waiting_room = Some(mapped);
                    true
                }
            });
            if let Some(state) = state {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
        }
        CallEvent::Reaction {
            participant,
            emoji,
            removed,
            ..
        } => {
            let notice = {
                let guard = lock_voip(inner);
                match &guard.slot {
                    CallSlot::Active(active) if active.seq == seq => {
                        Some(reaction_event(core, &active.state, &participant, emoji, removed))
                    }
                    _ => None,
                }
            };
            if let Some(notice) = notice {
                core.emit(notice);
            }
        }
        CallEvent::RelayAllocated
        | CallEvent::ForeignAudio(_)
        | CallEvent::ForeignGroupAudio(_)
        | CallEvent::AudioFormatMismatch { .. }
        | CallEvent::RelayAllocateFailed(_)
        | CallEvent::RelayAllocateTimedOut
        | CallEvent::MediaSetupFailed(_)
        | CallEvent::RelayReconnectTimedOut
        | CallEvent::VideoKeyframeNeeded
        | CallEvent::WaitingRoomHeartbeatFailed
        | CallEvent::GroupControlRejected { .. }
        | CallEvent::GroupRekeyFailed
        | CallEvent::RtcpReceived { .. }
        | CallEvent::OutboundMediaDropped { .. }
        | CallEvent::AudioSilent { .. }
        | CallEvent::AudioCodecSwitched { .. }
        | CallEvent::AudioCodecSourceIsFixed { .. }
        | CallEvent::AudioReceptionStalled { .. }
        | CallEvent::Closed(_) => {}
        _ => {}
    }
}

fn active_video_io(inner: &Arc<Mutex<VoipInner>>, seq: u64) -> Option<Arc<dyn VoipVideoIo>> {
    let guard = lock_voip(inner);
    match &guard.slot {
        CallSlot::Active(active) if active.seq == seq => active.video.io.clone(),
        _ => None,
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
    let ActiveCall {
        bridge,
        video,
        mut screen_cancel,
        ..
    } = active;
    screen_cancel.cancel();
    spawn_stop_media(video, bridge);
    core.emit(BackendEvent::ActiveCallUpdated(None));
    if let Some(message) = toast_message {
        toast(core, message, false);
    }
}
