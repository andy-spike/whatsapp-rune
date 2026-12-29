use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use whatsapp_rust::async_channel;
use whatsapp_rust::voip::VideoFrame;

use super::annexb::au_contains_aud;
use super::encoder::encoder_args_with;
use super::*;

fn nal(code: &[u8], nal_type: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = code.to_vec();
    out.push(nal_type);
    out.extend_from_slice(payload);
    out
}

fn sample_stream() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut aud = vec![0, 0, 0, 1, 9, 0xf0];
    aud.extend(nal(&[0, 0, 1], 0x67, &[0x11, 0x22]));
    aud.extend(nal(&[0, 0, 0, 1], 0x68, &[0x33]));
    aud.extend(nal(&[0, 0, 1], 0x65, &[0x44, 0x55, 0x66]));
    let mut second = vec![0, 0, 0, 1, 9, 0xf0];
    second.extend(nal(&[0, 0, 1], 0x41, &[0x77, 0x88]));
    let mut stream = aud.clone();
    stream.extend(&second);
    let expected_first = nal(&[0, 0, 0, 1], 0x67, &[0x11, 0x22])
        .into_iter()
        .chain(nal(&[0, 0, 0, 1], 0x68, &[0x33]))
        .chain(nal(&[0, 0, 0, 1], 0x65, &[0x44, 0x55, 0x66]))
        .collect();
    let expected_second = nal(&[0, 0, 0, 1], 0x41, &[0x77, 0x88]);
    (stream, expected_first, expected_second)
}

#[test]
fn au_splitter_handles_three_and_four_byte_start_codes_and_drops_aud() {
    let (stream, expected_first, expected_second) = sample_stream();
    let mut splitter = AuSplitter::new();
    let mut units = splitter.push(&stream);
    units.extend(splitter.flush());
    assert_eq!(units, vec![expected_first.clone(), expected_second.clone()]);
    assert!(au_has_idr(&units[0]));
    assert!(!au_has_idr(&units[1]));
    assert!(au_carries_parameter_or_idr(&units[0]));
    assert!(!au_contains_aud(&units[0]));
    assert!(!au_contains_aud(&units[1]));
}

#[test]
fn au_splitter_splits_cleanly_at_every_byte_boundary() {
    let (stream, expected_first, expected_second) = sample_stream();
    let expected = vec![expected_first, expected_second];
    for cut in 0..=stream.len() {
        let mut splitter = AuSplitter::new();
        let mut units = splitter.push(&stream[..cut]);
        units.extend(splitter.push(&stream[cut..]));
        units.extend(splitter.flush());
        assert_eq!(units, expected, "split at {cut}");
    }
    let mut splitter = AuSplitter::new();
    let mut units = Vec::new();
    for chunk in stream.chunks(1) {
        units.extend(splitter.push(chunk));
    }
    units.extend(splitter.flush());
    assert_eq!(units, expected);
    for size in [2, 3, 5, 7, 11, 13] {
        let mut splitter = AuSplitter::new();
        let mut units = Vec::new();
        for chunk in stream.chunks(size) {
            units.extend(splitter.push(chunk));
        }
        units.extend(splitter.flush());
        assert_eq!(units, expected, "chunk size {size}");
    }
}

#[test]
fn au_splitter_skips_leading_garbage_and_trailing_zero_padding() {
    let mut stream = vec![0xde, 0xad, 0x00, 0x00];
    let (raw, expected_first, expected_second) = sample_stream();
    stream.extend(raw);
    let mut splitter = AuSplitter::new();
    let mut units = splitter.push(&stream);
    units.extend(splitter.flush());
    assert_eq!(units, vec![expected_first, expected_second]);
    let mut padded = Vec::new();
    padded.extend_from_slice(&[0, 0, 1, 0x67, 0x11, 0x00, 0x00, 0x00]);
    padded.extend_from_slice(&[0, 0, 1, 0x65, 0x22]);
    padded.extend_from_slice(&[0, 0, 0, 1, 9, 0xf0]);
    padded.extend_from_slice(&[0, 0, 1, 0x41, 0x33]);
    let mut splitter = AuSplitter::new();
    let mut units = splitter.push(&padded);
    units.extend(splitter.flush());
    assert_eq!(
        units,
        vec![
            vec![0, 0, 0, 1, 0x67, 0x11, 0, 0, 0, 1, 0x65, 0x22],
            vec![0, 0, 0, 1, 0x41, 0x33],
        ]
    );
}

#[test]
fn latest_frame_slot_keeps_only_the_newest_frame() {
    let slot = LatestFrameSlot::new();
    assert!(slot.latest().is_none());
    slot.publish(2, 1, vec![1; 8]);
    slot.publish(1, 1, vec![2; 4]);
    slot.publish(1, 2, vec![3; 8]);
    let latest = slot.latest().expect("latest frame");
    assert_eq!((latest.width, latest.height), (1, 2));
    assert_eq!(latest.rgba, vec![3; 8]);
    assert_eq!(latest.seq, 3);
    slot.publish(2, 2, vec![0; 3]);
    let latest = slot.latest().expect("latest frame after invalid publish");
    assert_eq!(latest.rgba, vec![3; 8]);
    slot.clear();
    assert!(slot.latest().is_none());
    assert_eq!(slot.seq(), 4);
}

#[test]
fn encoder_args_match_video_call_contract() {
    let args = encoder_args(&EncoderSource::Camera("/dev/video0".into()));
    let has_pair = |first: &str, second: &str| {
        args.windows(2)
            .any(|window| window[0] == first && window[1] == second)
    };
    assert!(has_pair("-f", "v4l2"));
    assert!(has_pair("-framerate", "15"));
    assert!(has_pair("-video_size", "640x480"));
    assert!(args.contains(&"/dev/video0".to_owned()));
    assert!(has_pair("-c:v", "libx264"));
    assert!(has_pair("-profile:v", "baseline"));
    assert!(has_pair("-level", "3.1"));
    assert!(has_pair("-preset", "ultrafast"));
    assert!(has_pair("-tune", "zerolatency"));
    assert!(has_pair("-bf", "0"));
    assert!(has_pair("-g", "15"));
    assert!(has_pair("-pix_fmt", "yuv420p"));
    assert!(has_pair("-b:v", "800k"));
    assert!(has_pair("-maxrate", "900k"));
    assert!(has_pair("-bufsize", "1600k"));
    assert!(has_pair(
        "-x264-params",
        "repeat-headers=1:aud=1:annexb=1:scenecut=0"
    ));
    assert!(has_pair("-f", "h264"));
    assert_eq!(args.last().map(String::as_str), Some("pipe:1"));
    let filter = args
        .iter()
        .find(|arg| arg.contains("scale=640:480"))
        .expect("scale filter");
    assert!(filter.starts_with("fps=15,scale=640:480"));
    assert!(filter.contains("format=yuv420p"));
}

#[test]
fn camera_fallback_args_drop_v4l2_format_constraints() {
    let args = encoder_args_with(
        &EncoderSource::Camera("/dev/video0".into()),
        false,
    );
    assert!(!args.iter().any(|arg| arg == "-framerate"));
    assert!(!args.iter().any(|arg| arg == "-video_size"));
    assert!(args.windows(2).any(|pair| pair == ["-f", "v4l2"]));
    assert!(args.windows(2).any(|pair| pair == ["-i", "/dev/video0"]));
    let filter = args
        .iter()
        .find(|arg| arg.contains("scale=640:480"))
        .expect("scale filter");
    assert!(filter.starts_with("fps=15,scale=640:480"));
}

#[test]
fn decoder_args_match_video_call_contract() {
    let args = decoder_args(PEER_VIDEO_WIDTH, PEER_VIDEO_HEIGHT);
    let has_pair = |first: &str, second: &str| {
        args.windows(2)
            .any(|window| window[0] == first && window[1] == second)
    };
    assert!(has_pair("-fflags", "nobuffer"));
    assert!(has_pair("-flush_packets", "1"));
    assert!(has_pair("-flags", "low_delay"));
    assert!(has_pair("-probesize", "32"));
    assert!(has_pair("-analyzeduration", "0"));
    assert!(has_pair("-threads", "1"));
    assert!(has_pair("-f", "h264"));
    assert!(has_pair("-i", "pipe:0"));
    assert!(has_pair("-pix_fmt", "rgba"));
    assert!(has_pair("-f", "rawvideo"));
    assert_eq!(args.last().map(String::as_str), Some("pipe:1"));
    assert_eq!((PEER_VIDEO_WIDTH, PEER_VIDEO_HEIGHT), (1280, 720));
    let filter = args
        .iter()
        .find(|arg| arg.contains("scale=1280:720"))
        .expect("scale filter");
    assert!(filter.contains("pad=1280:720"));
}

#[test]
fn rgba_rotation_and_flip_handle_quarter_turns() {
    let width = 2;
    let height = 1;
    let rgba = vec![1, 2, 3, 4, 5, 6, 7, 8];
    let (w, h, out) = rotate_rgba(&rgba, width, height, 0);
    assert_eq!((w, h), (2, 1));
    assert_eq!(out, rgba);
    let (w, h, out) = rotate_rgba(&rgba, width, height, 1);
    assert_eq!((w, h), (1, 2));
    assert_eq!(out, vec![1, 2, 3, 4, 5, 6, 7, 8]);
    let (w, h, out) = rotate_rgba(&rgba, width, height, 2);
    assert_eq!((w, h), (2, 1));
    assert_eq!(out, vec![5, 6, 7, 8, 1, 2, 3, 4]);
    let (w, h, out) = rotate_rgba(&rgba, width, height, 3);
    assert_eq!((w, h), (1, 2));
    assert_eq!(out, vec![5, 6, 7, 8, 1, 2, 3, 4]);
    assert_eq!(
        flip_rgba_horizontal(&rgba, width, height),
        vec![5, 6, 7, 8, 1, 2, 3, 4]
    );
}

#[test]
fn au_flow_waits_for_idr_after_overflow() {
    assert_eq!(
        step_au_flow(AuFlow::Flowing, false, false),
        (AuFlow::Flowing, AuFlowAction::Accept)
    );
    assert_eq!(
        step_au_flow(AuFlow::Flowing, true, true),
        (AuFlow::Flowing, AuFlowAction::ClearAndAccept)
    );
    assert_eq!(
        step_au_flow(AuFlow::Flowing, false, true),
        (AuFlow::WaitingForIdr, AuFlowAction::ClearAndDrop)
    );
    assert_eq!(
        step_au_flow(AuFlow::WaitingForIdr, false, false),
        (AuFlow::WaitingForIdr, AuFlowAction::Drop)
    );
    assert_eq!(
        step_au_flow(AuFlow::WaitingForIdr, false, true),
        (AuFlow::WaitingForIdr, AuFlowAction::Drop)
    );
    assert_eq!(
        step_au_flow(AuFlow::WaitingForIdr, true, false),
        (AuFlow::Flowing, AuFlowAction::ClearAndAccept)
    );
    assert_eq!(
        step_au_flow(AuFlow::WaitingForIdr, true, true),
        (AuFlow::Flowing, AuFlowAction::ClearAndAccept)
    );
}

#[test]
fn au_queue_drops_until_idr_on_overflow_and_requests_keyframe() {
    let keyframes = Arc::new(AtomicUsize::new(0));
    let requested = keyframes.clone();
    let queue = AuQueue::<u8>::new(
        2,
        Some(Arc::new(move || {
            requested.fetch_add(1, Ordering::Relaxed);
        })),
    );
    queue.push(1, true);
    queue.push(2, false);
    assert_eq!(queue.len(), 2);
    queue.push(3, false);
    assert_eq!(queue.len(), 0);
    assert_eq!(keyframes.load(Ordering::Relaxed), 1);
    queue.push(4, false);
    assert_eq!(queue.len(), 0);
    assert_eq!(keyframes.load(Ordering::Relaxed), 2);
    queue.push(5, true);
    assert_eq!(queue.len(), 1);
    queue.push(6, false);
    assert_eq!(queue.len(), 2);
    queue.push(7, false);
    assert_eq!(queue.len(), 0);
    assert_eq!(keyframes.load(Ordering::Relaxed), 3);
    queue.push(8, true);
    queue.push(9, false);
    queue.close();
    assert_eq!(queue.pop_blocking(), Some(8));
    assert_eq!(queue.pop_blocking(), Some(9));
    assert_eq!(queue.pop_blocking(), None);
}

fn ffmpeg_has_encoder(name: &str) -> bool {
    let Ok(output) = Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
    else {
        return false;
    };
    String::from_utf8_lossy(&output.stdout).contains(name)
}

#[test]
fn ffmpeg_round_trip_with_lavfi_source() {
    if !ffmpeg_has_encoder("libx264") {
        return;
    }
    let outbound: AuQueue<Vec<u8>> = AuQueue::new(64, None);
    let preview = AuQueue::new(8, None);
    let peer_slot = LatestFrameSlot::new();
    let requester: KeyframeRequesterSlot = Arc::new(std::sync::Mutex::new(None));
    let (decoder, sink_tx) = DecoderSession::spawn_peer(
        PEER_VIDEO_WIDTH,
        PEER_VIDEO_HEIGHT,
        peer_slot.clone(),
        requester,
    )
    .expect("decoder");
    let forward_queue = outbound.clone();
    let au_count = Arc::new(AtomicUsize::new(0));
    let forward_count = au_count.clone();
    let forward = std::thread::spawn(move || {
        let mut first_au: Option<Vec<u8>> = None;
        while let Some(au) = forward_queue.pop_blocking() {
            if first_au.is_none() {
                first_au = Some(au.clone());
            }
            forward_count.fetch_add(1, Ordering::Relaxed);
            let frame = VideoFrame::builder()
                .data(au)
                .keyframe(false)
                .orientation(0)
                .maybe_sender(None)
                .maybe_device(None)
                .maybe_pid(None)
                .timestamp(0)
                .generation(1)
                .build();
            if sink_tx.send_blocking(frame).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        first_au
    });
    let encoder = match EncoderSession::spawn(
        EncoderSource::Lavfi {
            filter: "testsrc=size=640x480:rate=15".into(),
            frames: Some(16),
        },
        outbound.clone(),
        preview.clone(),
        None,
    ) {
        Ok(encoder) => encoder,
        Err(_) => {
            outbound.close();
            decoder.stop();
            let _ = forward.join();
            return;
        }
    };
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut seen = None;
    while Instant::now() < deadline {
        if let Some(frame) = peer_slot.latest() {
            seen = Some(frame);
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    encoder.stop();
    let first_au = forward.join().ok().flatten();
    decoder.stop();
    drop(preview);
    let first_au = first_au.expect("encoded access unit");
    assert!(au_has_idr(&first_au));
    assert!(!au_contains_aud(&first_au));
    assert!(au_count.load(Ordering::Relaxed) > 0);
    let frame = seen.expect("decoded frame");
    assert_eq!(
        (frame.width, frame.height),
        (PEER_VIDEO_WIDTH, PEER_VIDEO_HEIGHT)
    );
    assert_eq!(
        frame.rgba.len(),
        (PEER_VIDEO_WIDTH * PEER_VIDEO_HEIGHT * 4) as usize
    );
    assert!(frame.rgba.iter().any(|byte| *byte != 0));
}

#[test]
fn encoder_outputs_fifteen_fps_from_thirty_fps_source() {
    if !ffmpeg_has_encoder("libx264") {
        return;
    }
    let outbound = AuQueue::new(64, None);
    let preview = AuQueue::new(4, None);
    let encoder = match EncoderSession::spawn(
        EncoderSource::Lavfi {
            filter: "testsrc=size=640x480:rate=30:duration=2".into(),
            frames: None,
        },
        outbound.clone(),
        preview.clone(),
        None,
    ) {
        Ok(encoder) => encoder,
        Err(_) => return,
    };
    let mut units = Vec::new();
    while let Some(au) = outbound.pop_blocking() {
        units.push(au);
    }
    encoder.stop();
    assert!(
        (28..=32).contains(&units.len()),
        "expected about 30 AUs at 15 fps, got {}",
        units.len()
    );
    assert!(au_has_idr(&units[0]));
    assert!(!au_contains_aud(&units[0]));
}

#[test]
fn encoder_reports_startup_failure_without_blocking() {
    let failures = AuQueue::new(4, None);
    let (notice_tx, notice_rx) =
        async_channel::bounded::<VoipVideoError>(4);
    let missing = EncoderSource::Camera("/dev/whatsapp-rune-no-such-camera".into());
    let encoder = match EncoderSession::spawn(
        missing,
        failures.clone(),
        AuQueue::new(4, None),
        Some(notice_tx),
    ) {
        Ok(encoder) => encoder,
        Err(_) => return,
    };
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut failure = None;
    while Instant::now() < deadline {
        match notice_rx.try_recv() {
            Ok(error) => {
                failure = Some(error);
                break;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    encoder.stop();
    let error = failure.expect("startup failure notice");
    assert!(
        error.message().contains("camera") || error.message().contains("capture"),
        "unexpected failure message: {}",
        error.message()
    );
}

#[test]
fn decoder_stop_kills_child_blocked_on_stdin_promptly() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let pid_file = std::env::temp_dir().join(format!(
        "whatsapp-rune-decoder-stop-{}-{}.pid",
        std::process::id(),
        unique
    ));
    let pid_for_shell = pid_file.clone();
    let factory: Arc<dyn Fn() -> Command + Send + Sync> = Arc::new(move || {
        let mut command = Command::new("sh");
        command
            .arg("-c")
            .arg(format!(
                "echo $$ > {}; exec sleep 30",
                pid_for_shell.display()
            ));
        command
    });
    let feed = AuQueue::new(4, None);
    let slot = LatestFrameSlot::new();
    let requester: KeyframeRequesterSlot = Arc::new(std::sync::Mutex::new(None));
    let session = DecoderSession::spawn_with_command(
        960,
        720,
        slot,
        feed.clone(),
        requester,
        factory,
    )
    .expect("test decoder");
    feed.push(
        DecodeInput {
            data: vec![0x42; 4 * 1024 * 1024],
            orientation: 0,
        },
        true,
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    while !pid_file.is_file() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let pid: i32 = std::fs::read_to_string(&pid_file)
        .ok()
        .and_then(|raw| raw.trim().parse().ok())
        .unwrap_or(0);
    assert!(pid > 0, "test child did not start");
    std::thread::sleep(Duration::from_millis(100));
    let started = Instant::now();
    session.stop();
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(500),
        "decoder stop took {elapsed:?}"
    );
    let gone_deadline = Instant::now() + Duration::from_secs(2);
    let mut alive = true;
    while Instant::now() < gone_deadline {
        if !std::path::Path::new(&format!("/proc/{pid}")).exists() {
            alive = false;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = std::fs::remove_file(&pid_file);
    assert!(!alive, "decoder child {pid} survived stop");
}

#[test]
fn peer_decoder_decodes_720p_to_1280x720() {
    if !ffmpeg_has_encoder("libx264") {
        return;
    }
    let stream = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=1280x720:rate=20:duration=1",
            "-frames:v",
            "20",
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
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output();
    let Ok(output) = stream else {
        return;
    };
    if !output.status.success() || output.stdout.is_empty() {
        return;
    }
    let units = split_access_units(&output.stdout);
    assert!(units.len() >= 15);
    let slot = LatestFrameSlot::new();
    let requester: KeyframeRequesterSlot = Arc::new(std::sync::Mutex::new(None));
    let (decoder, sink_tx) = DecoderSession::spawn_peer(
        PEER_VIDEO_WIDTH,
        PEER_VIDEO_HEIGHT,
        slot.clone(),
        requester,
    )
    .expect("peer decoder");
    let sender = std::thread::spawn(move || {
        for (index, unit) in units.into_iter().enumerate() {
            let frame = VideoFrame::builder()
                .data(unit)
                .keyframe(index == 0)
                .orientation(0)
                .maybe_sender(None)
                .maybe_device(None)
                .maybe_pid(None)
                .timestamp((index as u32) * 4500)
                .generation(1)
                .build();
            if sink_tx.send_blocking(frame).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    });
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut seen = None;
    while Instant::now() < deadline {
        if let Some(frame) = slot.latest() {
            seen = Some(frame);
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    decoder.stop();
    let _ = sender.join();
    let frame = seen.expect("720p decoded frame");
    assert_eq!((frame.width, frame.height), (1280, 720));
}

#[test]
fn device_scan_sorts_numeric_nodes_and_keeps_probe_matches() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-cameras-{}-{}",
        std::process::id(),
        unique
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    for name in ["video10", "video2", "video0", "video1", "videoX", "other"] {
        std::fs::write(dir.join(name), b"x").expect("temp node");
    }
    let nodes = devices::scan_camera_nodes_with(&dir, |path| path.is_file());
    let names: Vec<String> = nodes
        .iter()
        .map(|(path, _)| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["video0", "video1", "video2", "video10"]);
    let cameras = devices::list_cameras_in_with(
        &dir,
        |path| path.is_file(),
        |path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name == "video0" || name == "video2" || name == "video10"
        },
    );
    let paths: Vec<String> = cameras.iter().map(|camera| camera.path.clone()).collect();
    assert_eq!(
        paths,
        vec![
            dir.join("video0").to_string_lossy().into_owned(),
            dir.join("video2").to_string_lossy().into_owned(),
            dir.join("video10").to_string_lossy().into_owned(),
        ]
    );
    assert!(cameras.iter().all(|camera| !camera.name.is_empty()));
    assert!(!devices::is_camera_device_node(&dir.join("video0")));
    assert!(scan_camera_nodes(&dir).is_empty());
    assert!(list_cameras_in(&dir, |_| true).is_empty());
    assert!(!camera_path_exists("/tmp/not-a-device"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn camera_device_check_accepts_char_devices_and_rejects_regular_files() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-char-check-{}-{}",
        std::process::id(),
        unique
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let regular = dir.join("video0");
    std::fs::write(&regular, b"x").expect("temp regular file");
    assert!(devices::is_camera_device_node(std::path::Path::new("/dev/null")));
    assert!(!camera_path_exists("/dev/null"));
    assert!(!camera_path_exists("/dev/../dev/video0"));
    assert!(!camera_path_exists("/tmp/video0"));
    assert!(!camera_path_exists("/dev/video"));
    assert!(!camera_path_exists("/dev/videoX"));
    assert!(!devices::is_camera_device_node(&regular));
    assert!(!camera_path_exists(regular.to_str().unwrap()));
    assert!(scan_camera_nodes(&dir).is_empty());
    let link = dir.join("video1");
    std::os::unix::fs::symlink("/dev/null", &link).expect("symlink to char device");
    assert!(devices::is_camera_device_node(&link));
    assert!(!camera_path_exists(link.to_str().unwrap()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn au_bridge_drops_when_full_and_exits_promptly_on_close() {
    let (out_tx, out_rx) = async_channel::bounded::<Vec<u8>>(4);
    for index in 0..4u8 {
        out_tx.try_send(vec![index]).expect("fill channel");
    }
    let outbound = AuQueue::new(32, None);
    let bridge = local::spawn_au_bridge(outbound.clone(), out_tx).expect("au bridge");
    for index in 0..25u8 {
        outbound.push(vec![100 + index], index == 0);
    }
    outbound.close();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = bridge.join();
        let _ = done_tx.send(());
    });
    done_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("au bridge must exit without deadlocking");
    assert_eq!(out_rx.len(), 4);
}

#[test]
fn ffmpeg_video_io_stop_closes_source_and_finishes_with_full_channel() {
    let _video_test_lock = VIDEO_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let io = local::FfmpegVideoIo::test_io();
    let source = io.source();
    let rx = source.frames();
    let dest = io.outbound_sender().expect("outbound sender");
    for index in 0..4u8 {
        dest.try_send(vec![index]).expect("fill channel");
    }
    let outbound = AuQueue::new(32, None);
    let preview_feed = AuQueue::new(4, None);
    let bridge = local::spawn_au_bridge(outbound.clone(), dest).expect("au bridge");
    for index in 0..25u8 {
        outbound.push(vec![200 + index], index == 0);
    }
    if ffmpeg_has_encoder("libx264") {
        let encoder = EncoderSession::spawn(
            EncoderSource::Lavfi {
                filter: "testsrc=size=64x64:rate=15".to_string(),
                frames: None,
            },
            outbound.clone(),
            preview_feed.clone(),
            None,
        )
        .expect("test camera encoder");
        let preview = DecoderSession::spawn_preview(
            PREVIEW_VIDEO_WIDTH,
            PREVIEW_VIDEO_HEIGHT,
            io.local_slot.clone(),
            preview_feed,
        )
        .expect("test camera preview");
        *io.local.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(local::LocalCapture::Camera {
                encoder,
                preview,
                bridge: Some(bridge),
            });
    } else {
        outbound.close();
        let _ = bridge.join();
    }
    let io = Arc::new(io);
    let stopper = io.clone();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        stopper.stop();
        let _ = done_tx.send(());
    });
    done_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("io stop must not deadlock on full outbound channel");
    assert!(rx.is_closed());
    assert!(io.outbound_sender().is_err());
    assert_eq!(rx.len(), 4);
}

