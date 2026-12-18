use std::path::{Path, PathBuf};

use rune::{AudioClip, AudioClipPlayer, AudioOutputState};

use crate::domain::{ChatId, MessageId, WakeFn};
use crate::media::core::audio_state::{
    AudioPlaybackEffect, AudioPlaybackEvent, AudioPlaybackState, transition_audio_playback,
};
use crate::media::{MediaError, Result};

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

enum TrackSlot {
    Empty,
    Loaded(Track),
}

pub struct AudioPlayback {
    slot: TrackSlot,
    state: AudioPlaybackState,
    waker: Option<WakeFn>,
    silent: bool,
    speed: f32,
}

impl Default for AudioPlayback {
    fn default() -> Self {
        Self {
            slot: TrackSlot::Empty,
            state: AudioPlaybackState::Idle,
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
    AudioClip::from_pcm_f32(clip.sample_rate(), clip.channels(), samples)
        .map_err(|error| MediaError::Decode(error.to_string()))
}

fn open_player(clip: AudioClip, silent: bool) -> Result<AudioClipPlayer> {
    if silent {
        AudioClipPlayer::open_silent(clip)
            .map_err(|error| MediaError::Output(error.to_string()))
    } else {
        AudioClipPlayer::open(clip)
            .map_err(|error| MediaError::Output(error.to_string()))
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

    fn sync_transport(&mut self) {
        let event = match &self.slot {
            TrackSlot::Empty => None,
            TrackSlot::Loaded(track) => match track.player.state() {
                AudioOutputState::Ended => Some(AudioPlaybackEvent::Ended),
                AudioOutputState::DeviceLost(reason) => {
                    Some(AudioPlaybackEvent::DeviceLost(reason))
                }
                _ => None,
            },
        };
        if let Some(event) = event {
            let _ = self.apply_event(event);
        }
    }

    fn apply_event(&mut self, event: AudioPlaybackEvent) -> Result<()> {
        let step = transition_audio_playback(self.state.clone(), event);
        self.state = step.state;
        for effect in step.effects {
            if let Err(error) = self.execute_effect(effect) {
                if matches!(self.slot, TrackSlot::Empty) {
                    self.state = AudioPlaybackState::Idle;
                }
                return Err(error);
            }
        }
        Ok(())
    }

    fn execute_effect(&mut self, effect: AudioPlaybackEffect) -> Result<()> {
        match effect {
            AudioPlaybackEffect::LoadAndPlay {
                chat_id,
                message_id,
                path,
            } => {
                let clip = AudioClip::from_file(&path)
                    .map_err(|error| MediaError::Decode(error.to_string()))?;
                let duration_secs = clip.duration().as_secs_f32();
                let playback_clip = resample_clip(&clip, self.speed)?;
                let player = open_player(playback_clip, self.silent)?;
                if let Some(waker) = &self.waker {
                    player.set_waker(waker.clone());
                }
                player.play();
                self.slot = TrackSlot::Loaded(Track {
                    chat_id,
                    message_id,
                    path,
                    clip,
                    player,
                    speed: self.speed,
                    duration_secs,
                });
                Ok(())
            }
            AudioPlaybackEffect::PlayPlayer => {
                if let TrackSlot::Loaded(track) = &self.slot {
                    track.player.play();
                }
                Ok(())
            }
            AudioPlaybackEffect::PausePlayer => {
                if let TrackSlot::Loaded(track) = &self.slot
                    && track.player.is_playing()
                {
                    track.player.pause();
                }
                Ok(())
            }
            AudioPlaybackEffect::ResumePlayer => {
                if let TrackSlot::Loaded(track) = &self.slot
                    && !track.player.is_playing()
                {
                    track.player.play();
                }
                Ok(())
            }
            AudioPlaybackEffect::StopPlayer => {
                if let TrackSlot::Loaded(track) = &self.slot {
                    track.player.stop();
                }
                Ok(())
            }
            AudioPlaybackEffect::ReleaseTrack => {
                self.slot = TrackSlot::Empty;
                Ok(())
            }
        }
    }

    pub fn set_waker(&mut self, waker: WakeFn) {
        if let TrackSlot::Loaded(track) = &self.slot {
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
        if matches!(
            &self.slot,
            TrackSlot::Loaded(track)
                if matches!(track.player.state(), AudioOutputState::DeviceLost(_))
        ) {
            let _ = self.apply_event(AudioPlaybackEvent::Stop);
            return Ok(());
        }
        let TrackSlot::Loaded(track) = &mut self.slot else {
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
        let step = transition_audio_playback(
            self.state.clone(),
            AudioPlaybackEvent::Replaced {
                playing: was_playing,
            },
        );
        self.state = step.state;
        Ok(())
    }

    pub fn play(&mut self, chat_id: ChatId, message_id: MessageId, path: &Path) -> Result<()> {
        self.sync_transport();
        let reusable = match &self.slot {
            TrackSlot::Empty => false,
            TrackSlot::Loaded(track) => {
                track.chat_id == chat_id
                    && track.message_id == message_id
                    && track.path == path
                    && !matches!(track.player.state(), AudioOutputState::DeviceLost(_))
                    && !matches!(self.state, AudioPlaybackState::DeviceLost(_))
            }
        };
        if reusable {
            let changed_speed = match &self.slot {
                TrackSlot::Loaded(track) => (track.speed - self.speed).abs() > 1e-6,
                TrackSlot::Empty => false,
            };
            if changed_speed {
                self.set_speed(self.speed)?;
            }
            self.apply_event(AudioPlaybackEvent::Play)?;
            return Ok(());
        }
        self.apply_event(AudioPlaybackEvent::Start {
            chat_id,
            message_id,
            path: path.to_path_buf(),
        })
    }

    pub fn set_paused(&mut self, paused: bool) {
        if matches!(self.slot, TrackSlot::Empty) {
            return;
        }
        self.sync_transport();
        if matches!(self.state, AudioPlaybackState::DeviceLost(_)) {
            self.stop();
            return;
        }
        let event = if paused {
            AudioPlaybackEvent::Pause
        } else {
            AudioPlaybackEvent::Resume
        };
        let _ = self.apply_event(event);
    }

    pub fn is_ended(&self) -> bool {
        match &self.slot {
            TrackSlot::Empty => false,
            TrackSlot::Loaded(track) => matches!(
                track.player.state(),
                AudioOutputState::Ended | AudioOutputState::DeviceLost(_)
            ),
        }
    }

    pub fn stop(&mut self) {
        let _ = self.apply_event(AudioPlaybackEvent::Stop);
    }

    pub fn seek(&mut self, fraction: f32) {
        if let TrackSlot::Loaded(track) = &self.slot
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
        let TrackSlot::Loaded(track) = &self.slot else {
            return None;
        };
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
