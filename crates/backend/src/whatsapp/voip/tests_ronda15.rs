use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use whatsapp_rust::async_channel;

use super::stop_all::{
    CallVideoSignals, StopAllFields, StopAllPlan, StopAllPreLock, StopAllTarget,
    commit_stop_all_fields, prepare_stop_all_fields, run_stop_all_local_video,
};
use super::screen_share::{
    LocalVideoEffect, LocalVideoEvent, LocalVideoState, ScreenReturnRole, ScreenStartCancel,
    step_local_video,
};
use super::video_state::{PeerVideo, VideoState};
use super::*;
use crate::domain::{CallLocalVideoState, CallVideoState};
use crate::media::{ScreenShareCancellation, VoipVideoError, VoipVideoIo, VoipVideoSink, VoipVideoSource};
use crate::whatsapp::test_support::Rig;

fn sample_call(video: CallVideoState, local_video_state: CallLocalVideoState) -> ActiveCallState {
    ActiveCallState {
        call_id: "ronda15-call".into(),
        peer_chat: None,
        title: "Group".into(),
        is_group: true,
        is_video: true,
        phase: CallPhaseUi::Connected,
        connected_at: Some(100),
        muted: false,
        speaker_muted: false,
        participants: Vec::new(),
        hand_raised: false,
        waiting_room: None,
        call_link_url: Some("https://call.whatsapp.com/video/token15".into()),
        video,
        video_prompt: 0,
        local_video_state,
        remote_screen_share: None,
    }
}

struct RecordingVideoIo {
    source: VoipVideoSource,
    sink: VoipVideoSink,
    screen_stops: Arc<AtomicUsize>,
    camera_stops: Arc<AtomicUsize>,
    camera_restarts: Arc<AtomicUsize>,
    _out_tx: async_channel::Sender<Vec<u8>>,
    _sink_rx: async_channel::Receiver<whatsapp_rust::voip::VideoFrame>,
    requester: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl RecordingVideoIo {
    fn new() -> Self {
        let (out_tx, out_rx) = async_channel::bounded(1);
        let (sink_tx, sink_rx) = async_channel::bounded(1);
        Self {
            source: VoipVideoSource::new(out_rx),
            sink: VoipVideoSink::new(sink_tx),
            screen_stops: Arc::new(AtomicUsize::new(0)),
            camera_stops: Arc::new(AtomicUsize::new(0)),
            camera_restarts: Arc::new(AtomicUsize::new(0)),
            _out_tx: out_tx,
            _sink_rx: sink_rx,
            requester: Mutex::new(None),
        }
    }
}

impl VoipVideoIo for RecordingVideoIo {
    fn source(&self) -> VoipVideoSource {
        self.source.clone()
    }

    fn sink(&self) -> VoipVideoSink {
        self.sink.clone()
    }

    fn restart_camera(&self, _camera: Option<String>) -> Result<(), VoipVideoError> {
        self.camera_restarts.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn stop_camera(&self) {
        self.camera_stops.fetch_add(1, Ordering::SeqCst);
    }

    fn stop_screen(&self) {
        self.screen_stops.fetch_add(1, Ordering::SeqCst);
    }

    fn stop(&self) {
        self.stop_screen();
        self.stop_camera();
    }

    fn set_keyframe_requester(&self, requester: Arc<dyn Fn() + Send + Sync>) {
        *self.requester.lock().unwrap_or_else(PoisonError::into_inner) = Some(requester);
    }
}

#[derive(Clone, Default)]
struct FakeSignals {
    self_video_active: Arc<AtomicBool>,
    screen_share_stops: Arc<AtomicUsize>,
    video_stops: Arc<AtomicUsize>,
}

impl FakeSignals {
    fn new(self_video_active: bool) -> Self {
        Self {
            self_video_active: Arc::new(AtomicBool::new(self_video_active)),
            screen_share_stops: Arc::new(AtomicUsize::new(0)),
            video_stops: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl CallVideoSignals for FakeSignals {
    fn self_video_active(&self) -> bool {
        self.self_video_active.load(Ordering::SeqCst)
    }

    async fn stop_screen_share(&self) -> Result<(), String> {
        self.screen_share_stops.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn stop_video(&self) -> Result<(), String> {
        self.video_stops.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct FakeTargetState {
    seq: u64,
    local_video: LocalVideoState,
    screen_cancel: ScreenStartCancel,
    video_state: VideoState,
    prompt_seq: u64,
    call_state: ActiveCallState,
    io: Option<Arc<dyn VoipVideoIo>>,
    action_lock: Arc<tokio::sync::Mutex<()>>,
    signals: FakeSignals,
}

struct FakeTarget(Mutex<FakeTargetState>);

impl StopAllTarget for FakeTarget {
    type Signals = FakeSignals;

    fn prepare_stop_all(&self) -> Option<StopAllPreLock> {
        let mut guard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let state = &mut *guard;
        let (cancel, should_stop_screen, downgraded_from_camera) = prepare_stop_all_fields(
            &mut state.local_video,
            &state.screen_cancel,
            &mut state.call_state,
        );
        Some(StopAllPreLock {
            seq: guard.seq,
            action_lock: guard.action_lock.clone(),
            cancel,
            screen_io: should_stop_screen.then(|| guard.io.clone()).flatten(),
            downgraded_from_camera,
        })
    }

    fn commit_stop_all(
        &self,
        seq: u64,
        downgraded_from_camera: bool,
    ) -> Option<(StopAllPlan, Self::Signals)> {
        let mut guard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.seq != seq {
            return None;
        }
        let signals = guard.signals.clone();
        let state = &mut *guard;
        let plan = commit_stop_all_fields(
            StopAllFields {
                local_video: &mut state.local_video,
                screen_cancel: &mut state.screen_cancel,
                video_state: &mut state.video_state,
                prompt_seq: &mut state.prompt_seq,
                call_state: &mut state.call_state,
                io: &state.io,
            },
            downgraded_from_camera,
        );
        Some((plan, signals))
    }
}

fn active_call_updates(events: Vec<BackendEvent>) -> Vec<ActiveCallState> {
    events
        .into_iter()
        .filter_map(|event| match event {
            BackendEvent::ActiveCallUpdated(Some(state)) => Some(state),
            _ => None,
        })
        .collect()
}

#[test]
fn stop_all_local_video_state_machine_transitions_directly_to_off() {
    let (next, effects) = step_local_video(LocalVideoState::Off, LocalVideoEvent::StopAll);
    assert_eq!(next, LocalVideoState::Off);
    assert!(effects.is_empty());

    for state in [
        LocalVideoState::Camera,
        LocalVideoState::Screen {
            return_to: ScreenReturnRole::Camera,
        },
        LocalVideoState::Screen {
            return_to: ScreenReturnRole::Off,
        },
        LocalVideoState::StoppingScreen {
            return_to: ScreenReturnRole::Camera,
        },
        LocalVideoState::StoppingScreen {
            return_to: ScreenReturnRole::Off,
        },
    ] {
        let (next, effects) = step_local_video(state, LocalVideoEvent::StopAll);
        assert_eq!(next, LocalVideoState::Off);
        assert!(effects.contains(&LocalVideoEffect::Publish));
        assert!(effects.contains(&LocalVideoEffect::StopCapture));
        assert!(effects.contains(&LocalVideoEffect::StopLocalVideoPlane));
        assert!(!effects.contains(&LocalVideoEffect::RestoreCamera));
    }

    for return_to in [ScreenReturnRole::Camera, ScreenReturnRole::Off] {
        let (next, effects) = step_local_video(
            LocalVideoState::StartingScreen { return_to },
            LocalVideoEvent::StopAll,
        );
        assert_eq!(next, LocalVideoState::Off);
        assert!(effects.contains(&LocalVideoEffect::Publish));
        assert!(effects.contains(&LocalVideoEffect::StopCapture));
        assert!(effects.contains(&LocalVideoEffect::ReleaseScreen));
        assert!(effects.contains(&LocalVideoEffect::StopLocalVideoPlane));
        assert!(!effects.contains(&LocalVideoEffect::RestoreCamera));
    }
}

#[tokio::test]
async fn stop_all_during_screen_with_camera_return_never_restarts_camera() {
    let rig = Rig::new();
    rig.events();
    let io = Arc::new(RecordingVideoIo::new());
    let signals = FakeSignals::new(true);
    let video_state = VideoState::On(PeerVideo::On);
    let local_video = LocalVideoState::Screen {
        return_to: ScreenReturnRole::Camera,
    };
    let target = FakeTarget(Mutex::new(FakeTargetState {
        seq: 1,
        local_video,
        screen_cancel: ScreenStartCancel::Idle,
        video_state,
        prompt_seq: 0,
        call_state: sample_call(video_state.to_domain(), local_video.to_domain()),
        io: Some(io.clone()),
        action_lock: Arc::new(tokio::sync::Mutex::new(())),
        signals: signals.clone(),
    }));

    run_stop_all_local_video(&rig.core, &target).await;

    assert!(io.screen_stops.load(Ordering::SeqCst) >= 1);
    assert_eq!(io.camera_stops.load(Ordering::SeqCst), 1);
    assert_eq!(io.camera_restarts.load(Ordering::SeqCst), 0);
    assert_eq!(signals.screen_share_stops.load(Ordering::SeqCst), 1);
    assert_eq!(signals.video_stops.load(Ordering::SeqCst), 1);

    let guard = target.0.lock().unwrap_or_else(PoisonError::into_inner);
    assert_eq!(guard.local_video, LocalVideoState::Off);
    assert!(matches!(guard.screen_cancel, ScreenStartCancel::Idle));
    assert_eq!(guard.video_state, VideoState::PeerOnly);
    assert!(!guard.video_state.local_camera_on());

    let updates = active_call_updates(rig.events());
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].local_video_state, CallLocalVideoState::Off);
    assert_eq!(updates[0].video, CallVideoState::PeerOnly);
    assert!(!updates[0].video.local_camera_on());
}

#[tokio::test]
async fn stop_all_during_starting_screen_cancels_portal_without_camera_restart() {
    let rig = Rig::new();
    rig.events();
    let io = Arc::new(RecordingVideoIo::new());
    let signals = FakeSignals::new(true);
    let cancel = Arc::new(ScreenShareCancellation::new().expect("cancel token"));
    let video_state = VideoState::On(PeerVideo::On);
    let local_video = LocalVideoState::StartingScreen {
        return_to: ScreenReturnRole::Camera,
    };
    let target = FakeTarget(Mutex::new(FakeTargetState {
        seq: 2,
        local_video,
        screen_cancel: ScreenStartCancel::Active(cancel.clone()),
        video_state,
        prompt_seq: 0,
        call_state: sample_call(video_state.to_domain(), local_video.to_domain()),
        io: Some(io.clone()),
        action_lock: Arc::new(tokio::sync::Mutex::new(())),
        signals: signals.clone(),
    }));

    run_stop_all_local_video(&rig.core, &target).await;

    assert!(cancel.is_cancelled());
    assert!(io.screen_stops.load(Ordering::SeqCst) >= 1);
    assert_eq!(io.camera_stops.load(Ordering::SeqCst), 1);
    assert_eq!(io.camera_restarts.load(Ordering::SeqCst), 0);
    assert_eq!(signals.screen_share_stops.load(Ordering::SeqCst), 0);
    assert_eq!(signals.video_stops.load(Ordering::SeqCst), 1);

    let guard = target.0.lock().unwrap_or_else(PoisonError::into_inner);
    assert_eq!(guard.local_video, LocalVideoState::Off);
    assert!(matches!(guard.screen_cancel, ScreenStartCancel::Idle));
    assert!(!guard.video_state.local_camera_on());

    let updates = active_call_updates(rig.events());
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].local_video_state, CallLocalVideoState::Off);
    assert!(!updates[0].video.local_camera_on());
}

#[tokio::test]
async fn stop_all_during_camera_stops_capture_and_transitions_to_off() {
    let rig = Rig::new();
    rig.events();
    let io = Arc::new(RecordingVideoIo::new());
    let signals = FakeSignals::new(true);
    let video_state = VideoState::On(PeerVideo::Off);
    let local_video = LocalVideoState::Camera;
    let target = FakeTarget(Mutex::new(FakeTargetState {
        seq: 3,
        local_video,
        screen_cancel: ScreenStartCancel::Idle,
        video_state,
        prompt_seq: 0,
        call_state: sample_call(video_state.to_domain(), local_video.to_domain()),
        io: Some(io.clone()),
        action_lock: Arc::new(tokio::sync::Mutex::new(())),
        signals: signals.clone(),
    }));

    run_stop_all_local_video(&rig.core, &target).await;

    assert_eq!(io.screen_stops.load(Ordering::SeqCst), 1);
    assert_eq!(io.camera_stops.load(Ordering::SeqCst), 1);
    assert_eq!(io.camera_restarts.load(Ordering::SeqCst), 0);
    assert_eq!(signals.screen_share_stops.load(Ordering::SeqCst), 0);
    assert_eq!(signals.video_stops.load(Ordering::SeqCst), 1);

    let guard = target.0.lock().unwrap_or_else(PoisonError::into_inner);
    assert_eq!(guard.local_video, LocalVideoState::Off);
    assert_eq!(guard.video_state, VideoState::Off);

    let updates = active_call_updates(rig.events());
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].local_video_state, CallLocalVideoState::Off);
    assert_eq!(updates[0].video, CallVideoState::Off);
    assert!(!updates[0].video.local_camera_on());
}

#[tokio::test]
async fn stop_all_during_pure_audio_call_is_noop() {
    let rig = Rig::new();
    rig.events();
    let io = Arc::new(RecordingVideoIo::new());
    let signals = FakeSignals::new(false);
    let target = FakeTarget(Mutex::new(FakeTargetState {
        seq: 4,
        local_video: LocalVideoState::Off,
        screen_cancel: ScreenStartCancel::Idle,
        video_state: VideoState::Off,
        prompt_seq: 0,
        call_state: sample_call(CallVideoState::Off, CallLocalVideoState::Off),
        io: Some(io.clone()),
        action_lock: Arc::new(tokio::sync::Mutex::new(())),
        signals: signals.clone(),
    }));

    run_stop_all_local_video(&rig.core, &target).await;

    assert_eq!(io.screen_stops.load(Ordering::SeqCst), 0);
    assert_eq!(io.camera_stops.load(Ordering::SeqCst), 0);
    assert_eq!(io.camera_restarts.load(Ordering::SeqCst), 0);
    assert_eq!(signals.screen_share_stops.load(Ordering::SeqCst), 0);
    assert_eq!(signals.video_stops.load(Ordering::SeqCst), 0);
    assert!(active_call_updates(rig.events()).is_empty());
}

#[tokio::test]
async fn stop_all_during_stopping_screen_never_restarts_camera() {
    let rig = Rig::new();
    rig.events();
    let io = Arc::new(RecordingVideoIo::new());
    let signals = FakeSignals::new(true);
    let video_state = VideoState::On(PeerVideo::On);
    let local_video = LocalVideoState::StoppingScreen {
        return_to: ScreenReturnRole::Camera,
    };
    let target = FakeTarget(Mutex::new(FakeTargetState {
        seq: 5,
        local_video,
        screen_cancel: ScreenStartCancel::Idle,
        video_state,
        prompt_seq: 0,
        call_state: sample_call(video_state.to_domain(), local_video.to_domain()),
        io: Some(io.clone()),
        action_lock: Arc::new(tokio::sync::Mutex::new(())),
        signals: signals.clone(),
    }));

    run_stop_all_local_video(&rig.core, &target).await;

    assert!(io.screen_stops.load(Ordering::SeqCst) >= 1);
    assert_eq!(io.camera_stops.load(Ordering::SeqCst), 1);
    assert_eq!(io.camera_restarts.load(Ordering::SeqCst), 0);
    assert_eq!(signals.screen_share_stops.load(Ordering::SeqCst), 1);
    assert_eq!(signals.video_stops.load(Ordering::SeqCst), 1);
    let updates = active_call_updates(rig.events());
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].local_video_state, CallLocalVideoState::Off);
    assert!(!updates[0].video.local_camera_on());
}

#[tokio::test]
async fn stop_all_with_held_lock_cancels_and_downgrades_before_waiting() {
    let rig = Rig::new();
    rig.events();
    let io = Arc::new(RecordingVideoIo::new());
    let signals = FakeSignals::new(true);
    let action_lock = Arc::new(tokio::sync::Mutex::new(()));
    let held = action_lock.clone().lock_owned().await;
    let cancel = Arc::new(ScreenShareCancellation::new().expect("cancel token"));
    let video_state = VideoState::On(PeerVideo::On);
    let local_video = LocalVideoState::StartingScreen {
        return_to: ScreenReturnRole::Camera,
    };
    let target = Arc::new(FakeTarget(Mutex::new(FakeTargetState {
        seq: 6,
        local_video,
        screen_cancel: ScreenStartCancel::Active(cancel.clone()),
        video_state,
        prompt_seq: 0,
        call_state: sample_call(video_state.to_domain(), local_video.to_domain()),
        io: Some(io.clone()),
        action_lock,
        signals: signals.clone(),
    })));
    let task = {
        let core = rig.core.clone();
        let target = target.clone();
        tokio::spawn(async move {
            run_stop_all_local_video(&core, target.as_ref()).await;
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    assert!(cancel.is_cancelled());
    assert!(io.screen_stops.load(Ordering::SeqCst) >= 1);
    {
        let guard = target.0.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(
            guard.local_video,
            LocalVideoState::StartingScreen {
                return_to: ScreenReturnRole::Off,
            }
        );
    }
    drop(held);
    tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .expect("task finishes")
        .expect("task joins");
    assert_eq!(io.camera_restarts.load(Ordering::SeqCst), 0);
    assert_eq!(io.camera_stops.load(Ordering::SeqCst), 1);
    assert_eq!(signals.video_stops.load(Ordering::SeqCst), 1);
    let guard = target.0.lock().unwrap_or_else(PoisonError::into_inner);
    assert_eq!(guard.local_video, LocalVideoState::Off);
    assert!(!guard.video_state.local_camera_on());
    let updates = active_call_updates(rig.events());
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].local_video_state, CallLocalVideoState::Off);
    assert!(!updates[0].video.local_camera_on());
}

#[tokio::test]
async fn stop_all_during_screen_with_off_return_and_video_off_publishes_off() {
    let rig = Rig::new();
    rig.events();
    let io = Arc::new(RecordingVideoIo::new());
    let signals = FakeSignals::new(true);
    let video_state = VideoState::Off;
    let local_video = LocalVideoState::Screen {
        return_to: ScreenReturnRole::Off,
    };
    let target = FakeTarget(Mutex::new(FakeTargetState {
        seq: 7,
        local_video,
        screen_cancel: ScreenStartCancel::Idle,
        video_state,
        prompt_seq: 0,
        call_state: sample_call(video_state.to_domain(), local_video.to_domain()),
        io: Some(io.clone()),
        action_lock: Arc::new(tokio::sync::Mutex::new(())),
        signals: signals.clone(),
    }));

    run_stop_all_local_video(&rig.core, &target).await;

    assert!(io.screen_stops.load(Ordering::SeqCst) >= 1);
    assert_eq!(io.camera_stops.load(Ordering::SeqCst), 1);
    assert_eq!(io.camera_restarts.load(Ordering::SeqCst), 0);
    assert_eq!(signals.screen_share_stops.load(Ordering::SeqCst), 1);
    assert_eq!(signals.video_stops.load(Ordering::SeqCst), 1);
    let updates = active_call_updates(rig.events());
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].local_video_state, CallLocalVideoState::Off);
    assert!(!updates[0].video.local_camera_on());
}
