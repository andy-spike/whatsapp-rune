use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use whatsapp_rust::async_channel;
use whatsapp_rust::voip::{VideoState as PeerSignalState, VideoUpgradeToken};

use super::video_state::{
    peer_state_event, step_video, PeerVideo, VideoEffect, VideoEvent, VideoState,
};
use super::video_actions::open_call_video;
use super::*;
use crate::domain::{AppSettings, CallPeerVideo, CallVideoState};
use crate::media::voip_video::{
    FfmpegVoipVideo, LatestFrameSlot, VoipVideoError, VoipVideoIo, VoipVideoOpener,
    VoipVideoRequest, VoipVideoSink, VoipVideoSource,
};
use crate::whatsapp::test_support::*;

struct FakeVideoIo {
    source: VoipVideoSource,
    sink: VoipVideoSink,
    stops: Arc<AtomicUsize>,
    camera_stops: Arc<AtomicUsize>,
    restarts: Arc<AtomicUsize>,
    stopped: AtomicBool,
    requester: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    _out_tx: whatsapp_rust::async_channel::Sender<Vec<u8>>,
    _sink_rx: whatsapp_rust::async_channel::Receiver<whatsapp_rust::voip::VideoFrame>,
}

impl FakeVideoIo {
    fn new(
        stops: Arc<AtomicUsize>,
        camera_stops: Arc<AtomicUsize>,
        restarts: Arc<AtomicUsize>,
    ) -> Self {
        let (out_tx, out_rx) = async_channel::bounded(1);
        let (sink_tx, sink_rx) = async_channel::bounded(1);
        Self {
            source: VoipVideoSource::new(out_rx),
            sink: VoipVideoSink::new(sink_tx),
            stops,
            camera_stops,
            restarts,
            stopped: AtomicBool::new(false),
            requester: Mutex::new(None),
            _out_tx: out_tx,
            _sink_rx: sink_rx,
        }
    }
}

impl VoipVideoIo for FakeVideoIo {
    fn source(&self) -> VoipVideoSource {
        self.source.clone()
    }

    fn sink(&self) -> VoipVideoSink {
        self.sink.clone()
    }

    fn restart_camera(&self, _camera: Option<String>) -> std::result::Result<(), VoipVideoError> {
        self.restarts.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn stop_camera(&self) {
        self.camera_stops.fetch_add(1, Ordering::Relaxed);
    }

    fn stop(&self) {
        if !self.stopped.swap(true, Ordering::AcqRel) {
            self.stops.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn set_keyframe_requester(&self, requester: Arc<dyn Fn() + Send + Sync>) {
        *self.requester.lock().unwrap() = Some(requester);
    }
}

struct FakeVideoOpener {
    local: LatestFrameSlot,
    peer: LatestFrameSlot,
    fail: Option<&'static str>,
    opens: Arc<AtomicUsize>,
    stops: Arc<AtomicUsize>,
    camera_stops: Arc<AtomicUsize>,
    restarts: Arc<AtomicUsize>,
    last_camera: Mutex<Option<Option<String>>>,
}

impl FakeVideoOpener {
    fn working() -> Self {
        Self {
            local: LatestFrameSlot::new(),
            peer: LatestFrameSlot::new(),
            fail: None,
            opens: Arc::new(AtomicUsize::new(0)),
            stops: Arc::new(AtomicUsize::new(0)),
            camera_stops: Arc::new(AtomicUsize::new(0)),
            restarts: Arc::new(AtomicUsize::new(0)),
            last_camera: Mutex::new(None),
        }
    }

    fn failing(message: &'static str) -> Self {
        Self {
            fail: Some(message),
            ..Self::working()
        }
    }
}

impl VoipVideoOpener for FakeVideoOpener {
    fn open(
        &self,
        request: VoipVideoRequest,
    ) -> std::result::Result<Box<dyn VoipVideoIo>, VoipVideoError> {
        self.opens.fetch_add(1, Ordering::Relaxed);
        *self.last_camera.lock().unwrap() = Some(request.camera);
        if let Some(message) = self.fail {
            return Err(VoipVideoError::new(message));
        }
        Ok(Box::new(FakeVideoIo::new(
            self.stops.clone(),
            self.camera_stops.clone(),
            self.restarts.clone(),
        )))
    }

    fn local_slot(&self) -> LatestFrameSlot {
        self.local.clone()
    }

    fn peer_slot(&self) -> LatestFrameSlot {
        self.peer.clone()
    }
}

#[test]
fn video_state_machine_covers_local_lifecycle_and_peer_requests() {
    assert_eq!(
        step_video(VideoState::Off, VideoEvent::LocalStartRequested),
        (VideoState::Requesting, vec![VideoEffect::Publish])
    );
    assert_eq!(
        step_video(VideoState::Requesting, VideoEvent::PeerAccepted),
        (
            VideoState::On(PeerVideo::On),
            vec![VideoEffect::Publish]
        )
    );
    assert_eq!(
        step_video(VideoState::Requesting, VideoEvent::PeerEnabled),
        (
            VideoState::On(PeerVideo::On),
            vec![VideoEffect::Publish]
        )
    );
    assert_eq!(
        step_video(VideoState::Requesting, VideoEvent::PeerRequested(None)),
        (
            VideoState::On(PeerVideo::On),
            vec![VideoEffect::Publish]
        )
    );
    assert_eq!(
        step_video(VideoState::Off, VideoEvent::PeerRequested(None)),
        (VideoState::Off, Vec::new())
    );
    assert_eq!(
        step_video(
            VideoState::On(PeerVideo::On),
            VideoEvent::LocalStopped
        ),
        (VideoState::PeerOnly, vec![VideoEffect::Publish])
    );
    assert_eq!(
        step_video(VideoState::PeerOnly, VideoEvent::LocalResumed),
        (
            VideoState::On(PeerVideo::On),
            vec![VideoEffect::Publish]
        )
    );
    assert_eq!(
        step_video(
            VideoState::PeerOnly,
            VideoEvent::LocalStopped
        ),
        (VideoState::PeerOnly, Vec::new())
    );
    assert_eq!(
        step_video(VideoState::On(PeerVideo::On), VideoEvent::PeerStopped),
        (
            VideoState::On(PeerVideo::Off),
            vec![VideoEffect::Publish]
        )
    );
    assert_eq!(
        step_video(VideoState::On(PeerVideo::Off), VideoEvent::PeerEnabled),
        (
            VideoState::On(PeerVideo::On),
            vec![VideoEffect::Publish]
        )
    );
    assert_eq!(
        step_video(VideoState::PeerOnly, VideoEvent::PeerStopped),
        (VideoState::Off, vec![VideoEffect::Publish])
    );
    assert_eq!(
        step_video(VideoState::Requesting, VideoEvent::PeerStopped),
        (VideoState::Requesting, Vec::new())
    );
    assert_eq!(
        step_video(VideoState::PeerRequesting(VideoUpgradeToken::from_parts(1, 1)), VideoEvent::PeerStopped),
        (VideoState::Off, vec![VideoEffect::Publish])
    );
    assert_eq!(
        step_video(VideoState::Off, VideoEvent::LocalFailed),
        (
            VideoState::Failed(PeerVideo::Off),
            vec![VideoEffect::Publish]
        )
    );
    assert_eq!(
        step_video(VideoState::PeerOnly, VideoEvent::LocalFailed),
        (
            VideoState::Failed(PeerVideo::On),
            vec![VideoEffect::Publish]
        )
    );
    assert_eq!(
        step_video(
            VideoState::Failed(PeerVideo::Off),
            VideoEvent::LocalStartRequested
        ),
        (VideoState::Requesting, vec![VideoEffect::Publish])
    );
    assert_eq!(
        step_video(VideoState::Off, VideoEvent::LocalStarted),
        (
            VideoState::On(PeerVideo::On),
            vec![VideoEffect::Publish]
        )
    );
    assert_eq!(
        step_video(
            VideoState::Off,
            VideoEvent::PeerRequested(Some(VideoUpgradeToken::from_parts(7, 2)))
        ),
        (
            VideoState::PeerRequesting(VideoUpgradeToken::from_parts(7, 2)),
            vec![VideoEffect::Publish]
        )
    );
    assert_eq!(
        step_video(
            VideoState::PeerRequesting(VideoUpgradeToken::from_parts(7, 2)),
            VideoEvent::LocalAcceptCompleted
        ),
        (
            VideoState::On(PeerVideo::On),
            vec![VideoEffect::Publish]
        )
    );
    assert_eq!(
        step_video(
            VideoState::PeerRequesting(VideoUpgradeToken::from_parts(7, 2)),
            VideoEvent::LocalAcceptExpired
        ),
        (VideoState::Off, vec![VideoEffect::Publish])
    );
}

#[test]
fn peer_request_tokens_replace_and_stale_tokens_are_discarded() {
    let first = VideoUpgradeToken::from_parts(3, 1);
    let second = VideoUpgradeToken::from_parts(3, 2);
    let (state, _) = step_video(
        VideoState::Off,
        VideoEvent::PeerRequested(Some(first)),
    );
    assert_eq!(state.peer_request_token(), Some(first));
    let (state, _) = step_video(
        state,
        VideoEvent::PeerRequested(Some(second)),
    );
    assert_eq!(state.peer_request_token(), Some(second));
    assert_ne!(state.peer_request_token(), Some(first));
    let (state, _) = step_video(state, VideoEvent::PeerWithdrew);
    assert_eq!(state, VideoState::Off);
    assert_eq!(state.peer_request_token(), None);
    let (state, _) = step_video(state, VideoEvent::LocalAcceptExpired);
    assert_eq!(state, VideoState::Off);
}

#[test]
fn video_state_machine_stops_camera_on_reject_and_withdraw() {
    let (next, effects) = step_video(VideoState::Requesting, VideoEvent::PeerRejected);
    assert_eq!(next, VideoState::Failed(PeerVideo::Off));
    assert!(effects.contains(&VideoEffect::StopLocalCamera));
    let (next, effects) = step_video(VideoState::On(PeerVideo::On), VideoEvent::PeerWithdrew);
    assert_eq!(next, VideoState::Off);
    assert!(effects.contains(&VideoEffect::StopLocalCamera));
    let (next, effects) = step_video(
        VideoState::On(PeerVideo::On),
        VideoEvent::PeerStopped,
    );
    assert_eq!(next, VideoState::On(PeerVideo::Off));
    assert!(!effects.contains(&VideoEffect::StopLocalCamera));
    let (next, effects) = step_video(
        VideoState::PeerRequesting(VideoUpgradeToken::from_parts(4, 1)),
        VideoEvent::PeerWithdrew,
    );
    assert_eq!(next, VideoState::Off);
    assert!(!effects.contains(&VideoEffect::StopLocalCamera));
    let (next, effects) = step_video(
        VideoState::PeerRequesting(VideoUpgradeToken::from_parts(4, 1)),
        VideoEvent::PeerRejected,
    );
    assert_eq!(
        next,
        VideoState::PeerRequesting(VideoUpgradeToken::from_parts(4, 1))
    );
    assert!(!effects.contains(&VideoEffect::StopLocalCamera));
    let (next, effects) = step_video(
        VideoState::On(PeerVideo::Off),
        VideoEvent::LocalFailed,
    );
    assert_eq!(next, VideoState::Failed(PeerVideo::Off));
    assert!(effects.contains(&VideoEffect::StopLocalCamera));
}

#[test]
fn peer_state_event_maps_library_signaling_states() {
    let token = VideoUpgradeToken::from_parts(2, 5);
    assert_eq!(
        peer_state_event(PeerSignalState::UpgradeRequestV2, Some(token)),
        Some(VideoEvent::PeerRequested(Some(token)))
    );
    assert_eq!(
        peer_state_event(PeerSignalState::UpgradeRequest, None),
        Some(VideoEvent::PeerRequested(None))
    );
    assert_eq!(
        peer_state_event(PeerSignalState::UpgradeAccept, None),
        Some(VideoEvent::PeerAccepted)
    );
    assert_eq!(
        peer_state_event(PeerSignalState::Enabled, None),
        Some(VideoEvent::PeerEnabled)
    );
    assert_eq!(
        peer_state_event(PeerSignalState::Stopped, None),
        Some(VideoEvent::PeerStopped)
    );
    assert_eq!(
        peer_state_event(PeerSignalState::Paused, None),
        Some(VideoEvent::PeerPaused)
    );
    assert_eq!(
        peer_state_event(PeerSignalState::UpgradeReject, None),
        Some(VideoEvent::PeerRejected)
    );
    assert_eq!(
        peer_state_event(PeerSignalState::UpgradeRejectByTimeout, None),
        Some(VideoEvent::PeerRejected)
    );
    for state in [
        PeerSignalState::Disabled,
        PeerSignalState::UpgradeCancel,
        PeerSignalState::UpgradeCancelByTimeout,
        PeerSignalState::Error,
    ] {
        assert_eq!(
            peer_state_event(state, None),
            Some(VideoEvent::PeerWithdrew)
        );
    }
    assert_eq!(peer_state_event(PeerSignalState::Unknown(99), None), None);
}

#[test]
fn video_state_converts_to_domain_variants() {
    assert_eq!(VideoState::Off.to_domain(), CallVideoState::Off);
    assert_eq!(
        VideoState::Requesting.to_domain(),
        CallVideoState::Requesting
    );
    assert_eq!(
        VideoState::PeerRequesting(VideoUpgradeToken::from_parts(1, 1)).to_domain(),
        CallVideoState::PeerRequesting
    );
    assert_eq!(
        VideoState::On(PeerVideo::On).to_domain(),
        CallVideoState::On(CallPeerVideo::On)
    );
    assert_eq!(
        VideoState::On(PeerVideo::Off).to_domain(),
        CallVideoState::On(CallPeerVideo::Off)
    );
    assert_eq!(VideoState::PeerOnly.to_domain(), CallVideoState::PeerOnly);
    assert_eq!(
        VideoState::Failed(PeerVideo::On).to_domain(),
        CallVideoState::Failed(CallPeerVideo::On)
    );
    assert_eq!(
        VideoState::Failed(PeerVideo::Off).to_domain(),
        CallVideoState::Failed(CallPeerVideo::Off)
    );
    assert!(CallVideoState::On(CallPeerVideo::On).shows_video());
    assert!(CallVideoState::PeerOnly.peer_camera_on());
    assert!(!CallVideoState::Off.shows_video());
    assert!(CallVideoState::On(CallPeerVideo::On).local_camera_on());
    assert!(!CallVideoState::PeerOnly.local_camera_on());
}

#[test]
fn old_json_defaults_video_state_and_camera_setting() {
    let call: ActiveCallState = serde_json::from_value(serde_json::json!({
        "call_id": "old-call",
        "peer_chat": null,
        "title": "Ada",
        "is_group": false,
        "is_video": false,
        "phase": "Connected",
        "connected_at": 100,
        "muted": false,
        "speaker_muted": false,
        "participants": [],
        "call_link_url": null
    }))
    .expect("old active call row");
    assert_eq!(call.video, CallVideoState::Off);
    let settings: AppSettings = serde_json::from_value(serde_json::json!({
        "theme": "Dark",
        "notifications_enabled": true,
        "notification_preview": true,
        "keep_running_in_tray": true,
        "auto_download_images": true,
        "sidebar_width": null,
        "drawer_width": null
    }))
    .expect("old settings row");
    assert_eq!(settings.video_camera, None);
}

#[test]
fn open_call_video_passes_camera_setting_and_reports_failure() {
    let rig = Rig::new();
    let mut settings = rig.core.settings();
    settings.video_camera = Some("/dev/video9".into());
    rig.core.set_settings(settings);
    let opener = Arc::new(FakeVideoOpener::working());
    let dynamic: Arc<dyn VoipVideoOpener> = opener.clone();
    let io = open_call_video(&rig.core, &dynamic, None).expect("fake video io");
    assert_eq!(
        *opener.last_camera.lock().unwrap(),
        Some(Some("/dev/video9".to_owned()))
    );
    assert_eq!(opener.opens.load(Ordering::Relaxed), 1);
    io.restart_camera(None).expect("restart");
    assert_eq!(opener.restarts.load(Ordering::Relaxed), 1);
    io.stop_camera();
    assert_eq!(opener.camera_stops.load(Ordering::Relaxed), 1);
    let _ = io.source();
    let _ = io.sink();
    io.stop();
    io.stop();
    assert_eq!(opener.stops.load(Ordering::Relaxed), 1);

    let failing = Arc::new(FakeVideoOpener::failing("No camera was found."));
    let dynamic: Arc<dyn VoipVideoOpener> = failing.clone();
    let error = open_call_video(&rig.core, &dynamic, None)
        .err()
        .expect("missing camera");
    assert_eq!(error, "No camera was found.");
}

#[test]
fn active_video_cleanup_stops_the_io() {
    let opener = Arc::new(FakeVideoOpener::working());
    let dynamic: Arc<dyn VoipVideoOpener> = opener.clone();
    let rig = Rig::new();
    let io = open_call_video(&rig.core, &dynamic, None).expect("fake video io");
    let (failures, _failures_rx) = async_channel::bounded(1);
    let active = ActiveVideo::new(VideoState::On(PeerVideo::On), Some(io), failures);
    active.stop();
    active.stop();
    assert_eq!(opener.stops.load(Ordering::Relaxed), 1);
    let opener = Arc::new(FakeVideoOpener::working());
    let dynamic: Arc<dyn VoipVideoOpener> = opener.clone();
    let io = open_call_video(&rig.core, &dynamic, None).expect("fake video io");
    let (failures, _failures_rx) = async_channel::bounded(1);
    let active = ActiveVideo::new(VideoState::On(PeerVideo::On), Some(io), failures);
    drop(active);
    assert_eq!(opener.stops.load(Ordering::Relaxed), 1);
}

#[test]
fn start_video_call_offline_warns_without_opening_camera() {
    let rig = Rig::new();
    let opener = Arc::new(FakeVideoOpener::working());
    let audio: Arc<dyn crate::media::VoipAudioOpener> =
        crate::media::unavailable_voip_audio();
    let manager = VoipManager::with_media(audio, opener.clone());
    rig.events();
    manager.start_video_call(&rig.core, None, ChatId::new(ANA));
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true }
            if message == "Connect to WhatsApp before starting a call"
    )));
    assert_eq!(opener.opens.load(Ordering::Relaxed), 0);
}

#[test]
fn unavailable_video_accepts_for_voice_fallback_message() {
    let rig = Rig::new();
    rig.events();
    manager_accept_offline(&rig);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true }
            if message == "Connect to WhatsApp before starting a call"
    )));
}

fn manager_accept_offline(rig: &Rig) {
    let manager = VoipManager::new();
    manager.accept_call(&rig.core, None, "missing".into(), true);
}

#[test]
fn ffmpeg_opener_reports_missing_camera_without_touching_devices() {
    let opener = FfmpegVoipVideo::new();
    let error = opener
        .open(VoipVideoRequest {
            camera: Some("/dev/does-not-exist-rune".into()),
            failures: None,
            defer_camera: false,
        })
        .err()
        .expect("missing camera");
    assert_eq!(error.message(), "No camera was found.");
}

#[test]
fn video_prompt_sequence_advances_for_new_peer_requests() {
    let mut state = VideoState::Off;
    let first = VideoUpgradeToken::from_parts(1, 1);
    let second = VideoUpgradeToken::from_parts(1, 2);
    let (next, _) = step_video(state, VideoEvent::PeerRequested(Some(first)));
    state = next;
    assert_eq!(state.peer_request_token(), Some(first));
    let (next, _) = step_video(state, VideoEvent::PeerRequested(Some(second)));
    assert_eq!(next.peer_request_token(), Some(second));
}

#[test]
fn deferred_camera_open_does_not_open_the_camera_until_after_admission() {
    let opener = FfmpegVoipVideo::new();
    let io = opener
        .open(VoipVideoRequest {
            camera: Some("/dev/does-not-exist-rune".into()),
            failures: None,
            defer_camera: true,
        })
        .expect("deferred open does not resolve the camera");
    let error = io
        .restart_camera(Some("/dev/does-not-exist-rune".into()))
        .expect_err("camera is only resolved when later attached");
    assert_eq!(error.message(), "No camera was found.");
    io.stop();
}
