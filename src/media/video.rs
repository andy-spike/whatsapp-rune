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
