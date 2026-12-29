use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use whatsapp_rust::voip::VideoFrame;
use whatsapp_rust::{Jid, Server};

use super::*;

fn video_test_lock() -> std::sync::MutexGuard<'static, ()> {
    super::VIDEO_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

fn synthetic_stream(color: &str, width: u32, height: u32, frames: u32) -> Option<Vec<Vec<u8>>> {
    if !encoder::ffmpeg_has_libx264() {
        return None;
    }
    let filter = format!("color=c={color}:s={width}x{height}:r=15:d=4");
    let output = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &filter,
            "-frames:v",
            &frames.to_string(),
            "-an",
            "-c:v",
            "libx264",
            "-profile:v",
            "baseline",
            "-preset",
            "ultrafast",
            "-tune",
            "zerolatency",
            "-bf",
            "0",
            "-g",
            "15",
            "-pix_fmt",
            "yuv420p",
            "-x264-params",
            "repeat-headers=1:aud=1:annexb=1:scenecut=0",
            "-f",
            "h264",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() || output.stdout.is_empty() {
        return None;
    }
    Some(split_access_units(&output.stdout))
}

fn sender_jid(user: &str) -> Jid {
    Jid::new(user, Server::Lid)
}

fn frame_for(sender: &Jid, data: &[u8], keyframe: bool, timestamp: u32) -> VideoFrame {
    VideoFrame::builder()
        .data(data.to_vec())
        .keyframe(keyframe)
        .orientation(0)
        .maybe_sender(Some(sender.clone()))
        .maybe_device(None)
        .maybe_pid(None)
        .timestamp(timestamp)
        .generation(1)
        .build()
}

fn wait_for<F: Fn() -> bool>(timeout: Duration, condition: F) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    condition()
}

fn proc_exists(pid: u32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

fn encoder_thread_count() -> usize {
    let Ok(entries) = std::fs::read_dir("/proc/self/task") else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| {
            std::fs::read_to_string(entry.path().join("comm"))
                .is_ok_and(|name| name.trim() == "voip-video-encoder")
        })
        .count()
}

#[test]
fn encoder_stop_joins_worker_and_reaps_child_synchronously() {
    let _video_test_lock = video_test_lock();
    if !encoder::ffmpeg_has_libx264() {
        return;
    }
    let baseline_threads = encoder_thread_count();
    let outbound = AuQueue::new(4, None);
    let preview = AuQueue::new(4, None);
    let session = EncoderSession::spawn(
        EncoderSource::Lavfi {
            filter: "testsrc=size=64x64:rate=15".into(),
            frames: None,
        },
        outbound.clone(),
        preview,
        None,
    )
    .expect("spawn encoder");
    assert!(wait_for(Duration::from_secs(3), || {
        session.child_pid().is_some()
    }));
    let pid = session.child_pid().expect("child pid");
    assert!(proc_exists(pid));
    assert!(outbound.pop_blocking().is_some());

    session.stop();
    assert!(session.child_pid().is_none());
    assert!(!proc_exists(pid));
    assert_eq!(encoder_thread_count(), baseline_threads);

    for _ in 0..5 {
        let rapid_out = AuQueue::new(4, None);
        let rapid_preview = AuQueue::new(4, None);
        let rapid = EncoderSession::spawn(
            EncoderSource::Lavfi {
                filter: "testsrc=size=64x64:rate=15".into(),
                frames: None,
            },
            rapid_out,
            rapid_preview,
            None,
        )
        .expect("spawn rapid encoder");
        let observed_pid = rapid.child_pid();
        rapid.stop();
        assert!(rapid.child_pid().is_none());
        if let Some(child_pid) = observed_pid {
            assert!(!proc_exists(child_pid));
        }
        assert_eq!(encoder_thread_count(), baseline_threads);
    }
}

#[test]
fn group_clear_blocks_route_until_reset() {
    let _video_test_lock = video_test_lock();
    let Some(stream) = synthetic_stream("red", 320, 180, 3) else {
        return;
    };
    let group = GroupPeerVideo::new();
    let requester: KeyframeRequesterSlot = Arc::new(Mutex::new(None));
    group.reset(requester.clone());
    let a = sender_jid("100000000000031");
    let b = sender_jid("100000000000032");

    assert!(group.route(frame_for(&a, &stream[0], true, 0)));
    assert_eq!(group.snapshot_slots().len(), 1);

    group.clear();
    assert!(group.snapshot_slots().is_empty());
    assert!(!group.route(frame_for(&a, &stream[0], true, 4500)));
    assert!(!group.route(frame_for(&b, &stream[0], true, 4500)));
    assert!(group.snapshot_slots().is_empty());

    group.reset(requester);
    assert!(group.route(frame_for(&b, &stream[0], true, 9000)));
    let slots = group.snapshot_slots();
    assert_eq!(slots.len(), 1);
    assert_eq!(slots[0].sender, b.to_non_ad_string());
    group.clear();
}

#[test]
fn video_io_stop_joins_demux_and_stops_group_router() {
    let _video_test_lock = video_test_lock();
    let Some(stream) = synthetic_stream("green", 320, 180, 3) else {
        return;
    };
    let opener = FfmpegVoipVideo::new();
    let io = opener
        .open(VoipVideoRequest {
            defer_camera: true,
            ..Default::default()
        })
        .expect("open deferred video io");
    let sender = sender_jid("100000000000033");
    let _ = io
        .sink()
        .playout()
        .try_send(frame_for(&sender, &stream[0], true, 0));
    io.stop();
    assert!(io.sink().playout().is_closed());
    assert!(opener.peer_group_slots().is_empty());
    assert!(!opener.group.route(frame_for(&sender, &stream[0], true, 4500)));
    assert!(opener.peer_group_slots().is_empty());
}
