use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use whatsapp_rust::async_channel::{Receiver, Sender, TryRecvError};
use whatsapp_rust::voip::VideoFrame;

use super::annexb::{au_carries_parameter_or_idr, AUD_NAL};
use super::{spawn_stderr_drain, ChildGuard, LatestFrameSlot, VoipVideoError};

pub const PEER_VIDEO_WIDTH: u32 = 480;
pub const PEER_VIDEO_HEIGHT: u32 = 360;
pub const PREVIEW_VIDEO_WIDTH: u32 = 256;
pub const PREVIEW_VIDEO_HEIGHT: u32 = 192;

pub type KeyframeRequesterSlot = Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>;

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

struct DecodeInput {
    data: Vec<u8>,
    orientation: u8,
}

enum DecoderFeed {
    Peer(Receiver<VideoFrame>),
    Preview(Receiver<Vec<u8>>),
}

impl DecoderFeed {
    fn try_next(&self) -> Result<Option<DecodeInput>, ()> {
        match self {
            Self::Peer(receiver) => match receiver.try_recv() {
                Ok(frame) => Ok(Some(DecodeInput {
                    data: frame.data,
                    orientation: frame.orientation,
                })),
                Err(TryRecvError::Empty) => Ok(None),
                Err(TryRecvError::Closed) => Err(()),
            },
            Self::Preview(receiver) => match receiver.try_recv() {
                Ok(data) => Ok(Some(DecodeInput { data, orientation: 0 })),
                Err(TryRecvError::Empty) => Ok(None),
                Err(TryRecvError::Closed) => Err(()),
            },
        }
    }
}

struct StartedDecoder {
    guard: ChildGuard,
    stdin: Option<std::process::ChildStdin>,
    reader: JoinHandle<()>,
    stderr: JoinHandle<String>,
}

fn pause(stop: &AtomicBool, duration: Duration) {
    let deadline = std::time::Instant::now() + duration;
    while !stop.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(3));
    }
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

fn cleanup_decoder(started: &mut Option<StartedDecoder>) {
    let Some(mut decoder) = started.take() else {
        return;
    };
    decoder.stdin.take();
    decoder.guard.kill();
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
    generation: u64,
    mirror: bool,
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
                let (out_width, out_height, rgba) = if mirror {
                    (
                        width,
                        height,
                        flip_rgba_horizontal(&buffer, width, height),
                    )
                } else {
                    let rotation = orientation.load(Ordering::Acquire) & 3;
                    rotate_rgba(&buffer, width, height, rotation)
                };
                if stop.load(Ordering::Acquire)
                    || current_generation.load(Ordering::Acquire) != generation
                {
                    break;
                }
                slot.publish(out_width, out_height, rgba);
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
    generation: u64,
    mirror: bool,
) -> std::io::Result<StartedDecoder> {
    let mut command = Command::new("ffmpeg");
    command
        .args(decoder_args(width, height))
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
    let reader = match spawn_reader(
        stdout,
        width,
        height,
        slot.clone(),
        stop.clone(),
        current_generation.clone(),
        orientation.clone(),
        generation,
        mirror,
    ) {
        Ok(reader) => reader,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stderr_thread.join();
            return Err(error);
        }
    };
    Ok(StartedDecoder {
        guard: ChildGuard::new(child),
        stdin,
        reader,
        stderr: stderr_thread,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_supervisor(
    width: u32,
    height: u32,
    slot: LatestFrameSlot,
    feed: DecoderFeed,
    mirror: bool,
    requester: KeyframeRequesterSlot,
    stop: Arc<AtomicBool>,
) {
    let current_generation = Arc::new(AtomicU64::new(0));
    let orientation = Arc::new(AtomicU8::new(0));
    let mut generation = 0u64;
    let mut started: Option<StartedDecoder> = None;
    let mut saw_sync = false;
    while !stop.load(Ordering::Acquire) {
        if started.is_none() {
            generation = generation.wrapping_add(1).max(1);
            current_generation.store(generation, Ordering::Release);
            match start_decoder(
                width,
                height,
                &slot,
                &stop,
                &current_generation,
                &orientation,
                generation,
                mirror,
            ) {
                Ok(decoder) => {
                    started = Some(decoder);
                    saw_sync = false;
                    request_keyframe(&requester);
                }
                Err(_) => {
                    pause(&stop, Duration::from_millis(100));
                    continue;
                }
            }
        }
        if started
            .as_ref()
            .is_some_and(|decoder| decoder.guard.try_exited())
        {
            cleanup_decoder(&mut started);
            pause(&stop, Duration::from_millis(50));
            continue;
        }
        let input = match feed.try_next() {
            Ok(Some(input)) => input,
            Ok(None) => {
                pause(&stop, Duration::from_millis(3));
                continue;
            }
            Err(()) => break,
        };
        if au_carries_parameter_or_idr(&input.data) {
            saw_sync = true;
        }
        orientation.store(input.orientation & 3, Ordering::Release);
        let written = match started.as_mut().and_then(|decoder| decoder.stdin.as_mut()) {
            Some(stdin) => stdin
                .write_all(&input.data)
                .and_then(|()| stdin.write_all(&AUD_NAL))
                .and_then(|()| stdin.flush())
                .is_ok(),
            None => false,
        };
        if !written {
            cleanup_decoder(&mut started);
            pause(&stop, Duration::from_millis(20));
            continue;
        }
        if !saw_sync {
            request_keyframe(&requester);
        }
    }
    cleanup_decoder(&mut started);
}

pub struct DecoderSession {
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl DecoderSession {
    pub fn spawn_peer(
        width: u32,
        height: u32,
        slot: LatestFrameSlot,
        requester: KeyframeRequesterSlot,
    ) -> Result<(Self, Sender<VideoFrame>), VoipVideoError> {
        let (sender, receiver) = whatsapp_rust::async_channel::bounded::<VideoFrame>(8);
        let session = Self::spawn(
            width,
            height,
            slot,
            DecoderFeed::Peer(receiver),
            false,
            requester,
        )?;
        Ok((session, sender))
    }

    pub fn spawn_preview(
        width: u32,
        height: u32,
        slot: LatestFrameSlot,
        receiver: Receiver<Vec<u8>>,
    ) -> Result<Self, VoipVideoError> {
        let requester: KeyframeRequesterSlot = Arc::new(Mutex::new(None));
        Self::spawn(
            width,
            height,
            slot,
            DecoderFeed::Preview(receiver),
            false,
            requester,
        )
    }

    fn spawn(
        width: u32,
        height: u32,
        slot: LatestFrameSlot,
        feed: DecoderFeed,
        mirror: bool,
        requester: KeyframeRequesterSlot,
    ) -> Result<Self, VoipVideoError> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let thread = std::thread::Builder::new()
            .name("voip-video-decode-ctl".into())
            .spawn(move || {
                run_supervisor(width, height, slot, feed, mirror, requester, stop_thread);
            })
            .map_err(|_| VoipVideoError::new("Couldn't start video decoding."))?;
        Ok(Self {
            stop,
            thread: Mutex::new(Some(thread)),
        })
    }

    pub fn stop(&self) {
        if self.stop.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(thread) = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = thread.join();
        }
    }
}

impl Drop for DecoderSession {
    fn drop(&mut self) {
        self.stop();
    }
}
