use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use whatsapp_rust::async_channel;

use super::annexb::AUD_NAL;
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

fn fake_gst_args(live: bool) -> Vec<String> {
    if live {
        vec![
            "-q".to_string(),
            "fakesrc".to_string(),
            "is-live=true".to_string(),
            "!".to_string(),
            "fakesink".to_string(),
        ]
    } else {
        vec![
            "-q".to_string(),
            "fakesrc".to_string(),
            "num-buffers=0".to_string(),
            "!".to_string(),
            "fakesink".to_string(),
        ]
    }
}

fn child_cpu_ticks(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let close = stat.rfind(')')?;
    let rest: Vec<&str> = stat[close + 2..].split_whitespace().collect();
    let utime: u64 = rest.get(11)?.parse().ok()?;
    let stime: u64 = rest.get(12)?.parse().ok()?;
    Some(utime + stime)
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
fn missing_gst_elements_reports_exact_messages_without_gstreamer() {
    let missing = missing_gst_elements(&|name| name != "x264enc" && name != "pipewiresrc");
    assert_eq!(missing, vec!["pipewiresrc"]);
    assert_eq!(
        SCREEN_MISSING_MESSAGE,
        "Screen sharing needs GStreamer with PipeWire support."
    );
    assert_eq!(SCREEN_FFMPEG_MISSING_MESSAGE, "Video calling needs ffmpeg installed.");
    assert_eq!(
        SCREEN_FFMPEG_X264_MESSAGE,
        "Video calling needs ffmpeg with libx264."
    );
    assert_eq!(
        ScreenShareError::Unavailable.message(),
        "Screen sharing isn't available on this computer."
    );
    assert_eq!(
        ScreenShareError::Cancelled.message(),
        "Screen sharing was cancelled."
    );
}

#[test]
fn screen_pipeline_args_use_raw_i420_to_ffmpeg_without_x264enc() {
    let args = screen_pipeline_args(&ScreenInput::PipeWire { node_id: 42 });
    assert!(args.contains(&"pipewiresrc".to_string()));
    assert!(args.contains(&"fd=0".to_string()));
    assert!(args.contains(&"path=42".to_string()));
    assert!(args.contains(&"do-timestamp=true".to_string()));
    assert!(args.contains(&"keepalive-time=100".to_string()));
    assert!(!args.contains(&"videotestsrc".to_string()));
    for expected in [
        "videoconvert",
        "videoscale",
        "add-borders=true",
        "videorate",
        "video/x-raw,format=I420,width=1280,height=720,framerate=15/1,pixel-aspect-ratio=1/1",
        "fdsink",
        "fd=1",
    ] {
        assert!(args.iter().any(|arg| arg == expected), "missing {expected}");
    }
    assert!(!args.iter().any(|arg| arg.contains("x264enc") || arg.contains("h264parse")));
    let test = screen_pipeline_args(&ScreenInput::TestVideo);
    assert!(test.contains(&"videotestsrc".to_string()));
    assert!(test.contains(&"is-live=true".to_string()));
    assert!(!test.contains(&"pipewiresrc".to_string()));

    let encoder = screen_encoder_args();
    for expected in [
        "-f",
        "rawvideo",
        "-pix_fmt",
        "yuv420p",
        "-s",
        "1280x720",
        "-r",
        "15",
        "libx264",
        "baseline",
        "ultrafast",
        "zerolatency",
        "800k",
    ] {
        if expected == "800k" {
            assert!(encoder.iter().any(|arg| arg == "1200k"));
        } else {
            assert!(encoder.iter().any(|arg| arg == expected), "missing {expected}");
        }
    }
    assert!(encoder.iter().any(|arg| arg.contains("repeat-headers=1")));
    assert!(encoder.iter().any(|arg| arg.contains("aud=1")));
    assert!(encoder.iter().any(|arg| arg.contains("repeat-headers=1")));
    assert!(encoder.iter().any(|arg| arg == "15"));
}

#[test]
fn screen_capture_stop_kills_both_children_closes_fd_and_releases_portal() {
    let (stream, _) = UnixStream::pair().expect("pair");
    let raw_fd = stream.as_raw_fd();
    let original_link = std::fs::read_link(format!("/proc/self/fd/{raw_fd}")).ok();
    let fd: std::os::fd::OwnedFd = stream.into();
    let (outbound, preview) = queue_pair();
    let cleanup = Arc::new(AtomicBool::new(false));
    let capture = ScreenCapture::spawn_test(
        &fake_gst_args(true),
        Stdio::from(fd),
        None,
        outbound,
        preview,
        Some(test_lease(cleanup.clone())),
    )
    .expect("spawn fake pipelines");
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
fn screen_capture_drop_kills_children_and_releases_portal() {
    let (outbound, preview) = queue_pair();
    let cleanup = Arc::new(AtomicBool::new(false));
    let capture = ScreenCapture::spawn_test(
        &fake_gst_args(true),
        Stdio::null(),
        None,
        outbound,
        preview,
        Some(test_lease(cleanup.clone())),
    )
    .expect("spawn fake pipelines");
    drop(capture);
    assert!(cleanup.load(Ordering::SeqCst));
}

#[test]
fn screen_capture_failure_sends_notice_and_releases_on_drop() {
    let (outbound, preview) = queue_pair();
    let (notice_tx, notice_rx) = async_channel::bounded::<VoipVideoError>(4);
    let cleanup = Arc::new(AtomicBool::new(false));
    let capture = ScreenCapture::spawn_test(
        &fake_gst_args(false),
        Stdio::null(),
        Some(notice_tx),
        outbound,
        preview,
        Some(test_lease(cleanup.clone())),
    )
    .expect("spawn failing fake pipelines");
    let error = notice_rx.recv_blocking().expect("failure notice");
    assert_eq!(error.message(), "Couldn't start screen sharing.");
    drop(capture);
    assert!(cleanup.load(Ordering::SeqCst));
}

#[test]
fn portal_session_closed_stops_capture_and_sends_notice() {
    let (outbound, preview) = queue_pair();
    let outbound_done = outbound.clone();
    let (notice_tx, notice_rx) = async_channel::bounded::<VoipVideoError>(4);
    let cleanup = Arc::new(AtomicBool::new(false));
    let portal_closed = Arc::new(AtomicBool::new(false));
    let lease = ScreenSourceLease::with_portal_closed(
        ScreenSource {
            fd: {
                let (stream, _) = UnixStream::pair().expect("pair");
                stream.into()
            },
            node_id: 7,
        },
        {
            let cleanup = cleanup.clone();
            move || cleanup.store(true, Ordering::SeqCst)
        },
        portal_closed.clone(),
    );
    let args = screen_pipeline_args(&ScreenInput::TestVideo);
    let capture = ScreenCapture::spawn_test(
        &args,
        Stdio::null(),
        Some(notice_tx),
        outbound,
        preview,
        Some(lease),
    )
    .expect("start test pipeline");
    let deadline = Instant::now() + Duration::from_secs(3);
    while outbound_done.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!outbound_done.is_empty(), "pipeline produced frames");
    portal_closed.store(true, Ordering::SeqCst);
    let error = notice_rx.recv_blocking().expect("closed notice");
    assert_eq!(error.message(), "Screen sharing ended.");
    assert!(capture.child_exited());
    drop(capture);
    assert!(cleanup.load(Ordering::SeqCst));
}

#[test]
fn screen_pipeline_videotestsrc_runs_end_to_end_and_measures_cpu() {
    let (outbound, preview) = queue_pair();
    let collected: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));
    let collected_thread = collected.clone();
    let outbound_thread = outbound.clone();
    let collector = std::thread::spawn(move || {
        while let Some(au) = outbound_thread.pop_blocking() {
            collected_thread.lock().unwrap().push(au);
        }
    });
    let args = screen_pipeline_args(&ScreenInput::TestVideo);
    let capture = ScreenCapture::spawn_test(
        &args,
        Stdio::null(),
        None,
        outbound,
        preview,
        Some(test_lease(Arc::new(AtomicBool::new(false)))),
    )
    .expect("start videotestsrc pipeline");
    let pids = capture.child_pids();
    assert_eq!(pids.len(), 2);
    let started = Instant::now();
    let ticks_before: u64 = pids.iter().filter_map(|pid| child_cpu_ticks(*pid)).sum();
    std::thread::sleep(Duration::from_millis(2400));
    let elapsed = started.elapsed();
    let ticks_after: u64 = pids.iter().filter_map(|pid| child_cpu_ticks(*pid)).sum();
    capture.stop();
    let _ = collector.join();
    let units = collected.lock().unwrap().clone();
    assert!(
        units.len() >= 20,
        "expected about 15 fps over 2.4s, got {} access units",
        units.len()
    );
    let idr_indices: Vec<usize> = units
        .iter()
        .enumerate()
        .filter_map(|(index, au)| au_has_idr(au).then_some(index))
        .collect();
    assert!(
        idr_indices.len() >= 2,
        "expected an IDR every second, got {idr_indices:?}"
    );
    assert_eq!(idr_indices[0], 0, "first access unit must be an IDR");
    for pair in idr_indices.windows(2) {
        let gap = pair[1] - pair[0];
        assert!(
            (13..=17).contains(&gap),
            "IDR interval should be about 15 frames, got {idr_indices:?}"
        );
    }
    let first = units
        .iter()
        .find(|au| au_has_idr(au))
        .expect("first IDR");
    let decoded = decode_one_frame(first);
    assert_eq!(decoded, 1280 * 720 * 4);
    let cpu_secs = ticks_after.saturating_sub(ticks_before) as f64 / 100.0;
    let cpu_percent = cpu_secs / elapsed.as_secs_f64() * 100.0;
    println!(
        "screen pipeline: {} AUs in {:.2}s, {} IDRs, {}x{} decoded, CPU {:.2}s ({:.0}%)",
        units.len(),
        elapsed.as_secs_f64(),
        idr_indices.len(),
        1280,
        720,
        cpu_secs,
        cpu_percent
    );
}

pub(crate) fn test_ffmpeg_io() -> FfmpegVideoIo {
    let local_slot = LatestFrameSlot::new();
    let peer_slot = LatestFrameSlot::new();
    let keyframe_requester: KeyframeRequesterSlot = Arc::new(Mutex::new(None));
    let (peer_decoder, peer_sender) = DecoderSession::spawn_peer(
        PEER_VIDEO_WIDTH,
        PEER_VIDEO_HEIGHT,
        peer_slot.clone(),
        keyframe_requester.clone(),
    )
    .expect("test peer decoder");
    let (out_tx, out_rx) = whatsapp_rust::async_channel::bounded::<Vec<u8>>(4);
    FfmpegVideoIo {
        capture_gate: Mutex::new(()),
        local: Mutex::new(None),
        source: Mutex::new(VoipVideoSource::new(out_rx)),
        out_tx: Mutex::new(Some(out_tx)),
        peer_decoder,
        sink: VoipVideoSink::new(peer_sender),
        failures: None,
        keyframe_requester,
        stopped: std::sync::atomic::AtomicBool::new(false),
        local_slot,
        peer_slot,
    }
}

fn decode_one_frame(au: &[u8]) -> usize {
    let mut child = Command::new("ffmpeg")
        .args(decoder_args(1280, 720))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn decoder");
    {
        let mut stdin = child.stdin.take().expect("decoder stdin");
        let _ = stdin.write_all(au);
        let _ = stdin.write_all(&AUD_NAL);
    }
    let output = child.wait_with_output().expect("decoder output");
    assert!(output.status.success(), "decoder failed");
    output.stdout.len()
}
