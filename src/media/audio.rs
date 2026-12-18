use std::path::{Path, PathBuf};

use rune::{AudioClip, AudioClipPlayer, AudioOutputState, Waker};

use super::{MediaError, Result};
use crate::domain::{ChatId, MessageId};

#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackStatus {
    pub chat_id: ChatId,
    pub message_id: MessageId,
    pub playing: bool,
    pub position_secs: f32,
    pub duration_secs: f32,
    pub progress: f32,
}

struct Track {
    chat_id: ChatId,
    message_id: MessageId,
    path: PathBuf,
    clip: AudioClip,
    player: AudioClipPlayer,
    speed: f32,
    duration_secs: f32,
}

pub struct AudioPlayback {
    track: Option<Track>,
    waker: Option<Waker>,
    silent: bool,
    speed: f32,
}

impl Default for AudioPlayback {
    fn default() -> Self {
        Self {
            track: None,
            waker: None,
            silent: false,
            speed: 1.0,
        }
    }
}

fn normalize_speed(speed: f32) -> f32 {
    if !speed.is_finite() || speed <= 0.0 {
        1.0
    } else {
        speed.clamp(0.5, 2.0)
    }
}

fn resample_clip(clip: &AudioClip, speed: f32) -> Result<AudioClip> {
    let speed = normalize_speed(speed);
    if (speed - 1.0).abs() < 1e-6 {
        return Ok(clip.clone());
    }
    let channels = usize::from(clip.channels());
    let source_frames = clip.total_frames().max(1);
    let target_frames = ((source_frames as f64) / f64::from(speed)).round().max(1.0) as u64;
    let source = clip.samples();
    let mut samples = Vec::with_capacity(target_frames as usize * channels);
    for frame in 0..target_frames {
        let position = frame as f64 * f64::from(speed);
        let base = position.floor() as u64;
        let fraction = (position - base as f64) as f32;
        let a = base.min(source_frames - 1) as usize;
        let b = (base + 1).min(source_frames - 1) as usize;
        for channel in 0..channels {
            let first = source[a * channels + channel];
            let second = source[b * channels + channel];
            samples.push(first + (second - first) * fraction);
        }
    }
    AudioClip::from_pcm_f32(clip.sample_rate(), clip.channels(), samples).map_err(MediaError::Decode)
}

fn open_player(clip: AudioClip, silent: bool) -> Result<AudioClipPlayer> {
    if silent {
        AudioClipPlayer::open_silent(clip).map_err(MediaError::Output)
    } else {
        AudioClipPlayer::open(clip).map_err(MediaError::Output)
    }
}

impl AudioPlayback {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn silent() -> Self {
        Self {
            silent: true,
            ..Self::default()
        }
    }

    pub fn set_waker(&mut self, waker: Waker) {
        if let Some(track) = &self.track {
            track.player.set_waker(waker.clone());
        }
        self.waker = Some(waker);
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    pub fn set_speed(&mut self, speed: f32) -> Result<()> {
        let speed = normalize_speed(speed);
        self.speed = speed;
        if self.track.as_ref().is_some_and(|track| {
            matches!(track.player.state(), AudioOutputState::DeviceLost(_))
        }) {
            self.stop();
            return Ok(());
        }
        let Some(track) = self.track.as_mut() else {
            return Ok(());
        };
        if (track.speed - speed).abs() < 1e-6 {
            return Ok(());
        }
        let total = track.player.total_frames().max(1);
        let was_ended = matches!(track.player.state(), AudioOutputState::Ended);
        let fraction = if was_ended {
            0.0
        } else {
            (track.player.frame_position().min(total) as f32 / total as f32).clamp(0.0, 1.0)
        };
        let was_playing = track.player.is_playing();
        let clip = resample_clip(&track.clip, speed)?;
        let player = open_player(clip, self.silent)?;
        if let Some(waker) = &self.waker {
            player.set_waker(waker.clone());
        }
        let new_total = player.total_frames();
        let last_valid = new_total.saturating_sub(1);
        let target = ((fraction * new_total as f32).round() as u64).min(last_valid);
        if target > 0 {
            player.seek_frame(target);
        }
        if was_playing {
            player.play();
        }
        let old = std::mem::replace(&mut track.player, player);
        old.stop();
        track.speed = speed;
        Ok(())
    }

    pub fn play(&mut self, chat_id: ChatId, message_id: MessageId, path: &Path) -> Result<()> {
        if let Some(track) = &self.track
            && track.chat_id == chat_id
            && track.message_id == message_id
            && track.path == path
            && !matches!(track.player.state(), AudioOutputState::DeviceLost(_))
        {
            if (track.speed - self.speed).abs() > 1e-6 {
                self.set_speed(self.speed)?;
            }
            if let Some(track) = &self.track {
                track.player.play();
            }
            return Ok(());
        }
        self.stop();
        let clip = AudioClip::from_file(path)?;
        let duration_secs = clip.duration().as_secs_f32();
        let playback_clip = resample_clip(&clip, self.speed)?;
        let player = open_player(playback_clip, self.silent)?;
        if let Some(waker) = &self.waker {
            player.set_waker(waker.clone());
        }
        player.play();
        self.track = Some(Track {
            chat_id,
            message_id,
            path: path.to_path_buf(),
            clip,
            player,
            speed: self.speed,
            duration_secs,
        });
        Ok(())
    }

    pub fn set_paused(&mut self, paused: bool) {
        let Some(track) = &self.track else {
            return;
        };
        if matches!(track.player.state(), AudioOutputState::DeviceLost(_)) {
            self.stop();
        } else if paused {
            if track.player.is_playing() {
                track.player.pause();
            }
        } else if !track.player.is_playing() {
            track.player.play();
        }
    }

    pub fn is_ended(&self) -> bool {
        self.track.as_ref().is_some_and(|track| {
            matches!(
                track.player.state(),
                AudioOutputState::Ended | AudioOutputState::DeviceLost(_)
            )
        })
    }

    pub fn stop(&mut self) {
        if let Some(track) = self.track.take() {
            track.player.stop();
        }
    }

    pub fn seek(&mut self, fraction: f32) {
        if let Some(track) = &self.track
            && fraction.is_finite()
        {
            let total = track.player.total_frames();
            let frame = (f64::from(fraction.clamp(0.0, 1.0)) * total as f64) as u64;
            if matches!(track.player.state(), AudioOutputState::Ended) {
                track.player.stop();
            }
            track.player.seek_frame(frame);
        }
    }

    pub fn status(&self) -> Option<PlaybackStatus> {
        let track = self.track.as_ref()?;
        let total = track.player.total_frames().max(1);
        let frame = track.player.frame_position().min(total);
        let progress = (frame as f64 / total as f64) as f32;
        Some(PlaybackStatus {
            chat_id: track.chat_id.clone(),
            message_id: track.message_id.clone(),
            playing: track.player.is_playing(),
            position_secs: progress * track.duration_secs,
            duration_secs: track.duration_secs,
            progress,
        })
    }
}
