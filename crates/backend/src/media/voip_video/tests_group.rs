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

fn ffmpeg_has_libx264() -> bool {
    Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|line| line.split_whitespace().any(|word| word == "libx264"))
        })
}

fn synthetic_stream(color: &str, width: u32, height: u32, frames: u32) -> Option<Vec<Vec<u8>>> {
    if !ffmpeg_has_libx264() {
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
        std::thread::sleep(Duration::from_millis(15));
    }
    condition()
}

fn center_pixel(frame: &LatestFrameSlot) -> Option<(u8, u8, u8)> {
    let latest = frame.latest()?;
    let x = latest.width / 2;
    let y = latest.height / 2;
    let index = ((y as usize) * (latest.width as usize) + x as usize) * 4;
    Some((
        latest.rgba[index],
        latest.rgba[index + 1],
        latest.rgba[index + 2],
    ))
}

#[test]
fn group_router_splits_two_interleaved_colour_streams_per_participant() {
    let _video_test_lock = video_test_lock();
    let Some(red) = synthetic_stream("red", 320, 180, 6) else {
        return;
    };
    let Some(blue) = synthetic_stream("blue", 320, 180, 6) else {
        return;
    };
    let group = GroupPeerVideo::new();
    let requester: KeyframeRequesterSlot = Arc::new(Mutex::new(None));
    group.reset(requester);
    let a = sender_jid("100000000000001");
    let b = sender_jid("100000000000002");
    let count = red.len().max(blue.len());
    for index in 0..count {
        if let Some(au) = red.get(index) {
            assert!(group.route(frame_for(&a, au, index == 0, index as u32 * 4500)));
        }
        if let Some(au) = blue.get(index) {
            assert!(group.route(frame_for(&b, au, index == 0, index as u32 * 4500)));
        }
    }
    let a_sender = a.to_non_ad_string();
    let b_sender = b.to_non_ad_string();
    assert!(wait_for(Duration::from_secs(4), || {
        let slots = group.snapshot_slots();
        slots.len() == 2
            && slots
                .iter()
                .all(|slot| slot.slot.latest().is_some())
    }));
    let slots = group.snapshot_slots();
    let red_slot = slots
        .iter()
        .find(|slot| slot.sender == a_sender)
        .expect("red participant slot");
    let blue_slot = slots
        .iter()
        .find(|slot| slot.sender == b_sender)
        .expect("blue participant slot");
    let (r1, g1, b1) = center_pixel(&red_slot.slot).expect("red decoded frame");
    let (r2, g2, b2) = center_pixel(&blue_slot.slot).expect("blue decoded frame");
    assert!(
        r1 > 180 && g1 < 80 && b1 < 80,
        "red tile got wrong colour: ({r1}, {g1}, {b1})"
    );
    assert!(
        b2 > 160 && r2 < 80 && g2 < 80,
        "blue tile got wrong colour: ({r2}, {g2}, {b2})"
    );
    let red_latest = red_slot.slot.latest().expect("red bounds");
    assert_eq!((red_latest.width, red_latest.height), (GROUP_PEER_WIDTH, GROUP_PEER_HEIGHT));
    let blue_latest = blue_slot.slot.latest().expect("blue bounds");
    assert_eq!((blue_latest.width, blue_latest.height), (GROUP_PEER_WIDTH, GROUP_PEER_HEIGHT));
}

#[test]
fn group_router_caps_decoders_at_four_and_bounds_the_screen_sharer() {
    let _video_test_lock = video_test_lock();
    let Some(stream) = synthetic_stream("red", 320, 180, 6) else {
        return;
    };
    let group = GroupPeerVideo::new();
    let requester: KeyframeRequesterSlot = Arc::new(Mutex::new(None));
    group.reset(requester);
    let senders: Vec<Jid> = (1..=5)
        .map(|index| sender_jid(&format!("10000000000000{index}")))
        .collect();
    for (index, sender) in senders[..4].iter().enumerate() {
        for (frame_index, au) in stream.iter().enumerate() {
            group.route(frame_for(
                sender,
                au,
                frame_index == 0,
                frame_index as u32 * 4500 + index as u32,
            ));
        }
    }
    let fifth = &senders[4];
    for (frame_index, au) in stream.iter().enumerate() {
        let _ = group.route(frame_for(fifth, au, frame_index == 0, frame_index as u32 * 4500));
    }
    assert!(wait_for(Duration::from_secs(3), || {
        let slots = group.snapshot_slots();
        slots.len() == GROUP_MAX_DECODERS
            && slots.iter().all(|slot| slot.slot.latest().is_some())
    }));
    let slots = group.snapshot_slots();
    assert_eq!(slots.len(), GROUP_MAX_DECODERS);
    let fifth_sender = fifth.to_non_ad_string();
    assert!(slots.iter().all(|slot| slot.sender != fifth_sender));

    group.set_screen_sharer(Some(fifth_sender.clone()));
    for (frame_index, au) in stream.iter().enumerate() {
        assert!(group.route(frame_for(
            fifth,
            au,
            frame_index == 0,
            frame_index as u32 * 4500
        )));
    }
    assert!(wait_for(Duration::from_secs(4), || {
        let slots = group.snapshot_slots();
        slots.len() == GROUP_MAX_DECODERS
            && slots.iter().any(|slot| {
                slot.sender == fifth_sender
                    && slot
                        .slot
                        .latest()
                        .is_some_and(|frame| frame.width == PEER_VIDEO_WIDTH && frame.height == PEER_VIDEO_HEIGHT)
            })
    }));
    let screen_slot = group
        .snapshot_slots()
        .into_iter()
        .find(|slot| slot.sender == fifth_sender)
        .expect("screen sharer retained");
    let screen_frame = screen_slot.slot.latest().expect("screen frame");
    assert_eq!((screen_frame.width, screen_frame.height), (PEER_VIDEO_WIDTH, PEER_VIDEO_HEIGHT));

    group.set_screen_sharer(None);
    let old_id = screen_slot.id;
    for (frame_index, au) in stream.iter().enumerate() {
        group.route(frame_for(
            fifth,
            au,
            frame_index == 0,
            frame_index as u32 * 4500,
        ));
    }
    assert!(wait_for(Duration::from_secs(4), || {
        let slots = group.snapshot_slots();
        slots.iter().any(|slot| {
            slot.sender == fifth_sender
                && slot.id != old_id
                && slot.slot.latest().is_some_and(|frame| {
                    frame.width == GROUP_PEER_WIDTH && frame.height == GROUP_PEER_HEIGHT
                })
        })
    }));
}

#[test]
fn group_router_expires_idle_streams_and_drops_removed_participants() {
    let _video_test_lock = video_test_lock();
    let Some(stream) = synthetic_stream("blue", 320, 180, 6) else {
        return;
    };
    let group = GroupPeerVideo::with_stale_for_test(Duration::from_millis(120));
    let requester: KeyframeRequesterSlot = Arc::new(Mutex::new(None));
    group.reset(requester);
    let a = sender_jid("100000000000011");
    let b = sender_jid("100000000000012");
    for (index, au) in stream.iter().enumerate() {
        group.route(frame_for(&a, au, index == 0, index as u32 * 4500));
    }
    assert!(wait_for(Duration::from_secs(3), || {
        group.snapshot_slots().len() == 1
            && group.snapshot_slots()[0].slot.latest().is_some()
    }));
    assert!(wait_for(Duration::from_secs(2), || group.snapshot_slots().is_empty()));

    for (index, au) in stream.iter().enumerate() {
        group.route(frame_for(&a, au, index == 0, index as u32 * 4500));
    }
    assert!(wait_for(Duration::from_secs(3), || {
        group.snapshot_slots().len() == 1
    }));
    group.update_participants(vec![b.to_non_ad_string()]);
    assert!(group.snapshot_slots().is_empty());
    for (index, au) in stream.iter().enumerate() {
        group.route(frame_for(&a, au, index == 0, index as u32 * 4500));
    }
    assert!(group.snapshot_slots().is_empty());
}

fn child_ffmpeg_cpu_ticks() -> u64 {
    let pid = std::process::id().to_string();
    let mut total = 0u64;
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return 0;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{name}/stat")) else {
            continue;
        };
        let Some(open) = stat.find('(') else { continue };
        let Some(close) = stat.rfind(')') else { continue };
        let comm = &stat[open + 1..close];
        if comm != "ffmpeg" {
            continue;
        }
        let rest: Vec<&str> = stat[close + 2..].split_whitespace().collect();
        if rest.get(1) != Some(&pid.as_str()) {
            continue;
        }
        let Some(utime) = rest.get(11).and_then(|value| value.parse::<u64>().ok()) else {
            continue;
        };
        let Some(stime) = rest.get(12).and_then(|value| value.parse::<u64>().ok()) else {
            continue;
        };
        total += utime + stime;
    }
    total
}

#[test]
fn group_four_stream_decode_keeps_all_tiles_and_measures_cpu() {
    let _video_test_lock = video_test_lock();
    let colours = ["red", "blue", "green", "yellow"];
    let mut streams = Vec::new();
    for colour in colours {
        let Some(stream) = synthetic_stream(colour, 320, 180, 15) else {
            return;
        };
        streams.push(stream);
    }
    let group = GroupPeerVideo::new();
    let requester: KeyframeRequesterSlot = Arc::new(Mutex::new(None));
    group.reset(requester);
    let senders: Vec<Jid> = (1..=4)
        .map(|index| sender_jid(&format!("10000000000002{index}")))
        .collect();
    for step in 0..6 {
        for (index, sender) in senders.iter().enumerate() {
            let au = &streams[index][step % streams[index].len()];
            group.route(frame_for(
                sender,
                au,
                step == 0,
                step as u32 * 4500 + index as u32,
            ));
        }
    }
    assert!(wait_for(Duration::from_secs(4), || {
        let slots = group.snapshot_slots();
        slots.len() == 4 && slots.iter().all(|slot| slot.slot.latest().is_some())
    }));
    let started = Instant::now();
    let ticks_before = child_ffmpeg_cpu_ticks();
    let mut step = 6usize;
    while started.elapsed() < Duration::from_millis(2400) {
        for (index, sender) in senders.iter().enumerate() {
            let frames = &streams[index];
            let au = &frames[step % frames.len()];
            group.route(frame_for(
                sender,
                au,
                step.is_multiple_of(frames.len()),
                step as u32 * 4500 + index as u32,
            ));
        }
        step += 1;
        std::thread::sleep(Duration::from_millis(66));
    }
    let elapsed = started.elapsed();
    let ticks_after = child_ffmpeg_cpu_ticks();
    assert_eq!(group.snapshot_slots().len(), 4);
    assert!(
        group
            .snapshot_slots()
            .iter()
            .all(|slot| slot.slot.latest().is_some())
    );
    let cpu_secs = ticks_after.saturating_sub(ticks_before) as f64 / 100.0;
    let cpu_percent = cpu_secs / elapsed.as_secs_f64() * 100.0;
    println!(
        "group 4 stream decode: {:.2}s wall, {} frames, CPU {:.2}s ({:.0}%)",
        elapsed.as_secs_f64(),
        step - 6,
        cpu_secs,
        cpu_percent
    );
}

fn group_expire_thread_count() -> usize {
    let Ok(entries) = std::fs::read_dir("/proc/self/task") else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| {
            std::fs::read_to_string(entry.path().join("comm"))
                .is_ok_and(|name| name.trim().starts_with("voip-group"))
        })
        .count()
}

#[test]
fn group_expire_thread_exists_only_while_decoders_are_active() {
    let _video_test_lock = video_test_lock();
    let Some(stream) = synthetic_stream("blue", 320, 180, 3) else {
        return;
    };
    let before = group_expire_thread_count();
    let group = GroupPeerVideo::with_stale_for_test(Duration::from_millis(120));
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(group_expire_thread_count(), before);
    let sender = sender_jid("100000000000015");
    group.route(frame_for(&sender, &stream[0], true, 0));
    assert!(wait_for(Duration::from_secs(1), || {
        group_expire_thread_count() > before
    }));
    drop(group);
    assert!(wait_for(Duration::from_secs(1), || {
        group_expire_thread_count() == before
    }));
}
