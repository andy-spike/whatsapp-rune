use super::*;
use crate::whatsapp::test_support::*;
use whatsapp_rust::wacore::voip_control::CallPhase;

#[test]
fn call_guard_requires_online_and_single_active_call() {
    assert_eq!(
        call_guard(false, false, false),
        Err("Connect to WhatsApp before starting a call")
    );
    assert_eq!(call_guard(false, false, true), Ok(()));
    assert_eq!(
        call_guard(true, false, true),
        Err("You're already in a call")
    );
    assert_eq!(
        call_guard(false, true, true),
        Err("You're already in a call")
    );
}

#[test]
fn call_link_and_phase_helpers_map_expected_values() {
    assert!(is_video_call_link(
        "  https://call.whatsapp.com/video/token  "
    ));
    assert!(!is_video_call_link("https://call.whatsapp.com/voice/token"));
    assert!(!is_video_call_link("rawtoken"));
    assert_eq!(map_call_phase(CallPhase::Calling), CallPhaseUi::Dialing);
    assert_eq!(map_call_phase(CallPhase::Ringing), CallPhaseUi::Ringing);
    assert_eq!(
        map_call_phase(CallPhase::WaitingRoom),
        CallPhaseUi::WaitingRoom
    );
    assert_eq!(map_call_phase(CallPhase::Active), CallPhaseUi::Connected);
    assert_eq!(map_call_phase(CallPhase::Ended), CallPhaseUi::Ended);
    assert_eq!(
        close_reason_toast(&MediaCloseReason::RelayDisconnected),
        "Call ended: connection lost"
    );
    assert_eq!(
        close_reason_toast(&MediaCloseReason::SetupFailed("relay".into())),
        "Call ended: couldn't connect the call"
    );
    assert_eq!(close_reason_toast(&MediaCloseReason::Local), "Call ended");
}

#[test]
fn call_slot_transition_reserves_installs_and_finishes_only_matching_call() {
    let (state, effects) = step_call_slot(
        CallSlotState::Idle,
        CallSlotEvent::Reserve {
            online: true,
            seq: 4,
        },
    );
    assert_eq!(state, CallSlotState::Starting { seq: 4 });
    assert_eq!(effects, vec![CallSlotEffect::Started]);
    let (state, effects) = step_call_slot(
        CallSlotState::Starting { seq: 4 },
        CallSlotEvent::Reserve {
            online: true,
            seq: 5,
        },
    );
    assert_eq!(state, CallSlotState::Starting { seq: 4 });
    assert_eq!(
        effects,
        vec![CallSlotEffect::Reject("You're already in a call")]
    );
    let (state, effects) = step_call_slot(
        CallSlotState::Idle,
        CallSlotEvent::Reserve {
            online: false,
            seq: 4,
        },
    );
    assert_eq!(state, CallSlotState::Idle);
    assert_eq!(
        effects,
        vec![CallSlotEffect::Reject(
            "Connect to WhatsApp before starting a call"
        )]
    );
    let (state, effects) = step_call_slot(
        CallSlotState::Starting { seq: 4 },
        CallSlotEvent::Install { seq: 4 },
    );
    assert_eq!(state, CallSlotState::Active { seq: 4 });
    assert_eq!(effects, vec![CallSlotEffect::Installed]);
    let (state, effects) = step_call_slot(
        CallSlotState::Active { seq: 4 },
        CallSlotEvent::Finish { seq: 3 },
    );
    assert_eq!(state, CallSlotState::Active { seq: 4 });
    assert!(effects.is_empty());
    let (state, effects) = step_call_slot(CallSlotState::Active { seq: 4 }, CallSlotEvent::HangUp);
    assert_eq!(state, CallSlotState::Idle);
    assert_eq!(effects, vec![CallSlotEffect::StopActive]);
}

#[test]
fn call_slot_shutdown_stops_active_and_releases_starting() {
    let (state, effects) =
        step_call_slot(CallSlotState::Active { seq: 3 }, CallSlotEvent::Shutdown);
    assert_eq!(state, CallSlotState::Idle);
    assert_eq!(effects, vec![CallSlotEffect::StopActive]);
    let (state, effects) =
        step_call_slot(CallSlotState::Starting { seq: 3 }, CallSlotEvent::Shutdown);
    assert_eq!(state, CallSlotState::Idle);
    assert!(effects.is_empty());
}

#[test]
fn call_phase_transition_preserves_reconnecting_and_connected_clock() {
    let machine = CallPhaseMachine::new(CallPhaseUi::Dialing, None);
    let (machine, effects) = step_call_phase(
        machine,
        CallPhaseEvent::Remote(Some(CallPhase::Active)),
        100,
    );
    assert_eq!(machine.phase, CallUiPhase::Connected);
    assert_eq!(machine.connected_at(), Some(100));
    assert_eq!(effects, vec![CallPhaseEffect::Publish]);
    let (machine, effects) = step_call_phase(
        machine,
        CallPhaseEvent::Remote(Some(CallPhase::Connecting)),
        120,
    );
    assert_eq!(machine.phase, CallUiPhase::Reconnecting);
    assert_eq!(machine.connected_at(), Some(100));
    assert_eq!(effects, vec![CallPhaseEffect::Publish]);
    let (machine, effects) = step_call_phase(
        machine,
        CallPhaseEvent::Remote(Some(CallPhase::Connecting)),
        130,
    );
    assert_eq!(machine.phase, CallUiPhase::Connecting);
    assert_eq!(machine.connected_at(), Some(100));
    assert_eq!(effects, vec![CallPhaseEffect::Publish]);
    let (machine, effects) = step_call_phase(machine, CallPhaseEvent::MediaConnected, 140);
    assert_eq!(machine.phase, CallUiPhase::Connected);
    assert_eq!(machine.connected_at(), Some(100));
    assert_eq!(effects, vec![CallPhaseEffect::Publish]);
    let (machine, effects) = step_call_phase(machine, CallPhaseEvent::MediaConnected, 150);
    assert_eq!(machine.phase, CallUiPhase::Connected);
    assert_eq!(machine.connected_at(), Some(100));
    assert!(effects.is_empty());
}

#[test]
fn voip_manager_emits_offline_toasts_and_ignores_controls_without_active_call() {
    let rig = Rig::new();
    rig.events();
    let manager = crate::whatsapp::voip::VoipManager::new();
    manager.start_voice_call(&rig.core, None, ChatId::new(ANA));
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true }
            if message == "Connect to WhatsApp before starting a call"
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BackendEvent::ActiveCallUpdated(_)))
    );

    manager.create_call_link(&rig.core, None, false);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true }
            if message == "Connect to WhatsApp before starting a call"
    )));

    manager.join_call_link(
        &rig.core,
        None,
        "https://call.whatsapp.com/voice/Token123".into(),
        false,
    );
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true }
            if message == "Connect to WhatsApp before starting a call"
    )));

    manager.join_call_link(&rig.core, None, "not a valid link".into(), false);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true }
            if message == "Enter a valid WhatsApp call link"
    )));

    manager.set_call_muted(&rig.core, true);
    manager.set_call_speaker_muted(&rig.core, true);
    manager.hang_up(&rig.core);
    assert!(rig.events().is_empty());
}

#[test]
fn call_slot_rejects_mismatched_install_and_release_seqs() {
    for state in [
        CallSlotState::Idle,
        CallSlotState::Starting { seq: 2 },
        CallSlotState::Active { seq: 2 },
    ] {
        let (next, effects) = step_call_slot(state, CallSlotEvent::Install { seq: 1 });
        assert_eq!(next, state);
        assert!(effects.is_empty());
        let (next, effects) = step_call_slot(state, CallSlotEvent::Release { seq: 1 });
        assert_eq!(next, state);
        assert!(effects.is_empty());
    }
    let (next, effects) = step_call_slot(
        CallSlotState::Starting { seq: 2 },
        CallSlotEvent::Release { seq: 2 },
    );
    assert_eq!(next, CallSlotState::Idle);
    assert_eq!(effects, vec![CallSlotEffect::Released]);
    let (next, effects) = step_call_slot(
        CallSlotState::Starting { seq: 2 },
        CallSlotEvent::HangUp,
    );
    assert_eq!(next, CallSlotState::Idle);
    assert!(effects.is_empty());
}

#[tokio::test]
async fn hang_up_in_starting_transitions_to_idle_and_cancels_setup() {
    let rig = Rig::new();
    let manager = VoipManager::new();
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
    {
        let mut inner = lock_voip(&manager.inner);
        inner.slot = CallSlot::Starting { seq: 7 };
        inner.arm_cancel(7, cancel_tx);
    }
    manager.hang_up(&rig.core);
    assert!(matches!(lock_voip(&manager.inner).slot, CallSlot::Idle));
    assert!(cancel_rx.await.is_ok());
}

#[test]
fn record_finished_call_skips_db_writes_when_fenced() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    let state = ActiveCallState {
        call_id: "CALL-FENCED-1".into(),
        peer_chat: Some(chat.clone()),
        title: "Ana".into(),
        is_group: false,
        is_video: false,
        phase: CallPhaseUi::Connected,
        connected_at: Some(now().saturating_sub(30)),
        muted: false,
        speaker_muted: false,
        participants: Vec::new(),
        hand_raised: false,
        waiting_room: None,
        call_link_url: None,
        video: CallVideoState::Off,
        video_prompt: 0,
        local_video_state: CallLocalVideoState::Off,
        remote_screen_share: None,
    };
    let stale_epoch = rig.core.wipe_epoch();
    let _ = rig.core.advance_wipe_epoch();
    record_finished_call_fields(
        &rig.core,
        &state,
        CallDirection::Outgoing,
        now().saturating_sub(40),
        stale_epoch,
        true,
    );
    assert!(rig.store.list_call_logs(10).unwrap().is_empty());
    assert!(
        rig.store
            .get_message(&chat, &MessageId::new("call:CALL-FENCED-1"))
            .unwrap()
            .is_none()
    );

    let live_epoch = rig.core.wipe_epoch();
    rig.core.set_quarantined(true);
    record_finished_call_fields(
        &rig.core,
        &state,
        CallDirection::Outgoing,
        now().saturating_sub(40),
        live_epoch,
        true,
    );
    assert!(rig.store.list_call_logs(10).unwrap().is_empty());
    assert!(
        rig.store
            .get_message(&chat, &MessageId::new("call:CALL-FENCED-1"))
            .unwrap()
            .is_none()
    );

    rig.core.set_quarantined(false);
    record_finished_call_fields(
        &rig.core,
        &state,
        CallDirection::Outgoing,
        now().saturating_sub(40),
        live_epoch,
        true,
    );
    assert_eq!(rig.store.list_call_logs(10).unwrap().len(), 1);
    assert!(
        rig.store
            .get_message(&chat, &MessageId::new("call:CALL-FENCED-1"))
            .unwrap()
            .is_some()
    );
}

struct RecordingVideoIo {
    source: crate::media::VoipVideoSource,
    sink: crate::media::VoipVideoSink,
    _out_tx: whatsapp_rust::async_channel::Sender<Vec<u8>>,
    _sink_rx: whatsapp_rust::async_channel::Receiver<whatsapp_rust::voip::VideoFrame>,
    restart_thread: Arc<Mutex<Option<std::thread::ThreadId>>>,
    restart_camera: Arc<Mutex<Option<Option<String>>>>,
    restart_error: Option<&'static str>,
}

impl RecordingVideoIo {
    fn new(
        restart_thread: Arc<Mutex<Option<std::thread::ThreadId>>>,
        restart_camera: Arc<Mutex<Option<Option<String>>>>,
        restart_error: Option<&'static str>,
    ) -> Self {
        let (out_tx, out_rx) = whatsapp_rust::async_channel::bounded(1);
        let (sink_tx, sink_rx) = whatsapp_rust::async_channel::bounded(1);
        Self {
            source: crate::media::VoipVideoSource::new(out_rx),
            sink: crate::media::VoipVideoSink::new(sink_tx),
            _out_tx: out_tx,
            _sink_rx: sink_rx,
            restart_thread,
            restart_camera,
            restart_error,
        }
    }
}

impl VoipVideoIo for RecordingVideoIo {
    fn source(&self) -> crate::media::VoipVideoSource {
        self.source.clone()
    }

    fn sink(&self) -> crate::media::VoipVideoSink {
        self.sink.clone()
    }

    fn restart_camera(&self, camera: Option<String>) -> std::result::Result<(), VoipVideoError> {
        *self.restart_thread.lock().unwrap() = Some(std::thread::current().id());
        *self.restart_camera.lock().unwrap() = Some(camera);
        match self.restart_error {
            Some(message) => Err(VoipVideoError::new(message)),
            None => Ok(()),
        }
    }

    fn stop_camera(&self) {}

    fn stop(&self) {}

    fn set_keyframe_requester(&self, _requester: Arc<dyn Fn() + Send + Sync>) {}
}

struct RecordingVideoOpener {
    local: crate::media::LatestFrameSlot,
    peer: crate::media::LatestFrameSlot,
    requests: Mutex<Vec<crate::media::VoipVideoRequest>>,
    fail: Option<&'static str>,
}

impl RecordingVideoOpener {
    fn working() -> Self {
        Self {
            local: crate::media::LatestFrameSlot::new(),
            peer: crate::media::LatestFrameSlot::new(),
            requests: Mutex::new(Vec::new()),
            fail: None,
        }
    }

    fn failing(message: &'static str) -> Self {
        Self {
            fail: Some(message),
            ..Self::working()
        }
    }
}

impl VoipVideoOpener for RecordingVideoOpener {
    fn open(&self, request: crate::media::VoipVideoRequest) -> std::result::Result<Box<dyn VoipVideoIo>, VoipVideoError> {
        self.requests.lock().unwrap().push(request);
        if let Some(message) = self.fail {
            return Err(VoipVideoError::new(message));
        }
        Ok(Box::new(RecordingVideoIo::new(
            Arc::new(Mutex::new(None)),
            Arc::new(Mutex::new(None)),
            None,
        )))
    }

    fn local_slot(&self) -> crate::media::LatestFrameSlot {
        self.local.clone()
    }

    fn peer_slot(&self) -> crate::media::LatestFrameSlot {
        self.peer.clone()
    }
}

fn call_state_for_peer_video(
    is_group: bool,
    video: VideoState,
    local_video: LocalVideoState,
) -> ActiveCallState {
    ActiveCallState {
        call_id: "CALL-PEER-VIDEO".into(),
        peer_chat: None,
        title: "Call".into(),
        is_group,
        is_video: true,
        phase: CallPhaseUi::Connected,
        connected_at: Some(10),
        muted: false,
        speaker_muted: false,
        participants: Vec::new(),
        hand_raised: false,
        waiting_room: None,
        call_link_url: None,
        video: video.to_domain(),
        video_prompt: 0,
        local_video_state: local_video.to_domain(),
        remote_screen_share: None,
    }
}

#[test]
fn peer_video_state_is_ignored_in_group_calls_and_applied_in_direct_calls() {
    let mut group_video = VideoState::On(PeerVideo::On);
    let mut group_prompt = 0;
    let mut group_local = LocalVideoState::Camera;
    let mut group_state = call_state_for_peer_video(true, group_video, group_local);
    for event in [
        VideoEvent::PeerWithdrew,
        VideoEvent::PeerStopped,
        VideoEvent::PeerRejected,
        VideoEvent::PeerRequested(Some(whatsapp_rust::voip::VideoUpgradeToken::from_parts(9, 1))),
    ] {
        let decision = apply_peer_video_event(
            &mut group_video,
            &mut group_prompt,
            &mut group_local,
            &mut group_state,
            event,
        );
        assert!(decision.is_none());
        assert_eq!(group_video, VideoState::On(PeerVideo::On));
        assert_eq!(group_local, LocalVideoState::Camera);
        assert_eq!(group_state.video, VideoState::On(PeerVideo::On).to_domain());
        assert_eq!(group_state.local_video_state, CallLocalVideoState::Camera);
        assert_eq!(group_prompt, 0);
    }

    let mut direct_video = VideoState::On(PeerVideo::On);
    let mut direct_prompt = 0;
    let mut direct_local = LocalVideoState::Camera;
    let mut direct_state = call_state_for_peer_video(false, direct_video, direct_local);
    let decision = apply_peer_video_event(
        &mut direct_video,
        &mut direct_prompt,
        &mut direct_local,
        &mut direct_state,
        VideoEvent::PeerWithdrew,
    )
    .expect("direct call applies peer withdrawal");
    assert!(decision.stop_camera);
    assert!(decision.snapshot.is_some());
    assert_eq!(decision.notice, None);
    assert_eq!(direct_video, VideoState::Off);
    assert_eq!(direct_local, LocalVideoState::Off);
    assert_eq!(direct_state.video, CallVideoState::Off);
    assert_eq!(direct_state.local_video_state, CallLocalVideoState::Off);

    let mut req_video = VideoState::Requesting;
    let mut req_prompt = 0;
    let mut req_local = LocalVideoState::Camera;
    let mut req_state = call_state_for_peer_video(false, req_video, req_local);
    let decision = apply_peer_video_event(
        &mut req_video,
        &mut req_prompt,
        &mut req_local,
        &mut req_state,
        VideoEvent::PeerRejected,
    )
    .expect("direct call applies peer rejection");
    assert!(decision.stop_camera);
    assert_eq!(decision.notice, Some("Video request was declined"));
    assert_eq!(req_video, VideoState::Failed(PeerVideo::Off));

    let mut cancel_video = VideoState::Requesting;
    let mut cancel_prompt = 0;
    let mut cancel_local = LocalVideoState::Camera;
    let mut cancel_state = call_state_for_peer_video(false, cancel_video, cancel_local);
    let decision = apply_peer_video_event(
        &mut cancel_video,
        &mut cancel_prompt,
        &mut cancel_local,
        &mut cancel_state,
        VideoEvent::PeerWithdrew,
    )
    .expect("direct call applies peer cancel");
    assert!(decision.stop_camera);
    assert_eq!(decision.notice, Some("Video request was cancelled"));
    assert_eq!(cancel_video, VideoState::Off);
}

#[test]
fn accept_video_open_mode_covers_direct_and_group_combinations() {
    assert_eq!(accept_video_open_mode(false, false, false), AcceptVideoOpen::None);
    assert_eq!(accept_video_open_mode(false, false, true), AcceptVideoOpen::None);
    assert_eq!(accept_video_open_mode(false, true, false), AcceptVideoOpen::None);
    assert_eq!(accept_video_open_mode(false, true, true), AcceptVideoOpen::None);
    assert_eq!(accept_video_open_mode(true, false, false), AcceptVideoOpen::None);
    assert_eq!(
        accept_video_open_mode(true, false, true),
        AcceptVideoOpen::WithCamera
    );
    assert_eq!(
        accept_video_open_mode(true, true, true),
        AcceptVideoOpen::WithCamera
    );
    assert_eq!(
        accept_video_open_mode(true, true, false),
        AcceptVideoOpen::DeferredNoCamera
    );
}

#[tokio::test]
async fn open_accept_call_video_opens_deferred_io_for_group_voice_only_answer() {
    let rig = Rig::new();
    rig.events();
    let (failures, _failures_rx) = whatsapp_rust::async_channel::bounded(2);

    let opener = Arc::new(RecordingVideoOpener::working());
    let dynamic: Arc<dyn VoipVideoOpener> = opener.clone();
    let (io, state) = open_accept_call_video(&rig.core, &dynamic, &failures, true, true, false).await;
    assert!(io.is_some());
    assert_eq!(state, VideoState::Off);
    assert!(rig.events().is_empty());
    {
        let requests = opener.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].defer_camera);
    }

    let failing = Arc::new(RecordingVideoOpener::failing("No camera was found."));
    let dynamic: Arc<dyn VoipVideoOpener> = failing;
    let (io, state) = open_accept_call_video(&rig.core, &dynamic, &failures, true, true, false).await;
    assert!(io.is_none());
    assert_eq!(state, VideoState::Failed(PeerVideo::Off));
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true }
            if message == "No camera was found. Answering with voice only."
    )));

    let direct_opener = Arc::new(RecordingVideoOpener::working());
    let dynamic: Arc<dyn VoipVideoOpener> = direct_opener.clone();
    let (io, state) = open_accept_call_video(&rig.core, &dynamic, &failures, true, false, false).await;
    assert!(io.is_none());
    assert_eq!(state, VideoState::Off);
    assert!(direct_opener.requests.lock().unwrap().is_empty());

    let camera_opener = Arc::new(RecordingVideoOpener::working());
    let dynamic: Arc<dyn VoipVideoOpener> = camera_opener.clone();
    let (io, state) = open_accept_call_video(&rig.core, &dynamic, &failures, true, true, true).await;
    assert!(io.is_some());
    assert_eq!(state, VideoState::On(PeerVideo::On));
    let requests = camera_opener.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].defer_camera);
}

#[tokio::test]
async fn restart_boxed_camera_async_runs_off_runtime_thread() {
    let caller_thread = std::thread::current().id();

    let recorded_thread = Arc::new(Mutex::new(None));
    let recorded_camera = Arc::new(Mutex::new(None));
    let io: Box<dyn VoipVideoIo> = Box::new(RecordingVideoIo::new(
        recorded_thread.clone(),
        recorded_camera.clone(),
        None,
    ));
    let (returned_io, result) =
        restart_boxed_camera_async(io, Some("/dev/video3".to_owned())).await;
    assert!(returned_io.is_some());
    assert_eq!(result, Ok(()));
    assert_eq!(
        *recorded_camera.lock().unwrap(),
        Some(Some("/dev/video3".to_owned()))
    );
    let worker_thread = recorded_thread.lock().unwrap().expect("restart ran");
    assert_ne!(worker_thread, caller_thread);

    let err_thread = Arc::new(Mutex::new(None));
    let err_camera = Arc::new(Mutex::new(None));
    let failing_io: Box<dyn VoipVideoIo> = Box::new(RecordingVideoIo::new(
        err_thread.clone(),
        err_camera.clone(),
        Some("No camera was found."),
    ));
    let (returned_io, result) = restart_boxed_camera_async(failing_io, None).await;
    assert!(returned_io.is_some());
    assert_eq!(result, Err("No camera was found.".to_owned()));
    assert_eq!(*err_camera.lock().unwrap(), Some(None));
    let err_worker_thread = err_thread.lock().unwrap().expect("restart ran");
    assert_ne!(err_worker_thread, caller_thread);
}

struct RecordingAudioIo {
    source: crate::media::VoipAudioSource,
    sink: crate::media::VoipAudioSink,
    _keep: (
        whatsapp_rust::async_channel::Sender<Vec<i16>>,
        whatsapp_rust::async_channel::Receiver<Vec<i16>>,
    ),
    stop_thread: Arc<Mutex<Option<std::thread::ThreadId>>>,
}

impl RecordingAudioIo {
    fn new(stop_thread: Arc<Mutex<Option<std::thread::ThreadId>>>) -> Self {
        let (src_tx, src_rx) = whatsapp_rust::async_channel::bounded(1);
        let (sink_tx, sink_rx) = whatsapp_rust::async_channel::bounded(1);
        Self {
            source: crate::media::VoipAudioSource::new(src_rx),
            sink: crate::media::VoipAudioSink::new(sink_tx),
            _keep: (src_tx, sink_rx),
            stop_thread,
        }
    }
}

impl VoipAudioIo for RecordingAudioIo {
    fn source(&self) -> crate::media::VoipAudioSource { self.source.clone() }
    fn sink(&self) -> crate::media::VoipAudioSink { self.sink.clone() }
    fn set_mic_muted(&self, _muted: bool) {}
    fn mic_muted(&self) -> bool { false }
    fn set_speaker_muted(&self, _muted: bool) {}
    fn speaker_muted(&self) -> bool { false }
    fn stop(&self) { *self.stop_thread.lock().unwrap() = Some(std::thread::current().id()); }
}

struct RecordingAudioOpener {
    open_thread: Arc<Mutex<Option<std::thread::ThreadId>>>,
    stop_thread: Arc<Mutex<Option<std::thread::ThreadId>>>,
    fail: bool,
}

impl VoipAudioOpener for RecordingAudioOpener {
    fn open(&self) -> std::result::Result<Box<dyn VoipAudioIo>, crate::media::VoipAudioError> {
        *self.open_thread.lock().unwrap() = Some(std::thread::current().id());
        if self.fail {
            return Err(crate::media::VoipAudioError::new("no device"));
        }
        Ok(Box::new(RecordingAudioIo::new(self.stop_thread.clone())))
    }
}

struct StopTrackingVideoIo(RecordingVideoIo, Arc<Mutex<Option<std::thread::ThreadId>>>);

impl VoipVideoIo for StopTrackingVideoIo {
    fn source(&self) -> crate::media::VoipVideoSource { self.0.source() }
    fn sink(&self) -> crate::media::VoipVideoSink { self.0.sink() }
    fn restart_camera(&self, camera: Option<String>) -> std::result::Result<(), VoipVideoError> {
        self.0.restart_camera(camera)
    }
    fn stop_camera(&self) {}
    fn stop(&self) { *self.1.lock().unwrap() = Some(std::thread::current().id()); }
    fn set_keyframe_requester(&self, requester: Arc<dyn Fn() + Send + Sync>) {
        self.0.set_keyframe_requester(requester);
    }
}

fn stop_tracking_video_io(
    stop_thread: Arc<Mutex<Option<std::thread::ThreadId>>>,
) -> Box<dyn VoipVideoIo> {
    Box::new(StopTrackingVideoIo(
        RecordingVideoIo::new(Arc::new(Mutex::new(None)), Arc::new(Mutex::new(None)), None),
        stop_thread,
    ))
}

#[tokio::test]
async fn open_audio_async_runs_off_runtime_thread() {
    let caller_thread = std::thread::current().id();
    let open_thread = Arc::new(Mutex::new(None));
    let stop_thread = Arc::new(Mutex::new(None));
    let opener: Arc<dyn VoipAudioOpener> = Arc::new(RecordingAudioOpener {
        open_thread: open_thread.clone(),
        stop_thread: stop_thread.clone(),
        fail: false,
    });
    let bridge = open_audio_async(opener).await.expect("audio opens");
    assert_ne!(open_thread.lock().unwrap().expect("opened"), caller_thread);
    bridge.stop();
    let fail_thread = Arc::new(Mutex::new(None));
    let failing: Arc<dyn VoipAudioOpener> = Arc::new(RecordingAudioOpener {
        open_thread: fail_thread.clone(),
        stop_thread,
        fail: true,
    });
    let err = open_audio_async(failing).await.err().expect("audio error");
    assert_eq!(err, "Couldn't start call audio. Check your microphone and speakers.");
    assert_ne!(fail_thread.lock().unwrap().expect("attempted"), caller_thread);
}

#[tokio::test]
async fn spawn_stop_media_and_cleanup_guard_stop_off_runtime_thread() {
    let caller_thread = std::thread::current().id();
    let audio_thread = Arc::new(Mutex::new(None));
    let video_thread = Arc::new(Mutex::new(None));
    let (failures, _rx) = whatsapp_rust::async_channel::bounded(1);
    let video = ActiveVideo::new(
        VideoState::Off,
        Some(stop_tracking_video_io(video_thread.clone())),
        failures,
    );
    let bridge: Box<dyn VoipAudioIo> = Box::new(RecordingAudioIo::new(audio_thread.clone()));
    spawn_stop_media(video, bridge)
        .expect("spawned on tokio runtime")
        .await
        .expect("blocking stop completes");
    assert_ne!(audio_thread.lock().unwrap().expect("audio stopped"), caller_thread);
    assert_ne!(video_thread.lock().unwrap().expect("video stopped"), caller_thread);

    let guard_audio = Arc::new(Mutex::new(None));
    let guard_video = Arc::new(Mutex::new(None));
    {
        let mut guard = MediaCleanupGuard::new(Box::new(RecordingAudioIo::new(guard_audio.clone())));
        guard.set_video(stop_tracking_video_io(guard_video.clone()));
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while (guard_audio.lock().unwrap().is_none() || guard_video.lock().unwrap().is_none())
        && std::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_ne!(guard_audio.lock().unwrap().expect("guard audio stopped"), caller_thread);
    assert_ne!(guard_video.lock().unwrap().expect("guard video stopped"), caller_thread);

    let taken_audio = Arc::new(Mutex::new(None));
    let taken_video = Arc::new(Mutex::new(None));
    let (bridge, video) = {
        let mut guard = MediaCleanupGuard::new(Box::new(RecordingAudioIo::new(taken_audio.clone())));
        guard.set_video(stop_tracking_video_io(taken_video.clone()));
        guard.take()
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(taken_audio.lock().unwrap().is_none());
    assert!(taken_video.lock().unwrap().is_none());
    drop((bridge, video));
}

#[test]
fn drop_action_runs_on_cancel_and_disarms_on_take() {
    let dropped = Arc::new(Mutex::new(Vec::new()));
    {
        let log = dropped.clone();
        let guard = DropAction::new(1u32, move |value| log.lock().unwrap().push(value));
        assert_eq!(*guard.get(), 1);
    }
    assert_eq!(*dropped.lock().unwrap(), vec![1]);
    {
        let log = dropped.clone();
        let guard = DropAction::new(2u32, move |value| log.lock().unwrap().push(value));
        assert_eq!(guard.take(), 2);
    }
    assert_eq!(*dropped.lock().unwrap(), vec![1]);
}
