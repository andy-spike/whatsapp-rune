use std::io::Read;
use std::path::PathBuf;
use std::process::{ChildStderr, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender as StdSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use whatsapp_rust::async_channel::Sender;

use super::annexb::{AuSplitter, au_has_idr};
use super::{AuQueue, ChildGuard, DecodeInput, VoipVideoError, spawn_stderr_drain};

pub const ENCODE_WIDTH: u32 = 640;
pub const ENCODE_HEIGHT: u32 = 480;
pub const ENCODE_FPS: u32 = 15;
pub const ENCODER_STARTUP_LIMIT: Duration = Duration::from_secs(5);
pub const ENCODER_STALL_LIMIT: Duration = Duration::from_secs(5);
const CAMERA_RETRY_WINDOW: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EncoderSource {
    Camera(PathBuf),
    Lavfi { filter: String, frames: Option<u32> },
}

pub fn encoder_args(source: &EncoderSource) -> Vec<String> {
    encoder_args_with(source, true)
}

pub(crate) fn encoder_args_with(source: &EncoderSource, constrained_camera: bool) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-nostdin".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
    ];
    match source {
        EncoderSource::Camera(path) => {
            args.extend(["-f", "v4l2"].map(String::from));
            if constrained_camera {
                args.extend(["-framerate", "15", "-video_size", "640x480"].map(String::from));
            }
            args.push("-i".into());
            args.push(path.to_string_lossy().into_owned());
        }
        EncoderSource::Lavfi { filter, frames } => {
            args.extend(["-f", "lavfi", "-i"].map(String::from));
            args.push(filter.clone());
            if let Some(frames) = frames {
                args.push("-frames:v".into());
                args.push(frames.to_string());
            }
        }
    }
    args.extend(x264_encode_args(
        "fps=15,scale=640:480:force_original_aspect_ratio=decrease,pad=640:480:(ow-iw)/2:(oh-ih)/2,format=yuv420p",
        800,
        900,
        1600,
    ));
    args
}

fn x264_encode_args(
    filter: &str,
    bitrate_kbps: u32,
    maxrate_kbps: u32,
    bufsize_kbps: u32,
) -> Vec<String> {
    [
        "-an",
        "-vf",
        filter,
        "-c:v",
        "libx264",
        "-profile:v",
        "baseline",
        "-level",
        "3.1",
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
        "-b:v",
        &format!("{bitrate_kbps}k"),
        "-maxrate",
        &format!("{maxrate_kbps}k"),
        "-bufsize",
        &format!("{bufsize_kbps}k"),
        "-x264-params",
        "repeat-headers=1:aud=1:annexb=1:scenecut=0",
        "-f",
        "h264",
        "pipe:1",
    ]
    .map(String::from)
    .to_vec()
}

pub fn screen_encoder_args() -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-nostdin".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-f".into(),
        "rawvideo".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-s".into(),
        "1280x720".into(),
        "-r".into(),
        "15".into(),
        "-i".into(),
        "pipe:0".into(),
    ];
    args.extend(x264_encode_args("format=yuv420p", 1200, 1350, 2400));
    args
}

pub(crate) fn ffmpeg_has_libx264() -> bool {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    output.is_ok_and(|output| {
        output.status.success()
            && String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|line| line.split_whitespace().any(|word| word == "libx264"))
    })
}

fn startup_error(stderr: &str) -> VoipVideoError {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("libx264") || lower.contains("unknown encoder") {
        return VoipVideoError::new("Video calling needs ffmpeg with libx264.");
    }
    if lower.contains("cannot open video device")
        || lower.contains("no such device")
        || lower.contains("permission denied")
        || lower.contains("device or resource busy")
        || lower.contains("input/output error")
    {
        return VoipVideoError::new("Couldn't open the camera. It may be in use by another app.");
    }
    VoipVideoError::new("Couldn't start video capture.")
}

fn spawn_error(error: std::io::Error) -> VoipVideoError {
    if error.kind() == std::io::ErrorKind::NotFound {
        VoipVideoError::new("Video calling needs ffmpeg installed.")
    } else {
        VoipVideoError::new("Couldn't start video capture.")
    }
}

enum EncoderSignal {
    Stop,
    Au,
    Eof,
}

struct EncoderProcess {
    stdout: ChildStdout,
    stderr: Option<ChildStderr>,
}

fn spawn_process(args: &[String], guard: &ChildGuard) -> Result<EncoderProcess, VoipVideoError> {
    let mut child = Command::new("ffmpeg")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(spawn_error)?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(VoipVideoError::new("Couldn't start video capture."));
    };
    let stderr = child.stderr.take();
    guard.install(child);
    Ok(EncoderProcess { stdout, stderr })
}

fn send_notice(notices: &Option<Sender<VoipVideoError>>, message: String) {
    if let Some(sender) = notices {
        let _ = sender.force_send(VoipVideoError::new(message));
    }
}

fn spawn_reader(
    stdout: ChildStdout,
    outbound: AuQueue<Vec<u8>>,
    preview: AuQueue<DecodeInput>,
    stop: Arc<AtomicBool>,
    wake: StdSender<EncoderSignal>,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("voip-video-encode".into())
        .spawn(move || {
            let mut stdout = stdout;
            let mut splitter = AuSplitter::new();
            let mut buffer = [0u8; 8192];
            loop {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let read = match stdout.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                let mut produced = false;
                for au in splitter.push(&buffer[..read]) {
                    let keyframe = au_has_idr(&au);
                    outbound.push(au.clone(), keyframe);
                    preview.push(
                        DecodeInput {
                            data: au,
                            orientation: 0,
                        },
                        keyframe,
                    );
                    produced = true;
                }
                if produced && wake.send(EncoderSignal::Au).is_err() {
                    break;
                }
            }
            if !stop.load(Ordering::Acquire) {
                for au in splitter.flush() {
                    let keyframe = au_has_idr(&au);
                    outbound.push(au.clone(), keyframe);
                    preview.push(
                        DecodeInput {
                            data: au,
                            orientation: 0,
                        },
                        keyframe,
                    );
                }
            }
            let _ = wake.send(EncoderSignal::Eof);
        })
}

struct RunningAttempt {
    reader: JoinHandle<()>,
    stderr: JoinHandle<String>,
}

fn finish_attempt(
    guard: &ChildGuard,
    reader: JoinHandle<()>,
    stderr: JoinHandle<String>,
) -> String {
    guard.kill_blocking();
    let _ = reader.join();
    stderr.join().unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn run_encoder(
    source: EncoderSource,
    outbound: AuQueue<Vec<u8>>,
    preview: AuQueue<DecodeInput>,
    notices: Option<Sender<VoipVideoError>>,
    stop: Arc<AtomicBool>,
    guard: ChildGuard,
    wake_rx: mpsc::Receiver<EncoderSignal>,
    wake_tx: StdSender<EncoderSignal>,
) {
    let is_camera = matches!(source, EncoderSource::Camera(_));
    let mut constrained = is_camera;
    let mut retried = false;
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        while wake_rx.try_recv().is_ok() {}
        let attempt_started = Instant::now();
        let args = encoder_args_with(&source, constrained);
        let process = match spawn_process(&args, &guard) {
            Ok(process) => process,
            Err(error) => {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                if is_camera && !retried {
                    retried = true;
                    constrained = false;
                    continue;
                }
                send_notice(&notices, error.message().to_owned());
                break;
            }
        };
        if stop.load(Ordering::SeqCst) {
            guard.kill_blocking();
            break;
        }
        let stderr_thread = match spawn_stderr_drain(process.stderr) {
            Ok(handle) => handle,
            Err(_) => {
                guard.kill_blocking();
                send_notice(&notices, "Couldn't start video capture.".into());
                break;
            }
        };
        let reader = match spawn_reader(
            process.stdout,
            outbound.clone(),
            preview.clone(),
            stop.clone(),
            wake_tx.clone(),
        ) {
            Ok(reader) => reader,
            Err(_) => {
                guard.kill_blocking();
                let _ = stderr_thread.join();
                send_notice(&notices, "Couldn't start video capture.".into());
                break;
            }
        };
        let mut attempt = Some(RunningAttempt {
            reader,
            stderr: stderr_thread,
        });
        let mut first_au = false;
        let mut last_progress = Instant::now();
        let mut retry_attempt = false;
        let mut failure: Option<String> = None;
        loop {
            if stop.load(Ordering::Acquire) {
                break;
            }
            let now = Instant::now();
            let deadline = if first_au {
                last_progress + ENCODER_STALL_LIMIT
            } else {
                attempt_started + ENCODER_STARTUP_LIMIT
            };
            let wait = deadline.saturating_duration_since(now);
            match wake_rx.recv_timeout(wait) {
                Ok(EncoderSignal::Stop) => break,
                Ok(EncoderSignal::Au) => {
                    if !first_au {
                        first_au = true;
                    }
                    last_progress = Instant::now();
                }
                Ok(EncoderSignal::Eof) => {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    let attempt = attempt.take();
                    let text = match attempt {
                        Some(attempt) => finish_attempt(&guard, attempt.reader, attempt.stderr),
                        None => String::new(),
                    };
                    if is_camera {
                        if !first_au
                            && !retried
                            && attempt_started.elapsed() < CAMERA_RETRY_WINDOW
                        {
                            retried = true;
                            constrained = false;
                            retry_attempt = true;
                        } else if first_au {
                            failure = Some("The camera stopped working.".to_owned());
                        } else {
                            failure = Some(startup_error(&text).message().to_owned());
                        }
                    }
                    break;
                }
                Err(RecvTimeoutError::Timeout) => {
                    let attempt = attempt.take();
                    let text = match attempt {
                        Some(attempt) => finish_attempt(&guard, attempt.reader, attempt.stderr),
                        None => String::new(),
                    };
                    if is_camera {
                        if !first_au
                            && !retried
                            && attempt_started.elapsed() < CAMERA_RETRY_WINDOW
                        {
                            retried = true;
                            constrained = false;
                            retry_attempt = true;
                        } else if first_au {
                            failure = Some("The camera stopped responding.".to_owned());
                        } else {
                            failure = Some(startup_error(&text).message().to_owned());
                        }
                    } else if first_au {
                        failure = Some("Video capture stopped.".to_owned());
                    }
                    break;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    let attempt = attempt.take();
                    if let Some(attempt) = attempt {
                        finish_attempt(&guard, attempt.reader, attempt.stderr);
                    }
                    break;
                }
            }
        }
        if stop.load(Ordering::Acquire) {
            if let Some(attempt) = attempt.take() {
                let _ = finish_attempt(&guard, attempt.reader, attempt.stderr);
            }
            break;
        }
        if retry_attempt {
            while wake_rx.try_recv().is_ok() {}
            continue;
        }
        if let Some(message) = failure {
            send_notice(&notices, message);
        }
        if let Some(attempt) = attempt.take() {
            let _ = finish_attempt(&guard, attempt.reader, attempt.stderr);
        }
        break;
    }
    guard.kill_blocking();
    outbound.close();
    preview.close();
}

pub struct EncoderSession {
    stop: Arc<AtomicBool>,
    guard: ChildGuard,
    wake: Mutex<StdSender<EncoderSignal>>,
    outbound: AuQueue<Vec<u8>>,
    preview: AuQueue<DecodeInput>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl EncoderSession {
    pub(crate) fn spawn(
        source: EncoderSource,
        outbound: AuQueue<Vec<u8>>,
        preview: AuQueue<DecodeInput>,
        notices: Option<Sender<VoipVideoError>>,
    ) -> Result<Self, VoipVideoError> {
        let stop = Arc::new(AtomicBool::new(false));
        let guard = ChildGuard::empty();
        let (wake_tx, wake_rx) = mpsc::channel();
        let stop_thread = stop.clone();
        let guard_thread = guard.clone();
        let wake_reader = wake_tx.clone();
        let outbound_thread = outbound.clone();
        let preview_thread = preview.clone();
        let thread = std::thread::Builder::new()
            .name("voip-video-encoder".into())
            .spawn(move || {
                run_encoder(
                    source,
                    outbound_thread,
                    preview_thread,
                    notices,
                    stop_thread,
                    guard_thread,
                    wake_rx,
                    wake_reader,
                );
            })
            .map_err(|_| VoipVideoError::new("Couldn't start video capture."))?;
        Ok(Self {
            stop,
            guard,
            wake: Mutex::new(wake_tx),
            outbound,
            preview,
            thread: Mutex::new(Some(thread)),
        })
    }

    #[cfg(test)]
    pub(crate) fn child_pid(&self) -> Option<u32> {
        self.guard.pid()
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.outbound.close();
        self.preview.close();
        if let Ok(wake) = self.wake.lock() {
            let _ = wake.send(EncoderSignal::Stop);
        }
        self.guard.kill_blocking();
        let mut slot = self.thread.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(thread) = slot.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for EncoderSession {
    fn drop(&mut self) {
        self.stop();
    }
}
