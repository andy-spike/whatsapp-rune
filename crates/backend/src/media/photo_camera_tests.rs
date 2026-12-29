use std::time::{Duration, Instant};

use super::photo_camera::{
    PHOTO_HEIGHT, PHOTO_WIDTH, PhotoCamera, PhotoSource, photo_capture_args,
    photo_source_for_choice,
};
use super::voip_video::LatestFrameSlot;
use super::test_dir::TestDir;

fn lavfi(filter: &str) -> PhotoSource {
    PhotoSource::Lavfi {
        filter: filter.to_owned(),
    }
}

fn wait_for<T>(timeout: Duration, mut probe: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(value) = probe() {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn capture_args_use_lavfi_or_v4l2_raw_rgba() {
    let lavfi_args = photo_capture_args(&lavfi("testsrc2=size=320x240:rate=10")).join(" ");
    assert!(lavfi_args.contains("-f lavfi -i testsrc2=size=320x240:rate=10"));
    assert!(lavfi_args.contains("-f rawvideo pipe:1"));
    assert!(lavfi_args.contains("format=rgba"));
    let camera_args = photo_capture_args(&PhotoSource::Camera("/dev/video99".into())).join(" ");
    assert!(camera_args.contains("-f v4l2"));
    assert!(camera_args.contains("-i /dev/video99"));
    assert!(camera_args.contains("960:720"));
}

#[test]
fn camera_choice_rejects_missing_device_without_opening_it() {
    let error = photo_source_for_choice(Some("/dev/video-nonexistent-999".into()))
        .expect_err("missing device must be refused");
    assert_eq!(error.message(), "No camera was found.");
}

#[cfg(unix)]
#[test]
fn camera_choice_accepts_dev_char_device_and_rejects_regular_file() {
    let dir = TestDir::new();
    let regular = dir.path().join("video0");
    std::fs::write(&regular, b"x").expect("regular file");
    let regular_error = photo_source_for_choice(Some(regular.to_string_lossy().into_owned()))
        .expect_err("regular file must not be treated as a camera device");
    assert_eq!(regular_error.message(), "No camera was found.");
    let source = photo_source_for_choice(Some("/dev/null".into()))
        .expect("real character device under /dev must pass validation");
    assert_eq!(source, PhotoSource::Camera("/dev/null".into()));
}

#[test]
fn lavfi_camera_publishes_preview_and_saves_private_png() {
    let slot = LatestFrameSlot::new();
    let camera = PhotoCamera::open(lavfi("testsrc2=size=320x240:rate=10"), slot.clone())
        .expect("lavfi camera opens");
    let frame = wait_for(Duration::from_secs(5), || camera.latest())
        .expect("preview frame published");
    assert_eq!(frame.width, PHOTO_WIDTH);
    assert_eq!(frame.height, PHOTO_HEIGHT);
    assert_eq!(
        frame.rgba.len(),
        (PHOTO_WIDTH * PHOTO_HEIGHT * 4) as usize
    );
    assert!(slot.latest().is_some());

    let dir = TestDir::new();
    let path = camera.capture_png(dir.path()).expect("photo saved");
    let metadata = std::fs::metadata(&path).unwrap();
    assert!(metadata.len() > 100);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    }
    let saved = image::open(&path).unwrap();
    assert_eq!((saved.width(), saved.height()), (PHOTO_WIDTH, PHOTO_HEIGHT));

    camera.stop();
    assert!(camera.latest().is_none());
    assert!(camera.error().is_none());
    camera.stop();
}

#[test]
fn lavfi_error_reports_failure_and_capture_returns_error() {
    let slot = LatestFrameSlot::new();
    let camera = PhotoCamera::open(lavfi("invented_missing_filter_source"), slot)
        .expect("process starts asynchronously");
    let error = wait_for(Duration::from_secs(5), || camera.error())
        .expect("camera failure reported");
    assert!(!error.message().is_empty());
    let dir = TestDir::new();
    assert!(camera.capture_png(dir.path()).is_err());
}

#[test]
fn stop_before_any_frame_is_idempotent() {
    let slot = LatestFrameSlot::new();
    let camera = PhotoCamera::open(lavfi("testsrc2=size=320x240:rate=10"), slot)
        .expect("lavfi camera opens");
    camera.stop();
    camera.stop();
    assert!(camera.latest().is_none());
}


#[test]
fn call_phases_block_photo_camera_until_the_call_ends() {
    use crate::domain::{ActiveCallState, CallPhaseUi};
    let base = ActiveCallState {
        call_id: "call-1".into(),
        peer_chat: None,
        title: "Ada".into(),
        is_group: false,
        is_video: true,
        phase: CallPhaseUi::Connected,
        connected_at: Some(1),
        muted: false,
        speaker_muted: false,
        participants: Vec::new(),
        hand_raised: false,
        waiting_room: None,
        call_link_url: None,
        video: crate::domain::CallVideoState::default(),
        video_prompt: 0,
        local_video_state: crate::domain::CallLocalVideoState::default(),
        remote_screen_share: None,
    };
    for (phase, blocks) in [
        (CallPhaseUi::Dialing, true),
        (CallPhaseUi::Ringing, true),
        (CallPhaseUi::Connecting, true),
        (CallPhaseUi::WaitingRoom, true),
        (CallPhaseUi::Connected, true),
        (CallPhaseUi::Reconnecting, true),
        (CallPhaseUi::Ended, false),
    ] {
        let call = ActiveCallState {
            phase,
            ..base.clone()
        };
        assert_eq!(call.blocks_camera(), blocks, "{phase:?}");
    }
}
