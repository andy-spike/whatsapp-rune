use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::video_decode::{compact_stderr, set_private};

const FFMPEG_MIN_TIMEOUT_SECS: u64 = 60;
const STRIP_MAX_TIMEOUT_SECS: u64 = 600;
const GIF_MAX_TIMEOUT_SECS: u64 = 300;
const BYTES_PER_EXTRA_SEC: u64 = 1024 * 1024;
const CHILD_POLL_INTERVAL: Duration = Duration::from_millis(25);
const STDERR_CAPTURE_LIMIT: usize = 4096;

pub const FFMPEG_MISSING_FOR_VIDEOS: &str = "ffmpeg is required to send videos";
pub const FFMPEG_MISSING_FOR_GIFS: &str = "ffmpeg is required to send animated GIFs";
const GENERIC_VIDEO_PREP_ERROR: &str = "Couldn't prepare the video for sending.";

struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or_else(|| Path::new(""))
    }

    fn disarm(mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

fn strip_container_extension(src: &Path, dst: &Path) -> &'static str {
    const ALLOWED: &[&str] = &["mp4", "mov", "m4v", "3gp", "webm", "mkv"];
    for candidate in [dst, src] {
        if let Some(ext) = candidate.extension().and_then(|e| e.to_str()) {
            let lower = ext.to_ascii_lowercase();
            if let Some(&allowed) = ALLOWED.iter().find(|&&item| item == lower) {
                return allowed;
            }
        }
    }
    "mp4"
}

fn scaled_timeout_for_file(src: &Path, max_secs: u64) -> Duration {
    let size_bytes = fs::metadata(src).map_or(0, |meta| meta.len());
    let timeout_secs = FFMPEG_MIN_TIMEOUT_SECS
        .saturating_add(size_bytes / BYTES_PER_EXTRA_SEC)
        .clamp(FFMPEG_MIN_TIMEOUT_SECS, max_secs);
    Duration::from_secs(timeout_secs)
}

fn create_private_temp_file(
    parent: &Path,
    prefix: &str,
    ext: &str,
) -> std::result::Result<TempFileGuard, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    for _ in 0..16 {
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("{prefix}-{}-{seq}.{ext}", std::process::id()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        match options.open(&path) {
            Ok(_) => return Ok(TempFileGuard::new(path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("could not create temporary file: {error}")),
        }
    }
    Err("could not allocate temporary file".to_owned())
}

fn wait_child_with_timeout(
    mut child: Child,
    timeout: Duration,
    timeout_message: &str,
) -> std::result::Result<(ExitStatus, Vec<u8>), String> {
    let mut stderr_pipe = child.stderr.take();
    let stderr_thread = std::thread::spawn(move || {
        let mut captured = Vec::new();
        if let Some(pipe) = stderr_pipe.as_mut() {
            let mut buf = [0u8; 1024];
            loop {
                match pipe.read(&mut buf) {
                    Ok(0) => break,
                    Ok(read) if captured.len() < STDERR_CAPTURE_LIMIT => {
                        let take = read.min(STDERR_CAPTURE_LIMIT - captured.len());
                        captured.extend_from_slice(&buf[..take]);
                    }
                    Ok(_) => {}
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        }
        captured
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stderr_thread.join();
                return Err(timeout_message.to_owned());
            }
            Ok(None) => std::thread::sleep(CHILD_POLL_INTERVAL),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stderr_thread.join();
                return Err(format!("could not wait for ffmpeg: {error}"));
            }
        }
    };
    Ok((status, stderr_thread.join().unwrap_or_default()))
}

pub fn video_prep_user_error(raw: &str) -> String {
    if raw.contains(FFMPEG_MISSING_FOR_GIFS) {
        return FFMPEG_MISSING_FOR_GIFS.to_owned();
    }
    let lower = raw.to_ascii_lowercase();
    if raw.contains(FFMPEG_MISSING_FOR_VIDEOS)
        || (lower.contains("ffmpeg")
            && (lower.contains("not found")
                || lower.contains("required")
                || lower.contains("no such file")))
    {
        return FFMPEG_MISSING_FOR_VIDEOS.to_owned();
    }
    GENERIC_VIDEO_PREP_ERROR.to_owned()
}

pub fn strip_video_metadata(src: &Path, dst: &Path) -> std::result::Result<(), String> {
    let input = fs::canonicalize(src)
        .map_err(|error| format!("could not access video file: {error}"))?;
    if !input.is_file() {
        return Err("video source is not a regular file".to_owned());
    }
    if dst.file_name().is_none() {
        return Err("invalid destination video path".to_owned());
    }
    let parent = dst
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    crate::domain::platform_fs::create_private_dir(parent)
        .map_err(|error| format!("could not create destination directory: {error}"))?;
    let ext = strip_container_extension(&input, dst);
    let temp = create_private_temp_file(parent, ".strip", ext)?;
    let timeout = scaled_timeout_for_file(&input, STRIP_MAX_TIMEOUT_SECS);
    let mut command = Command::new("ffmpeg");
    command
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(&input)
        .args([
            "-map",
            "0:v?",
            "-map",
            "0:a?",
            "-c",
            "copy",
            "-map_metadata",
            "-1",
            "-map_metadata:s:v",
            "-1",
            "-map_metadata:s:a",
            "-1",
            "-map_chapters",
            "-1",
            "-fflags",
            "+bitexact",
        ]);
    if !matches!(ext, "webm" | "mkv") {
        command.args(["-movflags", "+faststart"]);
    }
    command
        .arg("-y")
        .arg(temp.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let child = command.spawn().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            FFMPEG_MISSING_FOR_VIDEOS.to_owned()
        } else {
            format!("could not run ffmpeg: {error}")
        }
    })?;
    let (status, stderr) =
        wait_child_with_timeout(child, timeout, "ffmpeg timed out stripping video metadata")?;
    let valid =
        status.success() && fs::metadata(temp.path()).is_ok_and(|m| m.is_file() && m.len() > 0);
    if !valid {
        let reason = compact_stderr(&stderr);
        return Err(if reason.is_empty() {
            "could not strip video metadata".to_owned()
        } else {
            format!("could not strip video metadata: {reason}")
        });
    }
    set_private(temp.path());
    fs::rename(temp.path(), dst)
        .map_err(|error| format!("could not finalize stripped video: {error}"))?;
    temp.disarm();
    Ok(())
}

pub fn transcode_gif_to_mp4(src: &Path, dst: &Path) -> std::result::Result<(), String> {
    let input =
        fs::canonicalize(src).map_err(|error| format!("could not access GIF file: {error}"))?;
    if !input.is_file() {
        return Err("GIF source is not a regular file".to_owned());
    }
    if dst.file_name().is_none() {
        return Err("invalid destination video path".to_owned());
    }
    let parent = dst
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    crate::domain::platform_fs::create_private_dir(parent)
        .map_err(|error| format!("could not create destination directory: {error}"))?;
    let temp = create_private_temp_file(parent, ".gif-transcode", "mp4")?;
    let timeout = scaled_timeout_for_file(&input, GIF_MAX_TIMEOUT_SECS);
    let mut command = Command::new("ffmpeg");
    command
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(&input)
        .args([
            "-movflags",
            "+faststart",
            "-pix_fmt",
            "yuv420p",
            "-vf",
            "scale=trunc(iw/2)*2:trunc(ih/2)*2",
            "-c:v",
            "libx264",
            "-an",
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-fflags",
            "+bitexact",
            "-y",
        ])
        .arg(temp.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let child = command.spawn().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            FFMPEG_MISSING_FOR_GIFS.to_owned()
        } else {
            format!("could not run ffmpeg: {error}")
        }
    })?;
    let (status, stderr) =
        wait_child_with_timeout(child, timeout, "ffmpeg timed out transcoding animated GIF")?;
    let valid =
        status.success() && fs::metadata(temp.path()).is_ok_and(|m| m.is_file() && m.len() > 0);
    if !valid {
        let reason = compact_stderr(&stderr);
        return Err(if reason.is_empty() {
            "could not transcode animated GIF".to_owned()
        } else {
            format!("could not transcode animated GIF: {reason}")
        });
    }
    set_private(temp.path());
    fs::rename(temp.path(), dst)
        .map_err(|error| format!("could not finalize transcoded GIF: {error}"))?;
    temp.disarm();
    Ok(())
}
