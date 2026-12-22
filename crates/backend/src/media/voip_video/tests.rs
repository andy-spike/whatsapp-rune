use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use whatsapp_rust::async_channel;
use whatsapp_rust::voip::VideoFrame;

use super::annexb::au_contains_aud;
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
    assert!(filter.contains("format=yuv420p"));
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
    let filter = args
        .iter()
        .find(|arg| arg.contains("scale=480:360"))
        .expect("scale filter");
    assert!(filter.contains("pad=480:360"));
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
    assert_eq!(flip_rgba_horizontal(&rgba, width, height), vec![5, 6, 7, 8, 1, 2, 3, 4]);
}

#[test]
fn ffmpeg_has_libx264_for_round_trip() {
    let Ok(output) = std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
    else {
        return;
    };
    let text = String::from_utf8_lossy(&output.stdout);
    if !text.contains("libx264") {
        return;
    }
    let (outgoing_tx, outgoing_rx) = async_channel::bounded::<Vec<u8>>(4);
    let (preview_tx, preview_rx) = async_channel::bounded::<Vec<u8>>(4);
    let peer_slot = LatestFrameSlot::new();
    let requester: KeyframeRequesterSlot = Arc::new(std::sync::Mutex::new(None));
    let (decoder, sink_tx) =
        DecoderSession::spawn_peer(PEER_VIDEO_WIDTH, PEER_VIDEO_HEIGHT, peer_slot.clone(), requester)
            .expect("decoder");
    let au_count = Arc::new(AtomicUsize::new(0));
    let forward_count = au_count.clone();
    let forward = std::thread::spawn(move || {
        let mut first_au: Option<Vec<u8>> = None;
        while let Ok(au) = outgoing_rx.recv_blocking() {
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
        }
        first_au
    });
    let encoder = match EncoderSession::spawn(
        EncoderSource::Lavfi {
            filter: "testsrc=size=640x480:rate=15".into(),
            frames: Some(16),
        },
        outgoing_tx,
        preview_tx,
    ) {
        Ok(encoder) => encoder,
        Err(_) => {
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
    drop(preview_rx);
    let first_au = first_au.expect("encoded access unit");
    assert!(au_has_idr(&first_au));
    assert!(!au_contains_aud(&first_au));
    assert!(au_count.load(Ordering::Relaxed) > 0);
    let frame = seen.expect("decoded frame");
    assert_eq!((frame.width, frame.height), (PEER_VIDEO_WIDTH, PEER_VIDEO_HEIGHT));
    assert_eq!(
        frame.rgba.len(),
        (PEER_VIDEO_WIDTH * PEER_VIDEO_HEIGHT * 4) as usize
    );
    assert!(frame.rgba.iter().any(|byte| *byte != 0));
}

#[test]
fn device_scan_sorts_numeric_nodes_and_keeps_probe_matches() {
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-cameras-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    for name in ["video10", "video2", "video0", "video1", "videoX", "other"] {
        std::fs::write(dir.join(name), b"x").expect("temp node");
    }
    let nodes = scan_camera_nodes(&dir);
    let names: Vec<String> = nodes
        .iter()
        .map(|(path, _)| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["video0", "video1", "video2", "video10"]);
    let cameras = list_cameras_in(&dir, |path| {
        let name = path.file_name().unwrap().to_string_lossy();
        name == "video0" || name == "video2" || name == "video10"
    });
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
    assert!(!camera_path_exists("/tmp/not-a-device"));
    let _ = std::fs::remove_dir_all(&dir);
}
