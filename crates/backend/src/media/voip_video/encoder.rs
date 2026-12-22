use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use whatsapp_rust::async_channel::Sender;

use super::annexb::AuSplitter;
use super::{spawn_stderr_drain, ChildGuard, VoipVideoError};

pub const ENCODE_WIDTH: u32 = 640;
pub const ENCODE_HEIGHT: u32 = 480;
pub const ENCODE_FPS: u32 = 15;
const STARTUP_PROBE: Duration = Duration::from_millis(150);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EncoderSource {
    Camera(PathBuf),
    Lavfi { filter: String, frames: Option<u32> },
}

pub fn encoder_args(source: &EncoderSource) -> Vec<String> {
    let mut args: Vec<String> = vec!["-nostdin".into(), "-hide_banner".into(), "-loglevel".into(), "error".into()];
    match source {
        EncoderSource::Camera(path) => {
            args.extend(
                [
                    "-f",
                    "v4l2",
                    "-framerate",
                    "15",
                    "-video_size",
                    "640x480",
                    "-i",
                ]
                .map(String::from),
            );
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
    args.extend(
        [
            "-an",
            "-vf",
            "scale=640:480:force_original_aspect_ratio=decrease,pad=640:480:(ow-iw)/2:(oh-ih)/2,format=yuv420p",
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
            "800k",
            "-maxrate",
            "900k",
            "-bufsize",
            "1600k",
            "-x264-params",
            "repeat-headers=1:aud=1:annexb=1:scenecut=0",
            "-f",
            "h264",
            "pipe:1",
        ]
        .map(String::from),
    );
    args
}

fn send_latest(sender: &Sender<Vec<u8>>, data: &[u8]) {
    if sender.is_closed() {
        return;
    }
    let _ = sender.force_send(data.to_vec());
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

pub struct EncoderSession {
    process: ChildGuard,
    stop: Arc<AtomicBool>,
    reader: Mutex<Option<JoinHandle<()>>>,
    stderr: Mutex<Option<JoinHandle<String>>>,
}

impl EncoderSession {
    pub fn spawn(
        source: EncoderSource,
        outbound: Sender<Vec<u8>>,
        preview: Sender<Vec<u8>>,
    ) -> Result<Self, VoipVideoError> {
        let mut command = Command::new("ffmpeg");
        command
            .args(encoder_args(&source))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(spawn_error)?;
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(VoipVideoError::new("Couldn't start video capture."));
        };
        let stderr = child.stderr.take();
        let stderr_thread = match spawn_stderr_drain(stderr) {
            Ok(handle) => handle,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(VoipVideoError::new("Couldn't start video capture."));
            }
        };
        let process = ChildGuard::new(child);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_reader = stop.clone();
        let reader_result = std::thread::Builder::new()
            .name("voip-video-encode".into())
            .spawn(move || {
                let mut stdout = stdout;
                let mut splitter = AuSplitter::new();
                let mut buffer = [0u8; 8192];
                loop {
                    if stop_reader.load(Ordering::Acquire) {
                        break;
                    }
                    let read = match stdout.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(read) => read,
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    for au in splitter.push(&buffer[..read]) {
                        send_latest(&outbound, &au);
                        send_latest(&preview, &au);
                    }
                    if outbound.is_closed() && preview.is_closed() {
                        break;
                    }
                }
            });
        let reader = match reader_result {
            Ok(handle) => handle,
            Err(_) => {
                process.kill();
                if let Ok(text) = stderr_thread.join() {
                    tracing::warn!(error = %text, "video encoder failed");
                }
                return Err(VoipVideoError::new("Couldn't start video capture."));
            }
        };
        let session = Self {
            process,
            stop,
            reader: Mutex::new(Some(reader)),
            stderr: Mutex::new(Some(stderr_thread)),
        };
        if matches!(source, EncoderSource::Camera(_)) {
            std::thread::sleep(STARTUP_PROBE);
            if session.process.try_exited() {
                let text = session.take_stderr_text();
                tracing::warn!(error = %text, "video encoder failed to start");
                drop(session);
                return Err(startup_error(&text));
            }
        }
        Ok(session)
    }

    fn take_stderr_text(&self) -> String {
        self.stderr
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default()
    }

    pub fn stop(&self) {
        if self.stop.swap(true, Ordering::AcqRel) {
            return;
        }
        self.process.kill();
        if let Some(reader) = self
            .reader
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = reader.join();
        }
        let _ = self.take_stderr_text();
    }
}

impl Drop for EncoderSession {
    fn drop(&mut self) {
        self.stop();
    }
}
