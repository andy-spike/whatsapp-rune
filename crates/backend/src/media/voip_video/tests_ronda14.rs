use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::decoder::{
    BackoffConfig, HealthEvent, MAX_CONSECUTIVE_CRASHES, SupervisorHealth, backoff_delay,
    can_spawn_now, step_health,
};
use super::*;

fn make_input(size: usize) -> DecodeInput {
    DecodeInput {
        data: vec![0x42; size],
        orientation: 0,
    }
}

fn wait_for<F: Fn() -> bool>(timeout: Duration, condition: F) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    condition()
}

#[test]
fn supervisor_health_backoff_trips_and_resets_on_decoded_frame() {
    let config = BackoffConfig::default();
    let start = Instant::now();
    assert!(can_spawn_now(SupervisorHealth::Healthy, start));
    assert_eq!(backoff_delay(1, &config), Duration::from_millis(50));
    assert_eq!(backoff_delay(2, &config), Duration::from_millis(100));
    assert_eq!(backoff_delay(3, &config), Duration::from_millis(200));
    assert_eq!(backoff_delay(4, &config), Duration::from_millis(400));
    assert_eq!(backoff_delay(5, &config), Duration::from_millis(400));

    let mut state = SupervisorHealth::Healthy;
    for expected_crash in 1..MAX_CONSECUTIVE_CRASHES {
        state = step_health(state, HealthEvent::Crashed { now: start }, &config);
        match state {
            SupervisorHealth::BackingOff {
                consecutive_crashes,
                next_retry,
            } => {
                assert_eq!(consecutive_crashes, expected_crash);
                assert!(!can_spawn_now(state, next_retry - Duration::from_millis(1)));
                assert!(can_spawn_now(state, next_retry));
            }
            other => panic!("expected BackingOff, got {other:?}"),
        }
    }

    state = step_health(state, HealthEvent::Crashed { now: start }, &config);
    assert_eq!(
        state,
        SupervisorHealth::Tripped {
            retry_at: start + Duration::from_secs(30)
        }
    );
    assert!(!can_spawn_now(state, start + Duration::from_secs(29)));
    assert!(can_spawn_now(state, start + Duration::from_secs(30)));

    let later = start + Duration::from_secs(31);
    let retripped = step_health(state, HealthEvent::Crashed { now: later }, &config);
    assert_eq!(
        retripped,
        SupervisorHealth::Tripped {
            retry_at: later + Duration::from_secs(30)
        }
    );

    let reset = step_health(retripped, HealthEvent::DecodedFrame, &config);
    assert_eq!(reset, SupervisorHealth::Healthy);
    let first_after_reset = step_health(reset, HealthEvent::Crashed { now: later }, &config);
    assert_eq!(
        first_after_reset,
        SupervisorHealth::BackingOff {
            consecutive_crashes: 1,
            next_retry: later + Duration::from_millis(50),
        }
    );
}

#[test]
fn decoder_single_frame_crash_caps_attempts_without_spinning() {
    let spawns = Arc::new(AtomicUsize::new(0));
    let spawns_for_factory = spawns.clone();
    let factory: Arc<dyn Fn() -> Command + Send + Sync> = Arc::new(move || {
        spawns_for_factory.fetch_add(1, Ordering::AcqRel);
        let mut command = Command::new("sh");
        command.arg("-c").arg("exit 1");
        command
    });
    let feed = AuQueue::new(4, None);
    let slot = LatestFrameSlot::new();
    let keyframes = Arc::new(AtomicUsize::new(0));
    let keyframes_slot = keyframes.clone();
    let requester: KeyframeRequesterSlot = Arc::new(Mutex::new(Some(Arc::new(move || {
        keyframes_slot.fetch_add(1, Ordering::AcqRel);
    }))));
    let zero_backoff = BackoffConfig {
        base_backoff: Duration::ZERO,
        max_backoff: Duration::ZERO,
        max_consecutive_crashes: MAX_CONSECUTIVE_CRASHES,
        cooldown: Duration::from_secs(30),
    };
    let session = DecoderSession::spawn_with_command_and_backoff(
        2,
        2,
        slot,
        feed.clone(),
        requester,
        factory,
        zero_backoff,
    )
    .expect("spawn decoder");
    feed.push(make_input(4 * 1024 * 1024), true);
    assert!(wait_for(Duration::from_secs(2), || {
        spawns.load(Ordering::Acquire) == 2
    }));
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(spawns.load(Ordering::Acquire), 2);
    assert!(keyframes.load(Ordering::Acquire) >= 2);
    session.stop();
}

#[test]
fn decoder_consecutive_crashes_backoff_and_trip_circuit_breaker() {
    let spawns = Arc::new(AtomicUsize::new(0));
    let spawns_for_factory = spawns.clone();
    let factory: Arc<dyn Fn() -> Command + Send + Sync> = Arc::new(move || {
        spawns_for_factory.fetch_add(1, Ordering::AcqRel);
        let mut command = Command::new("sh");
        command.arg("-c").arg("sleep 0.02; exit 1");
        command
    });
    let feed = AuQueue::new(32, None);
    let slot = LatestFrameSlot::new();
    let requester: KeyframeRequesterSlot = Arc::new(Mutex::new(None));
    let fast_backoff = BackoffConfig {
        base_backoff: Duration::from_millis(10),
        max_backoff: Duration::from_millis(20),
        max_consecutive_crashes: MAX_CONSECUTIVE_CRASHES,
        cooldown: Duration::from_secs(30),
    };
    let session = DecoderSession::spawn_with_command_and_backoff(
        2,
        2,
        slot,
        feed.clone(),
        requester,
        factory,
        fast_backoff,
    )
    .expect("spawn decoder");
    for _ in 0..20 {
        feed.push(make_input(16), true);
        std::thread::sleep(Duration::from_millis(55));
    }
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(
        spawns.load(Ordering::Acquire),
        MAX_CONSECUTIVE_CRASHES as usize
    );
    let stop_started = Instant::now();
    session.stop();
    assert!(
        stop_started.elapsed() < Duration::from_millis(250),
        "stop while tripped took {:?}",
        stop_started.elapsed()
    );
}

#[test]
fn decoder_rapid_burst_during_backoff_drops_without_fork_storm_and_stops_immediately() {
    let spawns = Arc::new(AtomicUsize::new(0));
    let spawns_for_factory = spawns.clone();
    let factory: Arc<dyn Fn() -> Command + Send + Sync> = Arc::new(move || {
        spawns_for_factory.fetch_add(1, Ordering::AcqRel);
        let mut command = Command::new("sh");
        command.arg("-c").arg("exit 1");
        command
    });
    let feed = AuQueue::new(32, None);
    let slot = LatestFrameSlot::new();
    let requester: KeyframeRequesterSlot = Arc::new(Mutex::new(None));
    let long_backoff = BackoffConfig {
        base_backoff: Duration::from_secs(10),
        max_backoff: Duration::from_secs(10),
        max_consecutive_crashes: MAX_CONSECUTIVE_CRASHES,
        cooldown: Duration::from_secs(30),
    };
    let session = DecoderSession::spawn_with_command_and_backoff(
        2,
        2,
        slot,
        feed.clone(),
        requester,
        factory,
        long_backoff,
    )
    .expect("spawn decoder");
    for _ in 0..20 {
        feed.push(make_input(4 * 1024 * 1024), true);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(wait_for(Duration::from_secs(2), || {
        spawns.load(Ordering::Acquire) == 1
    }));
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(spawns.load(Ordering::Acquire), 1);
    let stop_started = Instant::now();
    session.stop();
    assert!(
        stop_started.elapsed() < Duration::from_millis(250),
        "stop during backoff took {:?}",
        stop_started.elapsed()
    );
}

#[test]
fn decoder_recovers_after_decoded_frame_resets_consecutive_crashes() {
    let spawns = Arc::new(AtomicUsize::new(0));
    let spawns_for_factory = spawns.clone();
    let factory: Arc<dyn Fn() -> Command + Send + Sync> = Arc::new(move || {
        let index = spawns_for_factory.fetch_add(1, Ordering::AcqRel) + 1;
        let mut command = Command::new("sh");
        if index <= (MAX_CONSECUTIVE_CRASHES as usize - 1) {
            command.arg("-c").arg("sleep 0.02; exit 1");
        } else {
            command
                .arg("-c")
                .arg("head -c 16 /dev/zero; sleep 0.02; exit 1");
        }
        command
    });
    let feed = AuQueue::new(32, None);
    let slot = LatestFrameSlot::new();
    let requester: KeyframeRequesterSlot = Arc::new(Mutex::new(None));
    let backoff = BackoffConfig {
        base_backoff: Duration::from_millis(15),
        max_backoff: Duration::from_millis(30),
        max_consecutive_crashes: MAX_CONSECUTIVE_CRASHES,
        cooldown: Duration::from_secs(30),
    };
    let session = DecoderSession::spawn_with_command_and_backoff(
        2,
        2,
        slot.clone(),
        feed.clone(),
        requester,
        factory,
        backoff,
    )
    .expect("spawn decoder");
    let crashes_before_healthy = MAX_CONSECUTIVE_CRASHES as usize - 1;
    for _ in 0..crashes_before_healthy {
        feed.push(make_input(16), true);
        std::thread::sleep(Duration::from_millis(60));
        feed.push(make_input(16), true);
        std::thread::sleep(Duration::from_millis(60));
    }
    assert_eq!(spawns.load(Ordering::Acquire), crashes_before_healthy);

    feed.push(make_input(16), true);
    assert!(wait_for(Duration::from_secs(2), || slot.seq() >= 1));
    let seq_after_first = slot.seq();
    std::thread::sleep(Duration::from_millis(60));

    feed.push(make_input(16), true);
    std::thread::sleep(Duration::from_millis(60));
    feed.push(make_input(16), true);
    assert!(wait_for(Duration::from_secs(2), || {
        slot.seq() > seq_after_first
    }));
    assert!(spawns.load(Ordering::Acquire) > MAX_CONSECUTIVE_CRASHES as usize);
    session.stop();
}
