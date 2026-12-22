use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use whatsapp_rust::async_channel;

use super::screen::*;
use super::*;

fn test_lease(cleanup: Arc<AtomicBool>) -> ScreenSourceLease {
    let (stream, _) = UnixStream::pair().expect("pair");
    let fd: std::os::fd::OwnedFd = stream.into();
    ScreenSourceLease::new(
        ScreenSource { fd, node_id: 7 },
        move || {
            cleanup.store(true, Ordering::SeqCst);
        },
    )
}

fn queue_pair() -> (AuQueue<Vec<u8>>, AuQueue<DecodeInput>) {
    (AuQueue::new(4, None), AuQueue::new(4, None))
}

#[test]
fn portal_request_path_sanitizes_sender_and_rejects_bad_tokens() {
    assert_eq!(
        portal_request_path(":1.42", "wa_rune_screen_1").as_deref(),
        Some("/org/freedesktop/portal/desktop/request/1_42/wa_rune_screen_1")
    );
    assert!(portal_request_path("", "token").is_none());
    assert!(portal_request_path(":1.42", "bad-token").is_none());
    assert!(portal_request_path(":1.42", "").is_none());
}

#[test]
fn portal_fake_replies_parse_session_streams_and_status() {
    let session = PortalValue::Dict(vec![(
        "session_handle".to_string(),
        PortalValue::ObjectPath("/org/freedesktop/portal/desktop/session/1_42/wa_1".into()),
    )]);
    assert_eq!(
        portal_session_handle(&session).as_deref(),
        Some("/org/freedesktop/portal/desktop/session/1_42/wa_1")
    );
    let string_session = PortalValue::Dict(vec![(
        "session_handle".to_string(),
        PortalValue::Str("/org/freedesktop/portal/desktop/session/1_42/wa_2".into()),
    )]);
    assert_eq!(
        portal_session_handle(&string_session).as_deref(),
        Some("/org/freedesktop/portal/desktop/session/1_42/wa_2")
    );
    assert!(portal_session_handle(&PortalValue::Dict(Vec::new())).is_none());

    let streams = PortalValue::Dict(vec![(
        "streams".to_string(),
        PortalValue::Array(vec![
            PortalValue::Struct(vec![
                PortalValue::U32(12),
                PortalValue::Dict(vec![(
                    "size".to_string(),
                    PortalValue::Struct(vec![PortalValue::U32(1920), PortalValue::U32(1080)]),
                )]),
            ]),
            PortalValue::Struct(vec![PortalValue::U32(99), PortalValue::Dict(Vec::new())]),
        ]),
    )]);
    assert_eq!(portal_first_stream_node(&streams), Some(12));
    assert_eq!(
        portal_first_stream_node(&PortalValue::Dict(vec![(
            "streams".to_string(),
            PortalValue::Array(Vec::new())
        )])),
        None
    );
    assert!(portal_first_stream_node(&PortalValue::Dict(Vec::new())).is_none());

    assert_eq!(portal_response_code(0), PortalResponseCode::Ready);
    assert_eq!(portal_response_code(1), PortalResponseCode::Cancelled);
    assert_eq!(portal_response_code(2), PortalResponseCode::Failed);
    assert_eq!(portal_response_error(PortalResponseCode::Ready), None);
    assert_eq!(
        portal_response_error(PortalResponseCode::Cancelled),
        Some(ScreenShareError::Cancelled)
    );
    assert_eq!(
        portal_response_error(PortalResponseCode::Failed),
        Some(ScreenShareError::Failed)
    );
}

#[test]
fn missing_gst_elements_reports_exact_message_without_gstreamer() {
    let missing = missing_gst_elements(&|name| name != "x264enc" && name != "pipewiresrc");
    assert_eq!(missing, vec!["pipewiresrc", "x264enc"]);
    assert_eq!(
        SCREEN_MISSING_MESSAGE,
        "Screen sharing needs GStreamer with PipeWire and x264."
    );
    assert_eq!(ScreenShareError::Unavailable.message(), "Screen sharing isn't available on this computer.");
    assert_eq!(ScreenShareError::Cancelled.message(), "Screen sharing was cancelled.");
}

#[test]
fn screen_pipeline_args_keep_encoder_constraints_and_test_source() {
    let args = screen_pipeline_args(&ScreenInput::PipeWire { node_id: 42 });
    assert!(args.contains(&"pipewiresrc".to_string()));
    assert!(args.contains(&"fd=0".to_string()));
    assert!(args.contains(&"path=42".to_string()));
    assert!(!args.contains(&"videotestsrc".to_string()));
    for expected in [
        "videoconvert",
        "videoscale",
        "add-borders=true",
        "videorate",
        "video/x-raw,width=1280,height=720,framerate=15/1,pixel-aspect-ratio=1/1",
        "x264enc",
        "tune=zerolatency",
        "speed-preset=ultrafast",
        "bframes=0",
        "key-int-max=15",
        "bitrate=1200",
        "byte-stream=true",
        "aud=true",
        "profile=baseline",
        "h264parse",
        "config-interval=-1",
        "fdsink",
        "fd=1",
    ] {
        assert!(args.iter().any(|arg| arg == expected), "missing {expected}");
    }
    let test = screen_pipeline_args(&ScreenInput::TestVideo);
    assert!(test.contains(&"videotestsrc".to_string()));
    assert!(test.contains(&"is-live=true".to_string()));
    assert!(!test.contains(&"pipewiresrc".to_string()));
}

#[test]
fn screen_capture_stop_kills_child_closes_fd_and_releases_portal() {
    let (stream, _) = UnixStream::pair().expect("pair");
    let raw_fd = stream.as_raw_fd();
    let original_link = std::fs::read_link(format!("/proc/self/fd/{raw_fd}")).ok();
    let fd: std::os::fd::OwnedFd = stream.into();
    let (outbound, preview) = queue_pair();
    let cleanup = Arc::new(AtomicBool::new(false));
    let args = vec![
        "-q".to_string(),
        "fakesrc".to_string(),
        "is-live=true".to_string(),
        "!".to_string(),
        "fakesink".to_string(),
    ];
    let capture = ScreenCapture::spawn_test(
        &args,
        Stdio::from(fd),
        None,
        outbound,
        preview,
        Some(test_lease(cleanup.clone())),
    )
    .expect("spawn fake gst pipeline");
    let current_link = std::fs::read_link(format!("/proc/self/fd/{raw_fd}")).ok();
    assert!(
        current_link.is_none() || current_link != original_link,
        "our stdin fd copy was left open: {current_link:?}"
    );
    assert!(!capture.child_exited());
    assert!(!cleanup.load(Ordering::SeqCst));
    capture.stop();
    assert!(capture.child_exited());
    let after_stop = std::fs::read_link(format!("/proc/self/fd/{raw_fd}")).ok();
    assert!(
        after_stop.is_none() || after_stop != original_link,
        "stdin fd left open after stop: {after_stop:?}"
    );
    assert!(cleanup.load(Ordering::SeqCst));
}

#[test]
fn screen_capture_drop_kills_child_and_releases_portal() {
    let (outbound, preview) = queue_pair();
    let cleanup = Arc::new(AtomicBool::new(false));
    let args = vec![
        "-q".to_string(),
        "fakesrc".to_string(),
        "is-live=true".to_string(),
        "!".to_string(),
        "fakesink".to_string(),
    ];
    let capture = ScreenCapture::spawn_test(
        &args,
        Stdio::null(),
        None,
        outbound,
        preview,
        Some(test_lease(cleanup.clone())),
    )
    .expect("spawn fake gst pipeline");
    drop(capture);
    assert!(cleanup.load(Ordering::SeqCst));
}

#[test]
fn screen_capture_failure_sends_notice_and_releases_on_drop() {
    let (outbound, preview) = queue_pair();
    let (notice_tx, notice_rx) = async_channel::bounded::<VoipVideoError>(4);
    let cleanup = Arc::new(AtomicBool::new(false));
    let args = vec![
        "-q".to_string(),
        "fakesrc".to_string(),
        "num-buffers=0".to_string(),
        "!".to_string(),
        "fakesink".to_string(),
    ];
    let capture = ScreenCapture::spawn_test(
        &args,
        Stdio::null(),
        Some(notice_tx),
        outbound,
        preview,
        Some(test_lease(cleanup.clone())),
    )
    .expect("spawn failing fake gst pipeline");
    let error = notice_rx.recv_blocking().expect("failure notice");
    assert_eq!(error.message(), "Couldn't start screen sharing.");
    drop(capture);
    assert!(cleanup.load(Ordering::SeqCst));
}

#[test]
fn missing_x264_returns_exact_error_when_host_lacks_it() {
    if ensure_screen_tools().is_err() {
        let error = ScreenCapture::spawn(
            test_lease(Arc::new(AtomicBool::new(false))),
            AuQueue::new(4, None),
            AuQueue::new(4, None),
            None,
        )
        .err()
        .expect("missing tool");
        assert_eq!(error.message(), SCREEN_MISSING_MESSAGE);
    }
}
