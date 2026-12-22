use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use super::core::cache::save_temp_attachment;
use super::voip_video::{
    ChildGuard, LatestFrameSlot, camera_path_exists, default_camera, spawn_stderr_drain,
};

pub const PHOTO_WIDTH: u32 = 960;
pub const PHOTO_HEIGHT: u32 = 720;
pub const PHOTO_FPS: u32 = 10;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct PhotoCameraError(String);

impl PhotoCameraError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhotoSource {
    Camera(PathBuf),
    Lavfi { filter: String },
}

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
}

pub fn photo_source_for_choice(choice: Option<String>) -> Result<PhotoSource, PhotoCameraError> {
    if !ffmpeg_available() {
        return Err(PhotoCameraError::new(
            "Taking photos needs ffmpeg installed.",
        ));
    }
    match choice {
        Some(path) if camera_path_exists(&path) => Ok(PhotoSource::Camera(PathBuf::from(path))),
        Some(_) => Err(PhotoCameraError::new("No camera was found.")),
        None => default_camera()
            .map(|camera| PhotoSource::Camera(PathBuf::from(camera.path)))
            .ok_or_else(|| PhotoCameraError::new("No camera was found.")),
    }
}

pub fn photo_capture_args(source: &PhotoSource) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-nostdin".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
    ];
    match source {
        PhotoSource::Camera(path) => {
            args.extend(["-f", "v4l2", "-framerate", "15", "-video_size", "640x480"].map(String::from));
            args.push("-i".into());
            args.push(path.to_string_lossy().into_owned());
        }
        PhotoSource::Lavfi { filter } => {
            args.extend(["-f", "lavfi", "-i"].map(String::from));
            args.push(filter.clone());
        }
    }
    args.extend(
        [
            "-an",
            "-vf",
            "fps=10,scale=960:720:force_original_aspect_ratio=decrease,pad=960:720:(ow-iw)/2:(oh-ih)/2,format=rgba",
            "-pix_fmt",
            "rgba",
            "-f",
            "rawvideo",
            "pipe:1",
        ]
        .map(String::from),
    );
    args
}

fn spawn_error(error: std::io::Error) -> PhotoCameraError {
    if error.kind() == std::io::ErrorKind::NotFound {
        PhotoCameraError::new("Taking photos needs ffmpeg installed.")
    } else {
        PhotoCameraError::new("Couldn't start the camera.")
    }
}

fn startup_error(stderr: &str) -> PhotoCameraError {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("cannot open video device")
        || lower.contains("no such device")
        || lower.contains("permission denied")
        || lower.contains("device or resource busy")
        || lower.contains("input/output error")
    {
        PhotoCameraError::new("Couldn't open the camera. It may be in use by another app.")
    } else {
        PhotoCameraError::new("Couldn't start the camera.")
    }
}

struct Shared {
    stopped: AtomicBool,
    error: Mutex<Option<PhotoCameraError>>,
}

fn spawn_reader(
    mut stdout: ChildStdout,
    slot: LatestFrameSlot,
    guard: ChildGuard,
    stderr: JoinHandle<String>,
    shared: Arc<Shared>,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("photo-camera".into())
        .spawn(move || {
            let frame_len = (PHOTO_WIDTH as usize) * (PHOTO_HEIGHT as usize) * 4;
            let mut buffer = vec![0u8; frame_len];
            loop {
                if shared.stopped.load(Ordering::Acquire) {
                    return;
                }
                let mut filled = 0usize;
                while filled < frame_len {
                    match stdout.read(&mut buffer[filled..]) {
                        Ok(0) => {
                            if shared.stopped.load(Ordering::Acquire) {
                                return;
                            }
                            guard.terminate();
                            let text = stderr.join().unwrap_or_default();
                            *shared.error.lock().unwrap_or_else(PoisonError::into_inner) =
                                Some(startup_error(&text));
                            return;
                        }
                        Ok(read) => filled += read,
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => {
                            if !shared.stopped.load(Ordering::Acquire) {
                                *shared.error.lock().unwrap_or_else(PoisonError::into_inner) =
                                    Some(PhotoCameraError::new("Couldn't read from the camera."));
                            }
                            return;
                        }
                    }
                }
                if shared.stopped.load(Ordering::Acquire) {
                    return;
                }
                slot.publish(PHOTO_WIDTH, PHOTO_HEIGHT, buffer.clone());
            }
        })
}

pub struct PhotoCamera {
    guard: ChildGuard,
    reader: Mutex<Option<JoinHandle<()>>>,
    slot: LatestFrameSlot,
    shared: Arc<Shared>,
}

impl PhotoCamera {
    pub fn open(source: PhotoSource, slot: LatestFrameSlot) -> Result<Self, PhotoCameraError> {
        let args = photo_capture_args(&source);
        let mut child = Command::new("ffmpeg")
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(spawn_error)?;
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(PhotoCameraError::new("Couldn't start the camera."));
        };
        let stderr = spawn_stderr_drain(child.stderr.take())
            .map_err(|_| PhotoCameraError::new("Couldn't start the camera."))?;
        let guard = ChildGuard::empty();
        guard.install(child);
        let shared = Arc::new(Shared {
            stopped: AtomicBool::new(false),
            error: Mutex::new(None),
        });
        let reader = match spawn_reader(stdout, slot.clone(), guard.clone(), stderr, shared.clone())
        {
            Ok(reader) => reader,
            Err(_) => {
                guard.terminate();
                return Err(PhotoCameraError::new("Couldn't start the camera."));
            }
        };
        Ok(Self {
            guard,
            reader: Mutex::new(Some(reader)),
            slot,
            shared,
        })
    }

    pub fn latest(&self) -> Option<Arc<super::voip_video::VideoRgbaFrame>> {
        self.slot.latest()
    }

    pub fn seq(&self) -> u64 {
        self.slot.seq()
    }

    pub fn error(&self) -> Option<PhotoCameraError> {
        self.shared
            .error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn capture_png(&self, cache_dir: &Path) -> Result<PathBuf, PhotoCameraError> {
        if let Some(error) = self.error() {
            return Err(error);
        }
        let frame = self
            .latest()
            .ok_or_else(|| PhotoCameraError::new("The camera hasn't produced a photo yet."))?;
        let rgba = image::RgbaImage::from_raw(frame.width, frame.height, frame.rgba.clone())
            .ok_or_else(|| PhotoCameraError::new("Couldn't read the photo."))?;
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(rgba)
            .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .map_err(|_| PhotoCameraError::new("Couldn't save the photo."))?;
        save_temp_attachment(cache_dir, &bytes, "png")
            .map_err(|error| PhotoCameraError::new(format!("Couldn't save the photo: {error}")))
    }

    pub fn stop(&self) {
        if self.shared.stopped.swap(true, Ordering::AcqRel) {
            return;
        }
        self.guard.terminate();
        let reader = self
            .reader
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(reader) = reader {
            let _ = reader.join();
        }
        self.slot.clear();
    }
}

impl Drop for PhotoCamera {
    fn drop(&mut self) {
        self.stop();
    }
}
