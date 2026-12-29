use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use whatsapp_rust::async_channel::Sender;
use whatsapp_rust::voip::VideoFrame;

use super::annexb::{au_carries_parameter_or_idr, au_has_idr, AUD_NAL};
use super::{AuQueue, ChildGuard, DecodeInput, LatestFrameSlot, VoipVideoError, spawn_stderr_drain};

pub const PEER_VIDEO_WIDTH: u32 = 1280;
pub const PEER_VIDEO_HEIGHT: u32 = 720;
pub const PREVIEW_VIDEO_WIDTH: u32 = 256;
pub const PREVIEW_VIDEO_HEIGHT: u32 = 192;
const PEER_QUEUE_CAPACITY: usize = 6;
const PEER_SINK_CAPACITY: usize = 8;
pub(crate) const MAX_CONSECUTIVE_CRASHES: u32 = 5;
const MAX_ATTEMPTS_PER_FRAME: u32 = 2;
const BASE_BACKOFF: Duration = Duration::from_millis(50);
const MAX_BACKOFF: Duration = Duration::from_millis(400);
const CIRCUIT_COOLDOWN: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug)]
pub(crate) struct BackoffConfig {
    pub base_backoff: Duration,
    pub max_backoff: Duration,
    pub max_consecutive_crashes: u32,
    pub cooldown: Duration,
}

impl Default for BackoffConfig {
    fn default() -> Self {
        Self {
            base_backoff: BASE_BACKOFF,
            max_backoff: MAX_BACKOFF,
            max_consecutive_crashes: MAX_CONSECUTIVE_CRASHES,
            cooldown: CIRCUIT_COOLDOWN,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SupervisorHealth {
    Healthy,
    BackingOff {
        consecutive_crashes: u32,
        next_retry: Instant,
    },
    Tripped {
        retry_at: Instant,
    },
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum HealthEvent {
    DecodedFrame,
    Crashed { now: Instant },
}

pub(crate) fn backoff_delay(consecutive_crashes: u32, config: &BackoffConfig) -> Duration {
    let shift = consecutive_crashes.saturating_sub(1).min(31);
    let factor = 1u32 << shift;
    config
        .base_backoff
        .saturating_mul(factor)
        .min(config.max_backoff)
}

pub(crate) fn step_health(
    state: SupervisorHealth,
    event: HealthEvent,
    config: &BackoffConfig,
) -> SupervisorHealth {
    match event {
        HealthEvent::DecodedFrame => SupervisorHealth::Healthy,
        HealthEvent::Crashed { now } => {
            let previous = match state {
                SupervisorHealth::Healthy => 0,
                SupervisorHealth::BackingOff {
                    consecutive_crashes,
                    ..
                } => consecutive_crashes,
                SupervisorHealth::Tripped { .. } => config.max_consecutive_crashes,
            };
            let consecutive_crashes = previous.saturating_add(1);
            if consecutive_crashes >= config.max_consecutive_crashes {
                SupervisorHealth::Tripped {
                    retry_at: now + config.cooldown,
                }
            } else {
                SupervisorHealth::BackingOff {
                    consecutive_crashes,
                    next_retry: now + backoff_delay(consecutive_crashes, config),
                }
            }
        }
    }
}

pub(crate) fn can_spawn_now(state: SupervisorHealth, now: Instant) -> bool {
    match state {
        SupervisorHealth::Healthy => true,
        SupervisorHealth::BackingOff { next_retry, .. } => now >= next_retry,
        SupervisorHealth::Tripped { retry_at } => now >= retry_at,
    }
}

fn sync_decoded_progress(
    decoded_frames: &AtomicU64,
    last_decoded_frames: &mut u64,
    health: &mut SupervisorHealth,
) {
    let current = decoded_frames.load(Ordering::Acquire);
    if current > *last_decoded_frames {
        *last_decoded_frames = current;
        *health = step_health(
            *health,
            HealthEvent::DecodedFrame,
            &BackoffConfig::default(),
        );
    }
}

pub type KeyframeRequesterSlot = Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;
pub(crate) type CommandFactory = Arc<dyn Fn() -> Command + Send + Sync>;

pub fn decoder_args(width: u32, height: u32) -> Vec<String> {
    let filter = format!(
        "scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2"
    );
    vec![
        "-nostdin".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-flags".into(),
        "low_delay".into(),
        "-probesize".into(),
        "32".into(),
        "-analyzeduration".into(),
        "0".into(),
        "-threads".into(),
        "1".into(),
        "-f".into(),
        "h264".into(),
        "-i".into(),
        "pipe:0".into(),
        "-fflags".into(),
        "nobuffer".into(),
        "-flush_packets".into(),
        "1".into(),
        "-an".into(),
        "-vf".into(),
        filter,
        "-pix_fmt".into(),
        "rgba".into(),
        "-f".into(),
        "rawvideo".into(),
        "pipe:1".into(),
    ]
}

pub fn rotate_rgba(rgba: &[u8], width: u32, height: u32, orientation: u8) -> (u32, u32, Vec<u8>) {
    let w = width as usize;
    let h = height as usize;
    let turns = orientation % 4;
    if w == 0 || h == 0 || rgba.len() != w * h * 4 {
        return (width, height, rgba.to_vec());
    }
    if turns == 0 {
        return (width, height, rgba.to_vec());
    }
    let mut out = vec![0u8; rgba.len()];
    if turns == 2 {
        for index in 0..w * h {
            let src = index * 4;
            let dst_index = w * h - 1 - index;
            out[dst_index * 4..dst_index * 4 + 4].copy_from_slice(&rgba[src..src + 4]);
        }
        return (width, height, out);
    }
    let (out_w, out_h) = (h, w);
    for y in 0..h {
        for x in 0..w {
            let src = (y * w + x) * 4;
            let (dst_x, dst_y) = if turns == 1 {
                (h - 1 - y, x)
            } else {
                (y, w - 1 - x)
            };
            let dst = (dst_y * out_w + dst_x) * 4;
            out[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
        }
    }
    (out_w as u32, out_h as u32, out)
}

pub fn flip_rgba_horizontal(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || rgba.len() != w * h * 4 {
        return rgba.to_vec();
    }
    let mut out = vec![0u8; rgba.len()];
    for y in 0..h {
        let row = y * w * 4;
        for x in 0..w {
            let src = row + x * 4;
            let dst = row + (w - 1 - x) * 4;
            out[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
        }
    }
    out
}

fn request_keyframe(slot: &KeyframeRequesterSlot) {
    let requester = slot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Some(requester) = requester {
        requester();
    }
}

struct StartedDecoder {
    stdin: Option<std::process::ChildStdin>,
    reader: JoinHandle<()>,
    stderr: JoinHandle<String>,
}

fn cleanup_decoder(guard: &ChildGuard, started: &mut Option<StartedDecoder>) {
    let Some(mut decoder) = started.take() else {
        return;
    };
    guard.terminate();
    decoder.stdin.take();
    let _ = decoder.reader.join();
    let _ = decoder.stderr.join();
}

#[allow(clippy::too_many_arguments)]
fn spawn_reader(
    stdout: std::process::ChildStdout,
    width: u32,
    height: u32,
    slot: LatestFrameSlot,
    stop: Arc<AtomicBool>,
    current_generation: Arc<AtomicU64>,
    orientation: Arc<AtomicU8>,
    decoded_frames: Arc<AtomicU64>,
    generation: u64,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("voip-video-decode".into())
        .spawn(move || {
            let frame_len = (width as usize) * (height as usize) * 4;
            if frame_len == 0 {
                return;
            }
            let mut stdout = stdout;
            let mut buffer = vec![0u8; frame_len];
            loop {
                if stop.load(Ordering::Acquire)
                    || current_generation.load(Ordering::Acquire) != generation
                {
                    break;
                }
                let mut filled = 0usize;
                while filled < frame_len {
                    match stdout.read(&mut buffer[filled..]) {
                        Ok(0) => return,
                        Ok(read) => filled += read,
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => return,
                    }
                }
                if stop.load(Ordering::Acquire)
                    || current_generation.load(Ordering::Acquire) != generation
                {
                    break;
                }
                let rotation = orientation.load(Ordering::Acquire) & 3;
                let (out_width, out_height, rgba) = if rotation == 0 {
                    let finished = std::mem::replace(&mut buffer, vec![0u8; frame_len]);
                    (width, height, finished)
                } else {
                    rotate_rgba(&buffer, width, height, rotation)
                };
                if stop.load(Ordering::Acquire)
                    || current_generation.load(Ordering::Acquire) != generation
                {
                    break;
                }
                slot.publish(out_width, out_height, rgba);
                decoded_frames.fetch_add(1, Ordering::Release);
            }
        })
}

#[allow(clippy::too_many_arguments)]
fn start_decoder(
    width: u32,
    height: u32,
    slot: &LatestFrameSlot,
    stop: &Arc<AtomicBool>,
    current_generation: &Arc<AtomicU64>,
    orientation: &Arc<AtomicU8>,
    decoded_frames: &Arc<AtomicU64>,
    generation: u64,
    factory: &CommandFactory,
    guard: &ChildGuard,
) -> std::io::Result<StartedDecoder> {
    let mut command = factory();
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let stdin = child.stdin.take();
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(std::io::Error::other("decoder stdout unavailable"));
    };
    let stderr = child.stderr.take();
    let stderr_thread = spawn_stderr_drain(stderr)?;
    guard.install(child);
    let reader = match spawn_reader(
        stdout,
        width,
        height,
        slot.clone(),
        stop.clone(),
        current_generation.clone(),
        orientation.clone(),
        decoded_frames.clone(),
        generation,
    ) {
        Ok(reader) => reader,
        Err(error) => {
            guard.kill_blocking();
            let _ = stderr_thread.join();
            return Err(error);
        }
    };
    Ok(StartedDecoder {
        stdin,
        reader,
        stderr: stderr_thread,
    })
}

fn write_input(stdin: &mut Option<std::process::ChildStdin>, input: &DecodeInput) -> bool {
    match stdin.as_mut() {
        Some(stdin) => stdin
            .write_all(&input.data)
            .and_then(|()| stdin.write_all(&AUD_NAL))
            .and_then(|()| stdin.flush())
            .is_ok(),
        None => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn run_supervisor(
    width: u32,
    height: u32,
    slot: LatestFrameSlot,
    feed: AuQueue<DecodeInput>,
    requester: KeyframeRequesterSlot,
    stop: Arc<AtomicBool>,
    guard: ChildGuard,
    factory: CommandFactory,
    backoff: BackoffConfig,
    decoded_frames: Arc<AtomicU64>,
) {
    let current_generation = Arc::new(AtomicU64::new(0));
    let orientation = Arc::new(AtomicU8::new(0));
    let mut generation = 0u64;
    let mut started: Option<StartedDecoder> = None;
    let mut saw_sync = false;
    let mut health = SupervisorHealth::Healthy;
    let mut last_decoded_frames = 0u64;
    'outer: while !stop.load(Ordering::Acquire) {
        let Some(input) = feed.pop_blocking() else {
            break;
        };
        if stop.load(Ordering::Acquire) {
            break;
        }
        sync_decoded_progress(&decoded_frames, &mut last_decoded_frames, &mut health);
        let mut attempts = 0u32;
        loop {
            if stop.load(Ordering::Acquire) {
                break 'outer;
            }
            sync_decoded_progress(&decoded_frames, &mut last_decoded_frames, &mut health);
            if started.is_none() {
                if !can_spawn_now(health, Instant::now()) {
                    break;
                }
                generation = generation.wrapping_add(1).max(1);
                current_generation.store(generation, Ordering::Release);
                match start_decoder(
                    width,
                    height,
                    &slot,
                    &stop,
                    &current_generation,
                    &orientation,
                    &decoded_frames,
                    generation,
                    &factory,
                    &guard,
                ) {
                    Ok(decoder) => {
                        started = Some(decoder);
                        saw_sync = false;
                        request_keyframe(&requester);
                    }
                    Err(_) => {
                        request_keyframe(&requester);
                        health = step_health(
                            health,
                            HealthEvent::Crashed {
                                now: Instant::now(),
                            },
                            &backoff,
                        );
                        break;
                    }
                }
            }
            if guard.try_exited() {
                cleanup_decoder(&guard, &mut started);
                sync_decoded_progress(&decoded_frames, &mut last_decoded_frames, &mut health);
                request_keyframe(&requester);
                health = step_health(
                    health,
                    HealthEvent::Crashed {
                        now: Instant::now(),
                    },
                    &backoff,
                );
                attempts += 1;
                if attempts >= MAX_ATTEMPTS_PER_FRAME {
                    break;
                }
                continue;
            }
            if au_carries_parameter_or_idr(&input.data) {
                saw_sync = true;
            }
            orientation.store(input.orientation & 3, Ordering::Release);
            let written = started
                .as_mut()
                .is_some_and(|decoder| write_input(&mut decoder.stdin, &input));
            if written {
                if !saw_sync {
                    request_keyframe(&requester);
                }
                break;
            }
            cleanup_decoder(&guard, &mut started);
            sync_decoded_progress(&decoded_frames, &mut last_decoded_frames, &mut health);
            request_keyframe(&requester);
            health = step_health(
                health,
                HealthEvent::Crashed {
                    now: Instant::now(),
                },
                &backoff,
            );
            attempts += 1;
            if attempts >= MAX_ATTEMPTS_PER_FRAME {
                break;
            }
        }
    }
    cleanup_decoder(&guard, &mut started);
    feed.close();
}

pub struct DecoderSession {
    stop: Arc<AtomicBool>,
    guard: ChildGuard,
    feed: AuQueue<DecodeInput>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl DecoderSession {
    pub(crate) fn spawn_peer(
        width: u32,
        height: u32,
        slot: LatestFrameSlot,
        requester: KeyframeRequesterSlot,
    ) -> Result<(Self, Sender<VideoFrame>), VoipVideoError> {
        let requester_for_overflow = requester.clone();
        let requester_for_queue = requester.clone();
        let feed = AuQueue::new(
            PEER_QUEUE_CAPACITY,
            Some(Arc::new(move || {
                request_keyframe(&requester_for_queue);
            })),
        );
        let (sender, receiver) = whatsapp_rust::async_channel::bounded::<VideoFrame>(PEER_SINK_CAPACITY);
        let bridge_feed = feed.clone();
        let bridge_result = std::thread::Builder::new()
            .name("voip-video-peer-in".into())
            .spawn(move || {
                while let Ok(frame) = receiver.recv_blocking() {
                    let keyframe = au_has_idr(&frame.data);
                    bridge_feed.push(
                        DecodeInput {
                            data: frame.data,
                            orientation: frame.orientation,
                        },
                        keyframe,
                    );
                }
                bridge_feed.close();
            });
        if bridge_result.is_err() {
            return Err(VoipVideoError::new("Couldn't start video decoding."));
        }
        let session = Self::spawn(
            width,
            height,
            slot,
            feed,
            requester_for_overflow,
        )?;
        Ok((session, sender))
    }

    pub(crate) fn spawn_participant(
        width: u32,
        height: u32,
        slot: LatestFrameSlot,
        requester: KeyframeRequesterSlot,
    ) -> Result<(Self, AuQueue<DecodeInput>), VoipVideoError> {
        let requester_for_overflow = requester.clone();
        let feed = AuQueue::new(
            PEER_QUEUE_CAPACITY,
            Some(Arc::new(move || {
                request_keyframe(&requester_for_overflow);
            })),
        );
        let session = Self::spawn(width, height, slot, feed.clone(), requester)?;
        Ok((session, feed))
    }

    pub(crate) fn spawn_preview(
        width: u32,
        height: u32,
        slot: LatestFrameSlot,
        feed: AuQueue<DecodeInput>,
    ) -> Result<Self, VoipVideoError> {
        let requester: KeyframeRequesterSlot = Arc::new(Mutex::new(None));
        Self::spawn(width, height, slot, feed, requester)
    }

    #[cfg(test)]
    pub(crate) fn spawn_with_command(
        width: u32,
        height: u32,
        slot: LatestFrameSlot,
        feed: AuQueue<DecodeInput>,
        requester: KeyframeRequesterSlot,
        factory: CommandFactory,
    ) -> Result<Self, VoipVideoError> {
        Self::spawn_inner(
            width,
            height,
            slot,
            feed,
            requester,
            factory,
            BackoffConfig::default(),
        )
    }

    #[cfg(test)]
    pub(crate) fn spawn_with_command_and_backoff(
        width: u32,
        height: u32,
        slot: LatestFrameSlot,
        feed: AuQueue<DecodeInput>,
        requester: KeyframeRequesterSlot,
        factory: CommandFactory,
        backoff: BackoffConfig,
    ) -> Result<Self, VoipVideoError> {
        Self::spawn_inner(width, height, slot, feed, requester, factory, backoff)
    }

    fn spawn(
        width: u32,
        height: u32,
        slot: LatestFrameSlot,
        feed: AuQueue<DecodeInput>,
        requester: KeyframeRequesterSlot,
    ) -> Result<Self, VoipVideoError> {
        let factory: CommandFactory = Arc::new(move || {
            let mut command = Command::new("ffmpeg");
            command.args(decoder_args(width, height));
            command
        });
        Self::spawn_inner(
            width,
            height,
            slot,
            feed,
            requester,
            factory,
            BackoffConfig::default(),
        )
    }

    fn spawn_inner(
        width: u32,
        height: u32,
        slot: LatestFrameSlot,
        feed: AuQueue<DecodeInput>,
        requester: KeyframeRequesterSlot,
        factory: CommandFactory,
        backoff: BackoffConfig,
    ) -> Result<Self, VoipVideoError> {
        let stop = Arc::new(AtomicBool::new(false));
        let guard = ChildGuard::empty();
        let decoded_frames = Arc::new(AtomicU64::new(0));
        let stop_thread = stop.clone();
        let guard_thread = guard.clone();
        let feed_thread = feed.clone();
        let thread = std::thread::Builder::new()
            .name("voip-video-decode-ctl".into())
            .spawn(move || {
                run_supervisor(
                    width,
                    height,
                    slot,
                    feed_thread,
                    requester,
                    stop_thread,
                    guard_thread,
                    factory,
                    backoff,
                    decoded_frames,
                );
            })
            .map_err(|_| VoipVideoError::new("Couldn't start video decoding."))?;
        Ok(Self {
            stop,
            guard,
            feed,
            thread: Mutex::new(Some(thread)),
        })
    }

    pub fn stop(&self) {
        if self.stop.swap(true, Ordering::AcqRel) {
            return;
        }
        self.guard.terminate();
        self.feed.close();
        let _ = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

impl Drop for DecoderSession {
    fn drop(&mut self) {
        self.stop();
    }
}
