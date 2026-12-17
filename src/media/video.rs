use std::cell::RefCell;
use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::UNIX_EPOCH;

use image::AnimationDecoder;
use image::codecs::gif::GifDecoder;
use image::imageops::FilterType;
use rune::{Image, ImageCache, Waker};
use sha2::{Digest, Sha256};

use super::cache::unique_path;
use super::{MediaError, Result};
use crate::domain::{ChatId, MessageId};

pub const GIF_MAX_DIM: u32 = 480;
pub const GIF_MAX_FRAMES: usize = 160;
pub const GIF_MIN_DELAY_MS: f64 = 20.0;
pub const GIF_MAX_DELAY_MS: f64 = 2000.0;
pub const GIF_DEFAULT_DELAY_MS: f64 = 100.0;
pub const VIDEO_PREVIEW_MAX_DIM: u32 = 480;
pub const VIDEO_PREVIEW_FPS: u32 = 12;
pub const VIDEO_PREVIEW_MAX_FPS: u32 = 15;
pub const VIDEO_PREVIEW_MAX_SECS: f64 = 20.0;
pub const VIDEO_PREVIEW_MAX_FRAMES: usize = 240;
pub const VIDEO_POSTER_DIR: &str = "video-posters";

#[derive(Clone, Debug, PartialEq)]
pub struct DecodedFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub delay_secs: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecodedAnimation {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<DecodedFrame>,
    pub total_duration_secs: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoProbeInfo {
    pub width: u32,
    pub height: u32,
    pub duration_secs: f64,
    pub has_audio: bool,
}

#[derive(Debug)]
pub struct DecodedVideo {
    pub width: u32,
    pub height: u32,
    pub frames: Vec<DecodedFrame>,
    pub duration_secs: f64,
    pub fps: u32,
    pub has_audio: bool,
    pub audio_path: Option<PathBuf>,
}

impl DecodedVideo {
    pub fn take_audio_path(&mut self) -> Option<PathBuf> {
        self.audio_path.take()
    }

    pub fn into_parts(mut self) -> (Vec<DecodedFrame>, Option<PathBuf>) {
        let frames = std::mem::take(&mut self.frames);
        let audio = self.audio_path.take();
        (frames, audio)
    }
}

impl Drop for DecodedVideo {
    fn drop(&mut self) {
        if let Some(path) = self.audio_path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

#[derive(Clone, Debug)]
pub struct VideoDecodeJob {
    pub chat_id: ChatId,
    pub message_id: MessageId,
    pub path: PathBuf,
    pub is_gif: bool,
    pub gif_file: bool,
    pub cache_dir: PathBuf,
    pub max_dim: u32,
    pub max_frames: usize,
    pub fps: u32,
    pub max_secs: f64,
    pub extract_audio: bool,
}

#[derive(Debug)]
pub enum DecodedMedia {
    Animation(DecodedAnimation),
    Video(DecodedVideo),
}

impl DecodedMedia {
    pub fn frames(&self) -> &[DecodedFrame] {
        match self {
            Self::Animation(animation) => &animation.frames,
            Self::Video(video) => &video.frames,
        }
    }
}

#[derive(Debug)]
pub struct VideoDecodeOutcome {
    pub job: VideoDecodeJob,
    pub result: Result<DecodedMedia>,
}

pub fn spawn_video_decode(
    waker: Waker,
    job: VideoDecodeJob,
    done: Sender<VideoDecodeOutcome>,
) -> Result<()> {
    let outcome_job = job.clone();
    std::thread::Builder::new()
        .name("media-decode".into())
        .spawn(move || {
            let result = if job.gif_file {
                decode_gif_frames(&job.path, job.max_dim, job.max_frames).map(DecodedMedia::Animation)
            } else {
                decode_video_preview(
                    &job.path,
                    &job.cache_dir,
                    job.max_dim,
                    job.fps,
                    job.max_secs,
                    job.extract_audio,
                )
                .map(DecodedMedia::Video)
            };
            drop(done.send(VideoDecodeOutcome {
                job: outcome_job,
                result,
            }));
            waker();
        })
        .map(|_| ())
        .map_err(MediaError::Io)
}

pub fn scaled_dimensions(width: u32, height: u32, max_dim: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (0, 0);
    }
    let max_dim = max_dim.max(1);
    if width <= max_dim && height <= max_dim {
        return (width, height);
    }
    let scale = f64::from(max_dim) / f64::from(width.max(height));
    let scaled_w = ((f64::from(width) * scale).round() as u32).clamp(1, max_dim);
    let scaled_h = ((f64::from(height) * scale).round() as u32).clamp(1, max_dim);
    (scaled_w, scaled_h)
}

pub fn normalize_gif_delay_ms(ms: f64) -> f64 {
    if !ms.is_finite() || ms <= 0.0 {
        GIF_DEFAULT_DELAY_MS
    } else {
        ms.clamp(GIF_MIN_DELAY_MS, GIF_MAX_DELAY_MS)
    }
}

fn sanitize_frame_delay(delay_secs: f64) -> f64 {
    if !delay_secs.is_finite() || delay_secs <= 0.0 {
        0.1
    } else {
        delay_secs.clamp(0.01, 10.0)
    }
}

pub fn decode_gif_frames(
    path: &Path,
    max_dim: u32,
    max_frames: usize,
) -> Result<DecodedAnimation> {
    if !path.is_file() {
        return Err(MediaError::Io(io::Error::new(
            io::ErrorKind::NotFound,
            "GIF file not found",
        )));
    }
    let file = File::open(path)?;
    let decoder = GifDecoder::new(BufReader::new(file))
        .map_err(|error| MediaError::Video(error.to_string()))?;
    let max_dim = max_dim.max(1);
    let max_frames = max_frames.max(1);
    let mut frames = Vec::new();
    let mut out_w = 0u32;
    let mut out_h = 0u32;
    let mut iter = decoder.into_frames();
    while frames.len() < max_frames {
        let Some(item) = iter.next() else {
            break;
        };
        let frame = item.map_err(|error| MediaError::Video(error.to_string()))?;
        let delay = frame.delay();
        let (numer, denom) = delay.numer_denom_ms();
        let delay_ms = if denom == 0 {
            0.0
        } else {
            f64::from(numer) / f64::from(denom)
        };
        let delay_secs = normalize_gif_delay_ms(delay_ms) / 1000.0;
        let buffer = frame.into_buffer();
        let (width, height) = buffer.dimensions();
        if width == 0 || height == 0 {
            return Err(MediaError::Video("GIF frame is empty".into()));
        }
        if out_w == 0 || out_h == 0 {
            let (scaled_w, scaled_h) = scaled_dimensions(width, height, max_dim);
            out_w = scaled_w;
            out_h = scaled_h;
        }
        let rgba = if width == out_w && height == out_h {
            buffer.into_raw()
        } else {
            image::imageops::resize(&buffer, out_w, out_h, FilterType::Triangle).into_raw()
        };
        frames.push(DecodedFrame {
            width: out_w,
            height: out_h,
            rgba,
            delay_secs,
        });
    }
    if frames.is_empty() {
        return Err(MediaError::Video("GIF contains no frames".into()));
    }
    let total_duration_secs = frames.iter().map(|frame| frame.delay_secs).sum();
    Ok(DecodedAnimation {
        width: out_w,
        height: out_h,
        frames,
        total_duration_secs,
    })
}

pub fn probe_video(path: &Path) -> Option<VideoProbeInfo> {
    let input = fs::canonicalize(path).ok()?;
    if !input.is_file() {
        return None;
    }
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_entries",
            "stream=codec_type,width,height:format=duration",
            "-i",
        ])
        .arg(&input)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let streams = value.get("streams")?.as_array()?;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut has_audio = false;
    for stream in streams {
        match stream.get("codec_type").and_then(|v| v.as_str()) {
            Some("video") if width == 0 || height == 0 => {
                let w = stream
                    .get("width")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0)
                    .min(u64::from(u32::MAX)) as u32;
                let h = stream
                    .get("height")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0)
                    .min(u64::from(u32::MAX)) as u32;
                if w > 0 && h > 0 {
                    width = w;
                    height = h;
                }
            }
            Some("audio") => has_audio = true,
            _ => {}
        }
    }
    if width == 0 || height == 0 {
        return None;
    }
    let duration_secs = value
        .get("format")
        .and_then(|format| format.get("duration"))
        .and_then(|duration| {
            duration
                .as_str()
                .and_then(|value| value.parse::<f64>().ok())
                .or_else(|| duration.as_f64())
        })
        .filter(|duration| duration.is_finite() && *duration > 0.0)
        .unwrap_or(0.0);
    Some(VideoProbeInfo {
        width,
        height,
        duration_secs,
        has_audio,
    })
}

fn set_private(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn ffmpeg_not_found(error: io::Error, tool: &str) -> MediaError {
    if error.kind() == io::ErrorKind::NotFound {
        MediaError::VideoTool(tool.to_owned())
    } else {
        MediaError::Io(error)
    }
}

fn compact_stderr(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let trimmed = text.trim();
    if trimmed.chars().count() > 200 {
        let mut short: String = trimmed.chars().take(199).collect();
        short.push('…');
        short
    } else {
        trimmed.to_owned()
    }
}

pub fn extract_video_poster(path: &Path, out_path: &Path, max_dim: u32) -> Result<PathBuf> {
    let input = fs::canonicalize(path)?;
    if !input.is_file() {
        return Err(MediaError::Io(io::Error::new(
            io::ErrorKind::NotFound,
            "video file not found",
        )));
    }
    if out_path.file_name().is_none() {
        return Err(MediaError::Video("invalid poster path".into()));
    }
    if let Ok(metadata) = fs::metadata(out_path)
        && metadata.is_file()
        && metadata.len() > 0
    {
        return Ok(out_path.to_path_buf());
    }
    let parent = out_path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let temp = unique_path(parent, "jpg");
    let max_dim = max_dim.clamp(16, 4096);
    let scale = format!(
        "scale={max_dim}:{max_dim}:force_original_aspect_ratio=decrease:force_divisible_by=2"
    );
    let output = match Command::new("ffmpeg")
        .args(["-nostdin", "-y", "-loglevel", "error", "-i"])
        .arg(&input)
        .args(["-an", "-frames:v", "1", "-vf"])
        .arg(scale)
        .args(["-q:v", "2"])
        .arg(&temp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
    {
        Ok(output) => output,
        Err(error) => return Err(ffmpeg_not_found(error, "ffmpeg")),
    };
    let valid = output.status.success()
        && fs::metadata(&temp).is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0);
    if !valid {
        let _ = fs::remove_file(&temp);
        return Err(MediaError::Video(format!(
            "could not extract poster: {}",
            compact_stderr(&output.stderr)
        )));
    }
    set_private(&temp);
    if let Err(error) = fs::rename(&temp, out_path) {
        let _ = fs::remove_file(&temp);
        return Err(MediaError::Io(error));
    }
    Ok(out_path.to_path_buf())
}

pub fn video_poster_cache_path(cache_dir: &Path, source: &Path) -> PathBuf {
    let mut hasher = Sha256::new();
    hasher.update(source.as_os_str().as_encoded_bytes());
    hasher.update([0]);
    if let Ok(metadata) = fs::metadata(source) {
        hasher.update(metadata.len().to_le_bytes());
        if let Ok(modified) = metadata.modified()
            && let Ok(duration) = modified.duration_since(UNIX_EPOCH)
        {
            hasher.update(duration.as_secs().to_le_bytes());
            hasher.update(duration.subsec_nanos().to_le_bytes());
        }
    }
    let digest: [u8; 32] = hasher.finalize().into();
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut name = String::with_capacity(64);
    for &byte in &digest {
        name.push(HEX[(byte >> 4) as usize] as char);
        name.push(HEX[(byte & 0x0f) as usize] as char);
    }
    cache_dir
        .join(VIDEO_POSTER_DIR)
        .join(format!("{name}.jpg"))
}

fn read_frame(stdout: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match stdout.read(&mut buf[filled..]) {
            Ok(0) => return Ok(false),
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

fn extract_video_audio(
    input: &Path,
    cache_dir: &Path,
    max_secs: f64,
) -> Option<PathBuf> {
    if fs::create_dir_all(cache_dir).is_err() {
        return None;
    }
    let temp = unique_path(cache_dir, "wav");
    let output = Command::new("ffmpeg")
        .args(["-nostdin", "-y", "-loglevel", "error", "-i"])
        .arg(input)
        .args(["-t", &format!("{max_secs:.3}"), "-vn", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"])
        .arg(&temp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let ok = output.is_ok_and(|output| {
        output.status.success()
            && fs::metadata(&temp).is_ok_and(|metadata| metadata.is_file() && metadata.len() > 44)
    });
    if ok {
        set_private(&temp);
        Some(temp)
    } else {
        let _ = fs::remove_file(&temp);
        None
    }
}

pub fn decode_video_preview(
    path: &Path,
    cache_dir: &Path,
    max_dim: u32,
    fps: u32,
    max_secs: f64,
    extract_audio: bool,
) -> Result<DecodedVideo> {
    let input = fs::canonicalize(path)?;
    if !input.is_file() {
        return Err(MediaError::Io(io::Error::new(
            io::ErrorKind::NotFound,
            "video file not found",
        )));
    }
    let probe = probe_video(&input).ok_or_else(|| {
        MediaError::Video("could not read video information".into())
    })?;
    let max_dim = if max_dim == 0 {
        VIDEO_PREVIEW_MAX_DIM
    } else {
        max_dim.min(1920)
    };
    let effective_fps = if fps == 0 {
        VIDEO_PREVIEW_FPS
    } else {
        fps.min(VIDEO_PREVIEW_MAX_FPS)
    }
    .max(1);
    let max_secs = if max_secs.is_finite() && max_secs > 0.0 {
        max_secs.min(60.0)
    } else {
        VIDEO_PREVIEW_MAX_SECS
    };
    let max_frames = ((max_secs * f64::from(effective_fps)).ceil() as usize)
        .clamp(1, VIDEO_PREVIEW_MAX_FRAMES);
    let (out_w, out_h) = scaled_dimensions(probe.width, probe.height, max_dim);
    if out_w == 0 || out_h == 0 {
        return Err(MediaError::Video("video has invalid dimensions".into()));
    }
    let frame_len = (out_w as usize)
        .checked_mul(out_h as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| MediaError::Video("video dimensions are too large".into()))?;
    let filter = format!("fps={effective_fps},scale={out_w}:{out_h}:flags=bilinear");
    let mut child = Command::new("ffmpeg")
        .args(["-nostdin", "-y", "-loglevel", "error", "-i"])
        .arg(&input)
        .args(["-t", &format!("{max_secs:.3}"), "-vf"])
        .arg(filter)
        .args([
            "-frames:v",
            &max_frames.to_string(),
            "-an",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| ffmpeg_not_found(error, "ffmpeg"))?;
    let mut stderr_pipe = child.stderr.take();
    let stderr_thread = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(pipe) = stderr_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut bytes);
        }
        bytes
    });
    let delay_secs = 1.0 / f64::from(effective_fps);
    let mut frames = Vec::new();
    let mut read_error = None;
    if let Some(mut stdout) = child.stdout.take() {
        let mut buffer = vec![0u8; frame_len];
        while frames.len() < max_frames {
            match read_frame(&mut stdout, &mut buffer) {
                Ok(true) => frames.push(DecodedFrame {
                    width: out_w,
                    height: out_h,
                    rgba: buffer.clone(),
                    delay_secs,
                }),
                Ok(false) => break,
                Err(error) => {
                    read_error = Some(error);
                    break;
                }
            }
        }
    }
    let status = child.wait();
    let stderr = stderr_thread.join().unwrap_or_default();
    if let Some(error) = read_error {
        return Err(MediaError::Io(error));
    }
    let status = status?;
    if !status.success() || frames.is_empty() {
        return Err(MediaError::Video(format!(
            "could not decode video: {}",
            compact_stderr(&stderr)
        )));
    }
    let audio_path = if extract_audio && probe.has_audio {
        extract_video_audio(&input, cache_dir, max_secs)
    } else {
        None
    };
    let duration_secs = frames.len() as f64 * delay_secs;
    Ok(DecodedVideo {
        width: out_w,
        height: out_h,
        frames,
        duration_secs,
        fps: effective_fps,
        has_audio: probe.has_audio,
        audio_path,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoAdvance {
    pub frame_changed: bool,
    pub next_wake_delay: Option<f64>,
    pub finished: bool,
}

impl VideoAdvance {
    pub fn idle() -> Self {
        Self {
            frame_changed: false,
            next_wake_delay: None,
            finished: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoPlaybackStatus {
    pub chat_id: ChatId,
    pub message_id: MessageId,
    pub path: PathBuf,
    pub is_gif: bool,
    pub playing: bool,
    pub looping: bool,
    pub muted: bool,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub progress: f32,
    pub frame_index: usize,
    pub frame_count: usize,
    pub has_audio: bool,
}

struct VideoTrack {
    chat_id: ChatId,
    message_id: MessageId,
    path: PathBuf,
    is_gif: bool,
    frames: Vec<DecodedFrame>,
    frame_ends: Vec<f64>,
    frame_index: usize,
    playing: bool,
    looping: bool,
    muted: bool,
    position_secs: f64,
    duration_secs: f64,
    last_tick: Option<f64>,
    audio_path: Option<PathBuf>,
}

pub struct VideoPlayback {
    track: Option<VideoTrack>,
    frame_cache: ImageCache,
    cached_image: RefCell<Option<(usize, Image)>>,
}

impl Default for VideoPlayback {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoPlayback {
    pub fn new() -> Self {
        Self {
            track: None,
            frame_cache: ImageCache::new(Arc::new(|| {})),
            cached_image: RefCell::new(None),
        }
    }

    pub fn set_waker(&mut self, waker: Waker) {
        self.frame_cache = ImageCache::new(waker);
        self.cached_image.get_mut().take();
    }

    pub fn load_decoded(
        &mut self,
        chat_id: ChatId,
        message_id: MessageId,
        path: PathBuf,
        is_gif: bool,
        frames: Vec<DecodedFrame>,
        audio_path: Option<PathBuf>,
    ) -> Result<()> {
        if frames.is_empty() {
            if let Some(path) = audio_path {
                let _ = fs::remove_file(path);
            }
            return Err(MediaError::Video("video contains no frames".into()));
        }
        let mut sanitized = Vec::with_capacity(frames.len());
        let mut frame_ends = Vec::with_capacity(frames.len());
        let mut elapsed = 0.0f64;
        for mut frame in frames {
            let expected = (frame.width as usize)
                .checked_mul(frame.height as usize)
                .and_then(|pixels| pixels.checked_mul(4));
            if frame.width == 0 || frame.height == 0 || expected != Some(frame.rgba.len()) {
                if let Some(path) = audio_path {
                    let _ = fs::remove_file(path);
                }
                return Err(MediaError::Video("invalid video frame".into()));
            }
            frame.delay_secs = sanitize_frame_delay(frame.delay_secs);
            elapsed += frame.delay_secs;
            frame_ends.push(elapsed);
            sanitized.push(frame);
        }
        let duration_secs = elapsed.max(0.001);
        self.stop();
        self.track = Some(VideoTrack {
            chat_id,
            message_id,
            path,
            is_gif,
            frames: sanitized,
            frame_ends,
            frame_index: 0,
            playing: false,
            looping: is_gif,
            muted: is_gif,
            position_secs: 0.0,
            duration_secs,
            last_tick: None,
            audio_path,
        });
        Ok(())
    }

    pub fn image_for_frame(&self, frame: &DecodedFrame) -> Option<Image> {
        let expected = (frame.width as usize)
            .checked_mul(frame.height as usize)
            .and_then(|pixels| pixels.checked_mul(4));
        if frame.width == 0 || frame.height == 0 || expected != Some(frame.rgba.len()) {
            return None;
        }
        Some(
            self.frame_cache
                .rgba(frame.width, frame.height, frame.rgba.clone()),
        )
    }

    pub fn current_frame_image(&self) -> Option<Image> {
        let track = self.track.as_ref()?;
        let frame = track.frames.get(track.frame_index)?;
        let mut cached = self.cached_image.borrow_mut();
        if let Some((index, image)) = cached.as_ref()
            && *index == track.frame_index
        {
            return Some(image.clone());
        }
        let image = self.image_for_frame(frame)?;
        *cached = Some((track.frame_index, image.clone()));
        Some(image)
    }

    pub fn play(&mut self) -> bool {
        let Some(track) = self.track.as_mut() else {
            return false;
        };
        if !track.looping && track.position_secs >= track.duration_secs {
            track.position_secs = 0.0;
            track.frame_index = 0;
            self.cached_image.get_mut().take();
        }
        track.playing = true;
        track.last_tick = None;
        true
    }

    pub fn pause(&mut self) -> bool {
        let Some(track) = self.track.as_mut() else {
            return false;
        };
        let was_playing = track.playing;
        track.playing = false;
        track.last_tick = None;
        was_playing
    }

    pub fn toggle_play(&mut self) -> bool {
        let playing = self.track.as_ref().is_some_and(|track| track.playing);
        if playing {
            self.pause();
        } else {
            self.play();
        }
        self.track.as_ref().is_some_and(|track| track.playing)
    }

    pub fn seek(&mut self, fraction: f32) {
        if !fraction.is_finite() {
            return;
        }
        let fraction = fraction.clamp(0.0, 1.0);
        let Some(track) = self.track.as_mut() else {
            return;
        };
        track.position_secs = track.duration_secs * f64::from(fraction);
        if track.position_secs >= track.duration_secs && !track.looping {
            track.position_secs = track.duration_secs;
        }
        let index = frame_index_at(&track.frame_ends, track.position_secs)
            .min(track.frames.len().saturating_sub(1));
        if index != track.frame_index {
            track.frame_index = index;
            self.cached_image.get_mut().take();
        }
        track.last_tick = None;
    }

    pub fn set_muted(&mut self, muted: bool) {
        if let Some(track) = self.track.as_mut() {
            track.muted = muted || track.is_gif;
        }
    }

    pub fn toggle_mute(&mut self) -> bool {
        let Some(track) = self.track.as_mut() else {
            return false;
        };
        if track.is_gif {
            track.muted = true;
            return true;
        }
        track.muted = !track.muted;
        track.muted
    }

    pub fn stop(&mut self) {
        if let Some(track) = self.track.take()
            && let Some(path) = track.audio_path
        {
            let _ = fs::remove_file(path);
        }
        self.cached_image.get_mut().take();
    }

    pub fn advance(&mut self, now: f64) -> VideoAdvance {
        let mut frame_changed = false;
        let mut finished = false;
        let next_wake_delay;
        {
            let Some(track) = self.track.as_mut() else {
                return VideoAdvance::idle();
            };
            if !track.playing {
                return VideoAdvance::idle();
            }
            let Some(last) = track.last_tick.replace(now) else {
                let delay = next_frame_delay(track);
                return VideoAdvance {
                    frame_changed: false,
                    next_wake_delay: Some(delay),
                    finished: false,
                };
            };
            let delta = (now - last).max(0.0);
            if delta <= 0.0 {
                return VideoAdvance {
                    frame_changed: false,
                    next_wake_delay: Some(next_frame_delay(track)),
                    finished: false,
                };
            }
            track.position_secs += delta;
            if track.position_secs >= track.duration_secs {
                if track.looping {
                    let duration = track.duration_secs.max(0.001);
                    track.position_secs = track.position_secs.rem_euclid(duration);
                    if track.position_secs >= duration {
                        track.position_secs = 0.0;
                    }
                } else {
                    track.position_secs = track.duration_secs;
                    finished = true;
                }
            }
            let new_index = frame_index_at(&track.frame_ends, track.position_secs)
                .min(track.frames.len().saturating_sub(1));
            if new_index != track.frame_index {
                track.frame_index = new_index;
                frame_changed = true;
            }
            if finished {
                track.playing = false;
                track.last_tick = None;
                next_wake_delay = None;
            } else {
                next_wake_delay = Some(next_frame_delay(track));
            }
        }
        if frame_changed {
            self.cached_image.get_mut().take();
        }
        VideoAdvance {
            frame_changed,
            next_wake_delay,
            finished,
        }
    }

    pub fn status(&self) -> Option<VideoPlaybackStatus> {
        let track = self.track.as_ref()?;
        let progress = if track.duration_secs > 0.0 {
            (track.position_secs / track.duration_secs).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        Some(VideoPlaybackStatus {
            chat_id: track.chat_id.clone(),
            message_id: track.message_id.clone(),
            path: track.path.clone(),
            is_gif: track.is_gif,
            playing: track.playing,
            looping: track.looping,
            muted: track.muted,
            position_secs: track.position_secs,
            duration_secs: track.duration_secs,
            progress,
            frame_index: track.frame_index,
            frame_count: track.frames.len(),
            has_audio: track.audio_path.is_some(),
        })
    }

    pub fn is_active_for(&self, chat_id: &ChatId, message_id: &MessageId) -> bool {
        self.track
            .as_ref()
            .is_some_and(|track| &track.chat_id == chat_id && &track.message_id == message_id)
    }

    pub fn is_playing(&self) -> bool {
        self.track.as_ref().is_some_and(|track| track.playing)
    }

    pub fn is_gif(&self) -> bool {
        self.track.as_ref().is_some_and(|track| track.is_gif)
    }

    pub fn muted(&self) -> bool {
        self.track.as_ref().is_some_and(|track| track.muted)
    }

    pub fn has_audio(&self) -> bool {
        self.track
            .as_ref()
            .is_some_and(|track| track.audio_path.is_some())
    }

    pub fn audio_path(&self) -> Option<&Path> {
        self.track
            .as_ref()
            .and_then(|track| track.audio_path.as_deref())
    }

    pub fn position_secs(&self) -> f64 {
        self.track.as_ref().map_or(0.0, |track| track.position_secs)
    }

    pub fn duration_secs(&self) -> f64 {
        self.track.as_ref().map_or(0.0, |track| track.duration_secs)
    }

    pub fn progress(&self) -> f32 {
        status_progress(self.track.as_ref())
    }

    pub fn seek_secs(&mut self, secs: f64) {
        if !secs.is_finite() {
            return;
        }
        let duration = self.duration_secs();
        if duration <= 0.0 {
            return;
        }
        self.seek((secs / duration).clamp(0.0, 1.0) as f32);
    }

    pub fn rebind_chat(&mut self, from: &ChatId, into: &ChatId) {
        if let Some(track) = self.track.as_mut()
            && &track.chat_id == from
        {
            track.chat_id = into.clone();
        }
    }
}

impl Drop for VideoPlayback {
    fn drop(&mut self) {
        self.stop();
    }
}

fn status_progress(track: Option<&VideoTrack>) -> f32 {
    let Some(track) = track else {
        return 0.0;
    };
    if track.duration_secs <= 0.0 {
        0.0
    } else {
        (track.position_secs / track.duration_secs).clamp(0.0, 1.0) as f32
    }
}

fn frame_index_at(frame_ends: &[f64], position_secs: f64) -> usize {
    if frame_ends.is_empty() {
        return 0;
    }
    let position = position_secs.max(0.0);
    frame_ends
        .iter()
        .position(|end| position < *end)
        .unwrap_or(frame_ends.len() - 1)
}

fn next_frame_delay(track: &VideoTrack) -> f64 {
    let Some(end) = track.frame_ends.get(track.frame_index) else {
        return 0.1;
    };
    (end - track.position_secs).clamp(0.001, 5.0)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    use image::RgbaImage;
    use image::codecs::gif::GifEncoder;
    use image::{Delay, Frame};

    use super::*;
    use crate::media::test_dir::TestDir;

    fn frame(width: u32, height: u32, color: [u8; 4], delay_secs: f64) -> DecodedFrame {
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..width * height {
            rgba.extend_from_slice(&color);
        }
        DecodedFrame {
            width,
            height,
            rgba,
            delay_secs,
        }
    }

    fn write_gif(path: &Path, frames: &[(RgbaImage, u32, u32)]) {
        let file = File::create(path).unwrap();
        let mut encoder = GifEncoder::new(file);
        for (image, numer, denom) in frames {
            let gif_frame = Frame::from_parts(
                image.clone(),
                0,
                0,
                Delay::from_numer_denom_ms(*numer, *denom),
            );
            encoder.encode_frame(gif_frame).unwrap();
        }
    }

    fn solid_frame(width: u32, height: u32, color: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(width, height, image::Rgba(color))
    }

    #[test]
    fn gif_decoding_scales_caps_frames_and_clamps_delays() {
        let dir = TestDir::new();
        let path = dir.path().join("animated.gif");
        let frames = vec![
            (solid_frame(8, 4, [255, 0, 0, 255]), 0, 1),
            (solid_frame(8, 4, [0, 255, 0, 255]), 10, 1),
            (solid_frame(8, 4, [0, 0, 255, 255]), 5000, 1),
            (solid_frame(8, 4, [255, 255, 0, 255]), 100, 1),
        ];
        write_gif(&path, &frames);

        let decoded = decode_gif_frames(&path, 480, 160).unwrap();
        assert_eq!(decoded.frames.len(), 4);
        assert_eq!((decoded.width, decoded.height), (8, 4));
        for frame in &decoded.frames {
            assert_eq!((frame.width, frame.height), (8, 4));
            assert_eq!(frame.rgba.len(), 8 * 4 * 4);
        }
        assert!((decoded.frames[0].delay_secs - 0.1).abs() < 1e-6);
        assert!((decoded.frames[1].delay_secs - 0.02).abs() < 1e-6);
        assert!((decoded.frames[2].delay_secs - 2.0).abs() < 1e-6);
        assert!((decoded.frames[3].delay_secs - 0.1).abs() < 1e-6);
        let total: f64 = decoded.frames.iter().map(|frame| frame.delay_secs).sum();
        assert!((decoded.total_duration_secs - total).abs() < 1e-6);

        let scaled = decode_gif_frames(&path, 4, 160).unwrap();
        assert_eq!((scaled.width, scaled.height), (4, 2));
        assert!(scaled
            .frames
            .iter()
            .all(|frame| frame.width == 4 && frame.height == 2 && frame.rgba.len() == 32));

        let capped = decode_gif_frames(&path, 480, 2).unwrap();
        assert_eq!(capped.frames.len(), 2);
        assert!((capped.total_duration_secs - 0.12).abs() < 1e-6);
    }

    #[test]
    fn gif_decoding_rejects_missing_and_corrupt_files() {
        let dir = TestDir::new();
        assert!(decode_gif_frames(&dir.path().join("missing.gif"), 480, 160).is_err());
        let corrupt = dir.path().join("bad.gif");
        fs::write(&corrupt, b"not a gif").unwrap();
        assert!(matches!(
            decode_gif_frames(&corrupt, 480, 160),
            Err(MediaError::Video(_))
        ));
    }

    #[test]
    fn video_probe_and_decode_reject_missing_and_corrupt_files() {
        let dir = TestDir::new();
        let missing = dir.path().join("missing.mp4");
        assert!(probe_video(&missing).is_none());
        assert!(decode_video_preview(&missing, dir.path(), 480, 12, 20.0, true).is_err());
        assert!(extract_video_poster(&missing, &dir.path().join("p.jpg"), 480).is_err());
        let corrupt = dir.path().join("bad.mp4");
        fs::write(&corrupt, b"not a video").unwrap();
        assert!(probe_video(&corrupt).is_none());
        assert!(matches!(
            decode_video_preview(&corrupt, dir.path(), 480, 12, 20.0, true),
            Err(MediaError::Video(_))
        ));
        assert!(extract_video_poster(&corrupt, &dir.path().join("p.jpg"), 480).is_err());
    }

    #[test]
    fn missing_ffmpeg_is_a_typed_error() {
        let missing = io::Error::new(io::ErrorKind::NotFound, "missing");
        assert!(matches!(
            ffmpeg_not_found(missing, "ffmpeg"),
            MediaError::VideoTool(_)
        ));
        let denied = io::Error::new(io::ErrorKind::PermissionDenied, "denied");
        assert!(matches!(
            ffmpeg_not_found(denied, "ffmpeg"),
            MediaError::Io(_)
        ));
    }

    #[test]
    fn real_video_decode_probe_poster_and_audio_work_with_ffmpeg() {
        let dir = TestDir::new();
        let video_path = dir.path().join("sample.mp4");
        let status = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-y",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=64x48:rate=12:duration=0.5",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=0.5",
                "-c:v",
                "mpeg4",
                "-q:v",
                "5",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(&video_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !status.is_ok_and(|status| status.success()) || !video_path.is_file() {
            return;
        }
        let info = probe_video(&video_path).unwrap();
        assert_eq!((info.width, info.height), (64, 48));
        assert!(info.has_audio);
        assert!((info.duration_secs - 0.5).abs() < 0.2);

        let decoded = decode_video_preview(
            &video_path,
            dir.path(),
            32,
            12,
            20.0,
            true,
        )
        .unwrap();
        assert_eq!((decoded.width, decoded.height), (32, 24));
        assert!(decoded.fps <= VIDEO_PREVIEW_MAX_FPS);
        assert!(!decoded.frames.is_empty());
        assert!(decoded.frames.len() <= VIDEO_PREVIEW_MAX_FRAMES);
        assert!(decoded.frames.iter().all(|frame| {
            frame.width == 32 && frame.height == 24 && frame.rgba.len() == 32 * 24 * 4
        }));
        assert!(decoded.duration_secs > 0.0 && decoded.duration_secs <= 0.6);
        let audio = decoded.audio_path.clone().expect("extracted audio");
        assert!(audio.is_file());
        assert!(rune::AudioClip::from_file(&audio).is_ok());
        drop(decoded);
        assert!(!audio.exists());

        let poster = extract_video_poster(&video_path, &dir.path().join("poster.jpg"), 32).unwrap();
        assert!(poster.is_file());
        let bytes = fs::read(&poster).unwrap();
        assert!(bytes.starts_with(&[0xff, 0xd8]));
        let cached = extract_video_poster(&video_path, &poster, 32).unwrap();
        assert_eq!(cached, poster);
        let cache_dir = dir.path().join("cache");
        let poster_cache = video_poster_cache_path(&cache_dir, &video_path);
        assert!(poster_cache.starts_with(cache_dir.join(VIDEO_POSTER_DIR)));
        assert!(poster_cache.extension().is_some_and(|ext| ext == "jpg"));
    }

    #[test]
    fn playback_advances_finishes_and_loops() {
        let dir = TestDir::new();
        let path = dir.path().join("clip.mp4");
        let frames = vec![
            frame(2, 2, [255, 0, 0, 255], 0.5),
            frame(2, 2, [0, 255, 0, 255], 0.5),
            frame(2, 2, [0, 0, 255, 255], 0.5),
        ];
        let mut playback = VideoPlayback::new();
        playback
            .load_decoded(
                ChatId::new("chat"),
                MessageId::new("video"),
                path.clone(),
                false,
                frames.clone(),
                None,
            )
            .unwrap();
        assert!(!playback.status().unwrap().muted);
        assert!(playback.play());
        let start = playback.advance(10.0);
        assert!(!start.frame_changed);
        assert!(start.next_wake_delay.is_some());
        let step = playback.advance(10.6);
        assert!(step.frame_changed);
        assert_eq!(playback.status().unwrap().frame_index, 1);
        assert!((playback.position_secs() - 0.6).abs() < 1e-6);
        let last = playback.advance(11.1);
        assert!(last.frame_changed);
        assert_eq!(playback.status().unwrap().frame_index, 2);
        let done = playback.advance(12.0);
        assert!(done.finished);
        assert_eq!(done.next_wake_delay, None);
        assert!(!playback.is_playing());
        assert!((playback.position_secs() - 1.5).abs() < 1e-6);
        assert_eq!(playback.status().unwrap().progress, 1.0);
        assert!(!playback.advance(13.0).finished);
        assert!(playback.play());
        assert_eq!(playback.status().unwrap().frame_index, 0);
        assert_eq!(playback.position_secs(), 0.0);

        let mut gif = VideoPlayback::new();
        gif.load_decoded(
            ChatId::new("chat"),
            MessageId::new("gif"),
            dir.path().join("clip.gif"),
            true,
            frames,
            None,
        )
        .unwrap();
        let status = gif.status().unwrap();
        assert!(status.looping);
        assert!(status.muted);
        gif.play();
        gif.advance(0.0);
        let looped = gif.advance(1.7);
        assert!(!looped.finished);
        assert!(looped.next_wake_delay.is_some());
        assert!(gif.is_playing());
        assert!(gif.position_secs() < 1.5);
        assert!(gif.position_secs() >= 0.0);
        assert_eq!(gif.status().unwrap().frame_index, 0);
    }

    #[test]
    fn playback_pause_seek_mute_and_stop_cleanup() {
        let dir = TestDir::new();
        let audio = dir.path().join("audio.wav");
        fs::write(&audio, b"riff").unwrap();
        let frames = vec![
            frame(2, 2, [255, 0, 0, 255], 0.25),
            frame(2, 2, [0, 255, 0, 255], 0.25),
            frame(2, 2, [0, 0, 255, 255], 0.25),
            frame(2, 2, [255, 255, 0, 255], 0.25),
        ];
        let mut playback = VideoPlayback::new();
        playback
            .load_decoded(
                ChatId::new("chat"),
                MessageId::new("video"),
                dir.path().join("clip.mp4"),
                false,
                frames,
                Some(audio.clone()),
            )
            .unwrap();
        let image = playback.current_frame_image().unwrap();
        assert_eq!(image.wait().unwrap(), [2, 2]);
        assert!(playback.play());
        playback.advance(1.0);
        playback.pause();
        let paused = playback.advance(2.0);
        assert!(!paused.frame_changed);
        assert_eq!(paused.next_wake_delay, None);
        assert_eq!(playback.position_secs(), 0.0);
        playback.toggle_play();
        playback.advance(3.0);
        let resumed = playback.advance(3.3);
        assert!(resumed.frame_changed);
        assert_eq!(playback.status().unwrap().frame_index, 1);

        playback.seek(0.5);
        assert_eq!(playback.status().unwrap().frame_index, 2);
        assert!((playback.position_secs() - 0.5).abs() < 1e-6);
        playback.seek(9.0);
        assert_eq!(playback.status().unwrap().frame_index, 3);
        playback.seek(-1.0);
        assert_eq!(playback.status().unwrap().frame_index, 0);
        playback.seek(0.75);
        let before = playback.position_secs();
        playback.seek(f32::NAN);
        assert_eq!(playback.position_secs(), before);

        assert!(!playback.muted());
        assert!(playback.toggle_mute());
        assert!(playback.muted());
        assert!(!playback.toggle_mute());
        assert!(!playback.muted());
        playback.set_muted(true);
        assert!(playback.muted());

        assert!(audio.is_file());
        playback.stop();
        assert!(!audio.exists());
        assert_eq!(playback.status(), None);
        assert!(playback.current_frame_image().is_none());
        assert!(playback.load_decoded(
            ChatId::new("chat"),
            MessageId::new("empty"),
            PathBuf::from("x"),
            false,
            Vec::new(),
            None
        )
        .is_err());
    }

    #[test]
    fn background_gif_decode_signals_waker_and_channel() {
        let dir = TestDir::new();
        let path = dir.path().join("bg.gif");
        write_gif(
            &path,
            &[(solid_frame(2, 2, [10, 20, 30, 255]), 100, 1)],
        );
        let woken = Arc::new(AtomicBool::new(false));
        let woken_clone = Arc::clone(&woken);
        let waker: Waker = Arc::new(move || {
            woken_clone.store(true, Ordering::SeqCst);
        });
        let (tx, rx) = mpsc::channel();
        spawn_video_decode(
            waker,
            VideoDecodeJob {
                chat_id: ChatId::new("chat"),
                message_id: MessageId::new("gif"),
                path,
                is_gif: true,
                gif_file: true,
                cache_dir: dir.path().to_path_buf(),
                max_dim: 480,
                max_frames: 160,
                fps: 12,
                max_secs: 20.0,
                extract_audio: false,
            },
            tx,
        )
        .unwrap();
        let outcome = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !woken.load(Ordering::SeqCst) {
            assert!(std::time::Instant::now() < deadline, "waker was not signaled");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        match outcome.result.unwrap() {
            DecodedMedia::Animation(animation) => assert_eq!(animation.frames.len(), 1),
            DecodedMedia::Video(_) => panic!("expected animation"),
        }
    }
}
