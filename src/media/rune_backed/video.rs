use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune::{Image, ImageCache};

use crate::domain::{ChatId, MessageId, WakeFn};
use crate::media::core::video_decode::{DecodedFrame, sanitize_frame_delay};
use crate::media::core::video_state::{
    VideoPlaybackEffect, VideoPlaybackEvent, VideoPlaybackState, VideoPlaybackStep, VideoTimeline,
    transition_video_playback,
};
use crate::media::{MediaError, Result};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VideoMute {
    Audible,
    Muted,
}

impl VideoMute {
    fn is_muted(self) -> bool {
        matches!(self, Self::Muted)
    }
}

enum VideoAudioTrack {
    None,
    File(PathBuf),
}

impl VideoAudioTrack {
    fn path(&self) -> Option<&Path> {
        match self {
            Self::None => None,
            Self::File(path) => Some(path),
        }
    }

    fn has_file(&self) -> bool {
        matches!(self, Self::File(_))
    }
}

struct VideoTrack {
    chat_id: ChatId,
    message_id: MessageId,
    path: PathBuf,
    is_gif: bool,
    frames: Vec<DecodedFrame>,
    frame_ends: Vec<f64>,
    duration_secs: f64,
    mute: VideoMute,
    audio: VideoAudioTrack,
}

enum TrackSlot {
    Empty,
    Loaded(VideoTrack),
}

enum FrameCacheSlot {
    Empty,
    Cached { index: usize, image: Image },
}

pub struct VideoPlayback {
    slot: TrackSlot,
    state: VideoPlaybackState,
    frame_cache: ImageCache,
    cached_image: RefCell<FrameCacheSlot>,
}

impl Default for VideoPlayback {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoPlayback {
    pub fn new() -> Self {
        Self {
            slot: TrackSlot::Empty,
            state: VideoPlaybackState::Idle,
            frame_cache: ImageCache::new(Arc::new(|| {})),
            cached_image: RefCell::new(FrameCacheSlot::Empty),
        }
    }

    pub fn set_waker(&mut self, waker: WakeFn) {
        self.frame_cache = ImageCache::new(waker);
        *self.cached_image.get_mut() = FrameCacheSlot::Empty;
    }

    fn timeline(&self) -> VideoTimeline<'_> {
        match &self.slot {
            TrackSlot::Empty => VideoTimeline {
                duration_secs: 0.0,
                frame_ends: &[],
                looping: false,
            },
            TrackSlot::Loaded(track) => VideoTimeline {
                duration_secs: track.duration_secs,
                frame_ends: &track.frame_ends,
                looping: track.is_gif,
            },
        }
    }

    fn release_track(&mut self) {
        if let TrackSlot::Loaded(mut track) =
            std::mem::replace(&mut self.slot, TrackSlot::Empty)
            && let VideoAudioTrack::File(path) =
                std::mem::replace(&mut track.audio, VideoAudioTrack::None)
        {
            let _ = fs::remove_file(path);
        }
    }

    fn apply_step(&mut self, step: &VideoPlaybackStep) {
        self.state = step.state.clone();
        for effect in &step.effects {
            match effect {
                VideoPlaybackEffect::ClearFrameCache => {
                    *self.cached_image.get_mut() = FrameCacheSlot::Empty;
                }
                VideoPlaybackEffect::ReleaseTrack => self.release_track(),
            }
        }
    }

    fn apply_event(&mut self, event: VideoPlaybackEvent) -> VideoPlaybackStep {
        let step = {
            let timeline = self.timeline();
            transition_video_playback(self.state.clone(), event, timeline)
        };
        self.apply_step(&step);
        step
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
        self.slot = TrackSlot::Loaded(VideoTrack {
            chat_id,
            message_id,
            path,
            is_gif,
            frames: sanitized,
            frame_ends,
            duration_secs,
            mute: if is_gif {
                VideoMute::Muted
            } else {
                VideoMute::Audible
            },
            audio: audio_path.map_or(VideoAudioTrack::None, VideoAudioTrack::File),
        });
        self.apply_event(VideoPlaybackEvent::Loaded);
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
        let TrackSlot::Loaded(track) = &self.slot else {
            return None;
        };
        let index = self.state.frame_index();
        let frame = track.frames.get(index)?;
        let mut cached = self.cached_image.borrow_mut();
        if let FrameCacheSlot::Cached {
            index: cached_index,
            image,
        } = &*cached
            && *cached_index == index
        {
            return Some(image.clone());
        }
        let image = self.image_for_frame(frame)?;
        *cached = FrameCacheSlot::Cached {
            index,
            image: image.clone(),
        };
        Some(image)
    }

    pub fn play(&mut self) -> bool {
        let had_track = !matches!(self.slot, TrackSlot::Empty);
        let _ = self.apply_event(VideoPlaybackEvent::Play);
        had_track
    }

    pub fn pause(&mut self) -> bool {
        let was_playing = self.state.is_playing();
        let _ = self.apply_event(VideoPlaybackEvent::Pause);
        was_playing
    }

    pub fn toggle_play(&mut self) -> bool {
        let _ = self.apply_event(VideoPlaybackEvent::TogglePlay);
        self.state.is_playing()
    }

    pub fn seek(&mut self, fraction: f32) {
        let _ = self.apply_event(VideoPlaybackEvent::Seek { fraction });
    }

    pub fn set_muted(&mut self, muted: bool) {
        if let TrackSlot::Loaded(track) = &mut self.slot {
            track.mute = if muted || track.is_gif {
                VideoMute::Muted
            } else {
                VideoMute::Audible
            };
        }
    }

    pub fn toggle_mute(&mut self) -> bool {
        let TrackSlot::Loaded(track) = &mut self.slot else {
            return false;
        };
        if track.is_gif {
            track.mute = VideoMute::Muted;
            return true;
        }
        track.mute = match track.mute {
            VideoMute::Audible => VideoMute::Muted,
            VideoMute::Muted => VideoMute::Audible,
        };
        track.mute.is_muted()
    }

    pub fn stop(&mut self) {
        let _ = self.apply_event(VideoPlaybackEvent::Stop);
    }

    pub fn advance(&mut self, now: f64) -> VideoAdvance {
        let step = self.apply_event(VideoPlaybackEvent::Advance { now });
        VideoAdvance {
            frame_changed: step.frame_changed,
            next_wake_delay: step.next_wake_delay,
            finished: step.finished,
        }
    }

    pub fn status(&self) -> Option<VideoPlaybackStatus> {
        let TrackSlot::Loaded(track) = &self.slot else {
            return None;
        };
        let position_secs = self.state.position_secs();
        let progress = if track.duration_secs > 0.0 {
            (position_secs / track.duration_secs).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        Some(VideoPlaybackStatus {
            chat_id: track.chat_id.clone(),
            message_id: track.message_id.clone(),
            path: track.path.clone(),
            is_gif: track.is_gif,
            playing: self.state.is_playing(),
            looping: track.is_gif,
            muted: track.mute.is_muted(),
            position_secs,
            duration_secs: track.duration_secs,
            progress,
            frame_index: self.state.frame_index(),
            frame_count: track.frames.len(),
            has_audio: track.audio.has_file(),
        })
    }

    pub fn is_active_for(&self, chat_id: &ChatId, message_id: &MessageId) -> bool {
        matches!(&self.slot, TrackSlot::Loaded(track) if &track.chat_id == chat_id && &track.message_id == message_id)
    }

    pub fn is_playing(&self) -> bool {
        self.state.is_playing()
    }

    pub fn is_gif(&self) -> bool {
        matches!(&self.slot, TrackSlot::Loaded(track) if track.is_gif)
    }

    pub fn muted(&self) -> bool {
        matches!(&self.slot, TrackSlot::Loaded(track) if track.mute.is_muted())
    }

    pub fn has_audio(&self) -> bool {
        matches!(&self.slot, TrackSlot::Loaded(track) if track.audio.has_file())
    }

    pub fn audio_path(&self) -> Option<&Path> {
        match &self.slot {
            TrackSlot::Empty => None,
            TrackSlot::Loaded(track) => track.audio.path(),
        }
    }

    pub fn position_secs(&self) -> f64 {
        self.state.position_secs()
    }

    pub fn duration_secs(&self) -> f64 {
        match &self.slot {
            TrackSlot::Empty => 0.0,
            TrackSlot::Loaded(track) => track.duration_secs,
        }
    }

    pub fn progress(&self) -> f32 {
        let duration = self.duration_secs();
        if duration <= 0.0 {
            0.0
        } else {
            (self.state.position_secs() / duration).clamp(0.0, 1.0) as f32
        }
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
        if let TrackSlot::Loaded(track) = &mut self.slot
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
