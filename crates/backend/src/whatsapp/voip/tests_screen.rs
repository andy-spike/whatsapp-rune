use super::*;
use crate::domain::CallLocalVideoState;
use crate::media::{ScreenShareError, unavailable_screen_share};
use crate::whatsapp::test_support::*;

#[test]
fn local_video_state_machine_covers_off_camera_screen_and_failures() {
    let (next, effects) = step_local_video(LocalVideoState::Off, LocalVideoEvent::StartScreen);
    assert_eq!(
        next,
        LocalVideoState::StartingScreen {
            return_to: ScreenReturnRole::Off
        }
    );
    assert_eq!(
        effects,
        vec![
            LocalVideoEffect::Publish,
            LocalVideoEffect::BeginScreenStart
        ]
    );
    let (next, effects) = step_local_video(next, LocalVideoEvent::ScreenStarted);
    assert_eq!(
        next,
        LocalVideoState::Screen {
            return_to: ScreenReturnRole::Off
        }
    );
    assert_eq!(effects, vec![LocalVideoEffect::Publish]);
    let (next, effects) = step_local_video(next, LocalVideoEvent::StopScreen);
    assert_eq!(
        next,
        LocalVideoState::StoppingScreen {
            return_to: ScreenReturnRole::Off
        }
    );
    assert!(effects.contains(&LocalVideoEffect::StopCapture));
    let (next, effects) = step_local_video(next, LocalVideoEvent::ScreenStopped);
    assert_eq!(next, LocalVideoState::Off);
    assert!(effects.contains(&LocalVideoEffect::StopLocalVideoPlane));

    let (next, _) = step_local_video(LocalVideoState::Camera, LocalVideoEvent::StartScreen);
    assert_eq!(
        next,
        LocalVideoState::StartingScreen {
            return_to: ScreenReturnRole::Camera
        }
    );
    let (next, _) = step_local_video(next, LocalVideoEvent::ScreenStarted);
    assert_eq!(
        next,
        LocalVideoState::Screen {
            return_to: ScreenReturnRole::Camera
        }
    );
    let (next, _) = step_local_video(next, LocalVideoEvent::CaptureFailed);
    assert_eq!(
        next,
        LocalVideoState::StoppingScreen {
            return_to: ScreenReturnRole::Camera
        }
    );
    let (next, effects) = step_local_video(next, LocalVideoEvent::ScreenStopped);
    assert_eq!(next, LocalVideoState::Camera);
    assert!(effects.contains(&LocalVideoEffect::RestoreCamera));

    let (failed, effects) = step_local_video(
        LocalVideoState::StartingScreen {
            return_to: ScreenReturnRole::Camera,
        },
        LocalVideoEvent::ScreenStartFailed,
    );
    assert_eq!(failed, LocalVideoState::Camera);
    assert!(effects.contains(&LocalVideoEffect::StopCapture));
    assert!(effects.contains(&LocalVideoEffect::ReleaseScreen));

    let (camera, _) = step_local_video(LocalVideoState::Off, LocalVideoEvent::CameraStarted);
    assert_eq!(camera, LocalVideoState::Camera);
    let (off, _) = step_local_video(camera, LocalVideoEvent::CameraStopped);
    assert_eq!(off, LocalVideoState::Off);
}

#[test]
fn local_video_domain_mapping_exposes_role_and_transitions() {
    assert_eq!(
        LocalVideoState::StartingScreen {
            return_to: ScreenReturnRole::Camera
        }
        .to_domain(),
        CallLocalVideoState::StartingScreen {
            previous: crate::domain::CallLocalVideoRole::Camera
        }
    );
    assert_eq!(
        LocalVideoState::StoppingScreen {
            return_to: ScreenReturnRole::Off
        }
        .to_domain(),
        CallLocalVideoState::StoppingScreen {
            returning: crate::domain::CallLocalVideoRole::Off
        }
    );
    let screen = CallLocalVideoState::Screen;
    assert!(screen.is_sharing_screen());
    assert!(!screen.is_transitioning());
    assert_eq!(
        CallLocalVideoState::StartingScreen {
            previous: crate::domain::CallLocalVideoRole::Camera
        }
        .role(),
        crate::domain::CallLocalVideoRole::Camera
    );
    assert!(CallLocalVideoState::StoppingScreen {
        returning: crate::domain::CallLocalVideoRole::Camera
    }
    .is_transitioning());
    assert_eq!(initial_local_video(true), LocalVideoState::Camera);
    assert_eq!(initial_local_video(false), LocalVideoState::Off);
}

#[test]
fn unavailable_screen_provider_reports_friendly_error() {
    let provider = unavailable_screen_share();
    let cancel = crate::media::ScreenShareCancellation::new().expect("cancel token");
    let error = provider.acquire(&cancel).err().expect("unavailable");
    assert_eq!(error, ScreenShareError::Unavailable);
    assert_eq!(
        error.message(),
        "Screen sharing isn't available on this computer."
    );
}

#[test]
fn screen_share_controls_without_active_call_are_noops() {
    let rig = Rig::new();
    rig.events();
    let manager = VoipManager::new();
    manager.start_call_screen_share(&rig.core);
    manager.stop_call_screen_share(&rig.core);
    assert!(rig.events().is_empty());
}

struct FakeScreenIo {
    capture: std::sync::Mutex<Option<crate::media::voip_video::screen::ScreenCapture>>,
    stopped: Arc<std::sync::atomic::AtomicBool>,
    _out_tx: whatsapp_rust::async_channel::Sender<Vec<u8>>,
    source: crate::media::VoipVideoSource,
    sink: crate::media::VoipVideoSink,
    _sink_rx: whatsapp_rust::async_channel::Receiver<whatsapp_rust::voip::VideoFrame>,
    requester: std::sync::Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl FakeScreenIo {
    fn new(stopped: Arc<std::sync::atomic::AtomicBool>) -> Self {
        let (out_tx, out_rx) = whatsapp_rust::async_channel::bounded(1);
        let (sink_tx, sink_rx) = whatsapp_rust::async_channel::bounded(1);
        Self {
            capture: std::sync::Mutex::new(None),
            stopped,
            _out_tx: out_tx,
            source: crate::media::VoipVideoSource::new(out_rx),
            sink: crate::media::VoipVideoSink::new(sink_tx),
            _sink_rx: sink_rx,
            requester: std::sync::Mutex::new(None),
        }
    }
}

impl VoipVideoIo for FakeScreenIo {
    fn source(&self) -> crate::media::VoipVideoSource {
        self.source.clone()
    }

    fn sink(&self) -> crate::media::VoipVideoSink {
        self.sink.clone()
    }

    fn restart_camera(
        &self,
        _camera: Option<String>,
    ) -> std::result::Result<(), crate::media::VoipVideoError> {
        Ok(())
    }

    fn stop_camera(&self) {}

    fn start_screen(
        &self,
        lease: crate::media::ScreenSourceLease,
    ) -> std::result::Result<(), crate::media::VoipVideoError> {
        let (outbound, preview) =
            (crate::media::AuQueue::new(4, None), crate::media::AuQueue::new(4, None));
        let args = vec![
            "-q".to_string(),
            "fakesrc".to_string(),
            "is-live=true".to_string(),
            "!".to_string(),
            "fakesink".to_string(),
        ];
        let capture = crate::media::voip_video::screen::ScreenCapture::spawn_test(
            &args,
            std::process::Stdio::null(),
            None,
            outbound,
            preview,
            Some(lease),
        )?;
        *self.capture.lock().unwrap() = Some(capture);
        Ok(())
    }

    fn stop_screen(&self) {
        if let Some(capture) = self.capture.lock().unwrap().take() {
            capture.stop();
        }
        self.stopped
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn stop(&self) {
        self.stop_screen();
    }

    fn set_keyframe_requester(&self, requester: Arc<dyn Fn() + Send + Sync>) {
        *self.requester.lock().unwrap() = Some(requester);
    }
}

#[test]
fn active_video_hangup_stops_screen_capture_and_releases_portal() {
    let _video_test_lock = crate::media::voip_video::VIDEO_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let cleanup = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (stream, _) = std::os::unix::net::UnixStream::pair().expect("pair");
    let fd: std::os::fd::OwnedFd = stream.into();
    let lease = crate::media::ScreenSourceLease::new(
        crate::media::ScreenSource { fd, node_id: 9 },
        {
            let cleanup = cleanup.clone();
            move || cleanup.store(true, std::sync::atomic::Ordering::SeqCst)
        },
    );
    let io = FakeScreenIo::new(stopped.clone());
    io.start_screen(lease).expect("fake screen capture");
    let (failures, _failures_rx) = whatsapp_rust::async_channel::bounded(1);
    let active = ActiveVideo::new(
        VideoState::On(PeerVideo::On),
        Some(Box::new(io)),
        failures,
    );
    assert!(!cleanup.load(std::sync::atomic::Ordering::SeqCst));
    active.stop();
    assert!(stopped.load(std::sync::atomic::Ordering::SeqCst));
    assert!(cleanup.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn old_active_call_json_defaults_screen_fields() {
    let call: ActiveCallState = serde_json::from_value(serde_json::json!({
        "call_id": "old",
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
    .expect("old call");
    assert_eq!(call.local_video_state, CallLocalVideoState::Off);
    assert!(call.remote_screen_share.is_none());
}

#[tokio::test]
async fn stop_with_lock_held_kills_capture_before_acquiring_lock() {
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    let held = lock.clone().lock_owned().await;
    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let io: Arc<dyn VoipVideoIo> = Arc::new(FakeScreenIo::new(stopped.clone()));
    let cleanup = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (stream, _) = std::os::unix::net::UnixStream::pair().expect("pair");
    let fd: std::os::fd::OwnedFd = stream.into();
    let lease = crate::media::ScreenSourceLease::new(
        crate::media::ScreenSource { fd, node_id: 3 },
        {
            let cleanup = cleanup.clone();
            move || cleanup.store(true, std::sync::atomic::Ordering::SeqCst)
        },
    );
    io.start_screen(lease).expect("start fake screen");
    let entered = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let task = {
        let io = io.clone();
        let lock = lock.clone();
        let entered = entered.clone();
        tokio::spawn(async move {
            let _guard = super::screen_actions::stop_capture_then_lock(io, lock).await;
            entered.store(true, std::sync::atomic::Ordering::SeqCst);
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert!(
        stopped.load(std::sync::atomic::Ordering::SeqCst),
        "capture must stop before waiting for the lock"
    );
    assert!(cleanup.load(std::sync::atomic::Ordering::SeqCst));
    assert!(
        !entered.load(std::sync::atomic::Ordering::SeqCst),
        "task must still wait for the held lock"
    );
    drop(held);
    tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .expect("task finishes")
        .expect("task joins");
    assert!(entered.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn stop_during_start_cancels_portal_and_returns_to_previous_state() {
    let (next, effects) = step_local_video(LocalVideoState::Camera, LocalVideoEvent::StartScreen);
    assert!(matches!(next, LocalVideoState::StartingScreen { .. }));
    let cancel = Arc::new(crate::media::ScreenShareCancellation::new().expect("cancel token"));
    let cleaned = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let provider = {
        let cleaned = cleaned.clone();
        struct WaitingProvider {
            cleaned: Arc<std::sync::atomic::AtomicBool>,
        }
        impl crate::media::ScreenShareProvider for WaitingProvider {
            fn acquire(
                &self,
                cancel: &crate::media::ScreenShareCancellation,
            ) -> std::result::Result<crate::media::ScreenSourceLease, crate::media::ScreenShareError>
            {
                while !cancel.is_cancelled() {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                self.cleaned
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                Err(crate::media::ScreenShareError::Cancelled)
            }
        }
        Arc::new(WaitingProvider { cleaned })
    };
    let acquire = {
        let provider = provider.clone();
        let cancel = cancel.clone();
        std::thread::spawn(move || provider.acquire(&cancel))
    };
    cancel.cancel();
    let result = acquire.join().expect("acquire thread");
    assert!(matches!(
        result,
        Err(crate::media::ScreenShareError::Cancelled)
    ));
    assert!(cleaned.load(std::sync::atomic::Ordering::SeqCst));
    let (stopped, stop_effects) = step_local_video(next, LocalVideoEvent::StopScreen);
    assert_eq!(stopped, LocalVideoState::Camera);
    assert!(stop_effects.contains(&LocalVideoEffect::StopCapture));
    assert!(stop_effects.contains(&LocalVideoEffect::ReleaseScreen));
    assert_eq!(effects, vec![LocalVideoEffect::Publish, LocalVideoEffect::BeginScreenStart]);
}

#[test]
fn late_start_screen_after_io_stop_errors_and_drops_lease() {
    let io = crate::media::voip_video::local::FfmpegVideoIo::test_io();
    io.stop();
    let cleanup = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (stream, _) = std::os::unix::net::UnixStream::pair().expect("pair");
    let fd: std::os::fd::OwnedFd = stream.into();
    let lease = crate::media::ScreenSourceLease::new(
        crate::media::ScreenSource { fd, node_id: 5 },
        {
            let cleanup = cleanup.clone();
            move || cleanup.store(true, std::sync::atomic::Ordering::SeqCst)
        },
    );
    let error = io.start_screen(lease).expect_err("stopped io refuses");
    assert_eq!(error.message(), "Video calling is unavailable.");
    assert!(cleanup.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn screen_start_cancel_cancels_on_drop_and_explicit_cancel() {
    let token_drop = Arc::new(crate::media::ScreenShareCancellation::new().expect("token"));
    let guard_drop = ScreenStartCancel::Active(token_drop.clone());
    assert!(!token_drop.is_cancelled());
    drop(guard_drop);
    assert!(token_drop.is_cancelled());

    let token_explicit = Arc::new(crate::media::ScreenShareCancellation::new().expect("token"));
    let mut guard_explicit = ScreenStartCancel::Active(token_explicit.clone());
    assert!(!token_explicit.is_cancelled());
    guard_explicit.cancel();
    assert!(token_explicit.is_cancelled());
    assert!(matches!(guard_explicit, ScreenStartCancel::Idle));
}

fn sample_active_call_state(
    video: crate::domain::CallVideoState,
    local_video_state: CallLocalVideoState,
) -> ActiveCallState {
    ActiveCallState {
        call_id: "call-1".into(),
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
        call_link_url: None,
        video,
        video_prompt: 0,
        local_video_state,
        remote_screen_share: None,
    }
}

#[test]
fn stop_camera_leaves_screen_capture_running_and_stops_camera_capture() {
    let _video_test_lock = crate::media::voip_video::VIDEO_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let io = crate::media::voip_video::local::FfmpegVideoIo::test_io();
    let cleanup = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (stream, _) = std::os::unix::net::UnixStream::pair().expect("pair");
    let fd: std::os::fd::OwnedFd = stream.into();
    let lease = crate::media::ScreenSourceLease::new(
        crate::media::ScreenSource { fd, node_id: 11 },
        {
            let cleanup = cleanup.clone();
            move || cleanup.store(true, std::sync::atomic::Ordering::SeqCst)
        },
    );
    io.install_test_screen(lease);
    io.publish_test_local_frame();
    assert!(io.is_local_screen());
    assert!(io.has_local_frame());
    io.stop_camera();
    assert!(io.is_local_screen());
    assert!(io.has_local_frame());
    assert!(!cleanup.load(std::sync::atomic::Ordering::SeqCst));

    io.stop_screen();
    assert!(io.is_local_empty());
    assert!(!io.has_local_frame());
    assert!(cleanup.load(std::sync::atomic::Ordering::SeqCst));

    io.install_test_camera();
    io.publish_test_local_frame();
    assert!(io.is_local_camera());
    io.stop_screen();
    assert!(io.is_local_camera());
    assert!(io.has_local_frame());

    io.stop_camera();
    assert!(io.is_local_empty());
    assert!(!io.has_local_frame());
    io.stop();
}

#[test]
fn local_video_failure_routes_starting_screen_and_screen_to_recovery() {
    assert_eq!(
        classify_local_failure(LocalVideoState::StartingScreen {
            return_to: ScreenReturnRole::Off,
        }),
        LocalFailureRoute::ScreenRecovery
    );
    assert_eq!(
        classify_local_failure(LocalVideoState::StartingScreen {
            return_to: ScreenReturnRole::Camera,
        }),
        LocalFailureRoute::ScreenRecovery
    );
    assert_eq!(
        classify_local_failure(LocalVideoState::Screen {
            return_to: ScreenReturnRole::Off,
        }),
        LocalFailureRoute::ScreenRecovery
    );
    assert_eq!(
        classify_local_failure(LocalVideoState::Screen {
            return_to: ScreenReturnRole::Camera,
        }),
        LocalFailureRoute::ScreenRecovery
    );
    assert_eq!(
        classify_local_failure(LocalVideoState::StoppingScreen {
            return_to: ScreenReturnRole::Camera,
        }),
        LocalFailureRoute::IgnoreTransition
    );
    assert_eq!(
        classify_local_failure(LocalVideoState::Camera),
        LocalFailureRoute::CameraFailure
    );
    assert_eq!(
        classify_local_failure(LocalVideoState::Off),
        LocalFailureRoute::CameraFailure
    );
}

#[test]
fn peer_withdrew_during_screen_share_preserves_screen_and_downgrades_return_role() {
    let mut video = VideoState::On(PeerVideo::On);
    let mut prompt_seq = 0;
    let mut local_video = LocalVideoState::Screen {
        return_to: ScreenReturnRole::Camera,
    };
    let mut call_state = sample_active_call_state(video.to_domain(), local_video.to_domain());

    let outcome = apply_video_event_state(
        &mut video,
        &mut prompt_seq,
        &mut local_video,
        &mut call_state,
        VideoEvent::PeerWithdrew,
    );
    assert!(outcome.publish);
    assert!(!outcome.stop_camera);
    assert_eq!(video, VideoState::Off);
    assert_eq!(
        local_video,
        LocalVideoState::Screen {
            return_to: ScreenReturnRole::Off,
        }
    );
    assert_eq!(call_state.local_video_state, CallLocalVideoState::Screen);

    let mut video = VideoState::On(PeerVideo::On);
    let mut prompt_seq = 0;
    let mut local_video = LocalVideoState::StartingScreen {
        return_to: ScreenReturnRole::Camera,
    };
    let mut call_state = sample_active_call_state(video.to_domain(), local_video.to_domain());
    let outcome = apply_video_event_state(
        &mut video,
        &mut prompt_seq,
        &mut local_video,
        &mut call_state,
        VideoEvent::PeerWithdrew,
    );
    assert!(outcome.publish);
    assert!(!outcome.stop_camera);
    assert_eq!(
        local_video,
        LocalVideoState::StartingScreen {
            return_to: ScreenReturnRole::Off,
        }
    );
    assert_eq!(
        call_state.local_video_state,
        CallLocalVideoState::StartingScreen {
            previous: crate::domain::CallLocalVideoRole::Off,
        }
    );

    let mut video = VideoState::On(PeerVideo::On);
    let mut prompt_seq = 0;
    let mut local_video = LocalVideoState::StoppingScreen {
        return_to: ScreenReturnRole::Camera,
    };
    let mut call_state = sample_active_call_state(video.to_domain(), local_video.to_domain());
    let outcome = apply_video_event_state(
        &mut video,
        &mut prompt_seq,
        &mut local_video,
        &mut call_state,
        VideoEvent::PeerWithdrew,
    );
    assert!(outcome.publish);
    assert!(!outcome.stop_camera);
    assert_eq!(
        local_video,
        LocalVideoState::StoppingScreen {
            return_to: ScreenReturnRole::Camera,
        }
    );

    let mut video = VideoState::On(PeerVideo::On);
    let mut prompt_seq = 0;
    let mut local_video = LocalVideoState::Screen {
        return_to: ScreenReturnRole::Camera,
    };
    let mut call_state = sample_active_call_state(video.to_domain(), local_video.to_domain());
    let outcome = apply_video_event_state(
        &mut video,
        &mut prompt_seq,
        &mut local_video,
        &mut call_state,
        VideoEvent::PeerStopped,
    );
    assert!(!outcome.stop_camera);
    assert_eq!(
        local_video,
        LocalVideoState::Screen {
            return_to: ScreenReturnRole::Camera,
        }
    );

    let mut video = VideoState::On(PeerVideo::On);
    let mut prompt_seq = 0;
    let mut local_video = LocalVideoState::Camera;
    let mut call_state = sample_active_call_state(video.to_domain(), local_video.to_domain());
    let outcome = apply_video_event_state(
        &mut video,
        &mut prompt_seq,
        &mut local_video,
        &mut call_state,
        VideoEvent::PeerWithdrew,
    );
    assert!(outcome.publish);
    assert!(outcome.stop_camera);
    assert_eq!(local_video, LocalVideoState::Off);
    assert_eq!(call_state.local_video_state, CallLocalVideoState::Off);

    for screen_state in [
        LocalVideoState::Screen {
            return_to: ScreenReturnRole::Off,
        },
        LocalVideoState::Screen {
            return_to: ScreenReturnRole::Camera,
        },
        LocalVideoState::StartingScreen {
            return_to: ScreenReturnRole::Off,
        },
        LocalVideoState::StartingScreen {
            return_to: ScreenReturnRole::Camera,
        },
        LocalVideoState::StoppingScreen {
            return_to: ScreenReturnRole::Off,
        },
        LocalVideoState::StoppingScreen {
            return_to: ScreenReturnRole::Camera,
        },
    ] {
        assert!(!can_start_camera(VideoState::Off, screen_state));
        assert!(!can_start_camera(VideoState::PeerOnly, screen_state));
        assert!(!can_stop_camera(
            VideoState::On(PeerVideo::On),
            screen_state
        ));
        assert!(!can_stop_camera(VideoState::Requesting, screen_state));
    }
    assert!(can_start_camera(VideoState::Off, LocalVideoState::Off));
    assert!(!can_start_camera(
        VideoState::On(PeerVideo::On),
        LocalVideoState::Camera
    ));
    assert!(can_stop_camera(
        VideoState::On(PeerVideo::On),
        LocalVideoState::Camera
    ));
    assert!(!can_stop_camera(VideoState::Off, LocalVideoState::Off));
}

#[test]
fn reused_video_io_stops_camera_on_early_return_and_seq_mismatch() {
    let _video_test_lock = crate::media::voip_video::VIDEO_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let io = Arc::new(crate::media::voip_video::local::FfmpegVideoIo::test_io());
    io.install_test_camera();
    io.publish_test_local_frame();
    assert!(io.is_local_camera() && io.has_local_frame());
    runtime.block_on(cleanup_uncommitted_video_io(io.clone(), false));
    assert!(io.is_local_empty() && !io.has_local_frame());
    io.install_test_camera();
    io.publish_test_local_frame();
    let rig = Rig::new();
    rig.events();
    let inner = Arc::new(Mutex::new(VoipInner::default()));
    lock_voip(&inner).slot = CallSlot::Starting { seq: 2 };
    let seq_res = runtime.block_on(finish_start_video_attempt(
        &rig.core, &inner, 1, io.clone(), false, VideoEvent::LocalStarted,
    ));
    seq_res.expect("seq mismatch returns ok");
    assert!(io.is_local_empty() && !io.has_local_frame() && rig.events().is_empty());
    io.install_test_camera();
    runtime.block_on(cleanup_uncommitted_video_io(io.clone(), true));
    let (stream, _) = std::os::unix::net::UnixStream::pair().expect("pair");
    let source = crate::media::ScreenSource { fd: stream.into(), node_id: 21 };
    let lease = crate::media::ScreenSourceLease::new(source, || {});
    let error = io.start_screen(lease).expect_err("newly opened io stopped");
    assert_eq!(error.message(), "Video calling is unavailable.");
}

#[tokio::test]
async fn stop_screen_rereads_screen_state_after_acquiring_video_lock() {
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    let held = lock.clone().lock_owned().await;
    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let io: Arc<dyn VoipVideoIo> = Arc::new(FakeScreenIo::new(stopped.clone()));
    let cancel = Arc::new(crate::media::ScreenShareCancellation::new().expect("cancel token"));
    let start_state = LocalVideoState::StartingScreen {
        return_to: ScreenReturnRole::Camera,
    };
    let shared = Arc::new(Mutex::new((
        start_state,
        sample_active_call_state(VideoState::On(PeerVideo::On).to_domain(), start_state.to_domain()),
        ScreenStartCancel::Active(cancel.clone()),
    )));
    let stop_task = {
        let (cancel, io, lock, shared) = (cancel.clone(), io.clone(), lock.clone(), shared.clone());
        tokio::spawn(async move {
            cancel.cancel();
            let _guard = stop_capture_then_lock(io, lock).await;
            let mut guard = shared.lock().unwrap();
            let (local_video, call_state, screen_cancel) = &mut *guard;
            step_stop_screen_state(local_video, call_state, screen_cancel)
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    assert!(cancel.is_cancelled() && stopped.load(std::sync::atomic::Ordering::SeqCst));
    {
        let mut guard = shared.lock().unwrap();
        guard.0 = LocalVideoState::Screen {
            return_to: ScreenReturnRole::Camera,
        };
        guard.1.local_video_state = CallLocalVideoState::Screen;
        guard.2 = ScreenStartCancel::Idle;
    }
    drop(held);
    let decision = tokio::time::timeout(std::time::Duration::from_secs(2), stop_task)
        .await
        .expect("stop task finishes")
        .expect("stop task joins");
    let expected_stopping = CallLocalVideoState::StoppingScreen {
        returning: crate::domain::CallLocalVideoRole::Camera,
    };
    assert!(matches!(
        decision,
        StopScreenDecision::StopActiveScreen {
            return_to: ScreenReturnRole::Camera,
            state: Some(ref state),
        } if state.local_video_state == expected_stopping
    ));
    let guard = shared.lock().unwrap();
    assert_eq!(
        guard.0,
        LocalVideoState::StoppingScreen {
            return_to: ScreenReturnRole::Camera,
        }
    );
    assert!(matches!(guard.2, ScreenStartCancel::Idle));
}

#[test]
fn step_stop_screen_state_covers_starting_screen_and_noop_states() {
    let cancel = Arc::new(crate::media::ScreenShareCancellation::new().expect("cancel token"));
    let mut local_video = LocalVideoState::StartingScreen {
        return_to: ScreenReturnRole::Off,
    };
    let mut call_state =
        sample_active_call_state(VideoState::Off.to_domain(), local_video.to_domain());
    let mut screen_cancel = ScreenStartCancel::Active(cancel);
    let decision = step_stop_screen_state(&mut local_video, &mut call_state, &mut screen_cancel);
    assert!(matches!(
        decision,
        StopScreenDecision::CancelledStart(Some(ref state))
            if state.local_video_state == CallLocalVideoState::Off
    ));
    assert_eq!(local_video, LocalVideoState::Off);
    assert!(matches!(screen_cancel, ScreenStartCancel::Idle));
    for state in [
        LocalVideoState::Off,
        LocalVideoState::Camera,
        LocalVideoState::StoppingScreen {
            return_to: ScreenReturnRole::Camera,
        },
    ] {
        let mut local_video = state;
        assert_eq!(
            step_stop_screen_state(&mut local_video, &mut call_state, &mut screen_cancel),
            StopScreenDecision::Noop
        );
    }
}
