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

    pub fn toggle_pause(&mut self) -> bool {
        let Some(track) = &self.track else {
            return false;
        };
        if matches!(track.player.state(), AudioOutputState::DeviceLost(_)) {
            self.stop();
            false
        } else if track.player.is_playing() {
            track.player.pause();
            false
        } else {
            track.player.play();
            true
        }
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

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::media::recorder::wav_bytes;
    use crate::media::save_temp_attachment;
    use crate::media::test_dir::TestDir;

    fn ids(message: &str) -> (ChatId, MessageId) {
        (ChatId::new("chat"), MessageId::new(message))
    }

    fn clip(dir: &TestDir, seconds: f32) -> PathBuf {
        let samples = vec![0.1; (16_000.0 * seconds) as usize];
        save_temp_attachment(dir.path(), &wav_bytes(&samples, 16_000), "wav").unwrap()
    }

    #[test]
    fn idle_controls_do_nothing() {
        let mut playback = AudioPlayback::silent();
        assert!(!playback.toggle_pause());
        playback.seek(0.5);
        playback.stop();
        assert_eq!(playback.status(), None);
    }

    #[test]
    fn play_pause_seek_stop() {
        let dir = TestDir::new();
        let path = clip(&dir, 20.0);
        let mut playback = AudioPlayback::silent();
        let (chat, message) = ids("a");
        playback.play(chat.clone(), message.clone(), &path).unwrap();
        let status = playback.status().unwrap();
        assert!(status.playing);
        assert_eq!((status.chat_id, status.message_id), (chat, message));
        assert_eq!(status.duration_secs, 20.0);

        assert!(!playback.toggle_pause());
        playback.seek(0.5);
        playback.seek(f32::NAN);
        let status = playback.status().unwrap();
        assert!(!status.playing);
        assert_eq!(status.position_secs, 10.0);
        assert_eq!(status.progress, 0.5);

        let (chat, message) = ids("a");
        playback.play(chat, message, &path).unwrap();
        assert!(playback.status().unwrap().position_secs >= 10.0);

        let (chat, message) = ids("b");
        playback.play(chat, message, &path).unwrap();
        assert!(playback.status().unwrap().position_secs < 10.0);
        playback.stop();
        assert_eq!(playback.status(), None);
    }

    #[test]
    fn seeking_an_ended_clip_resumes_from_there() {
        let dir = TestDir::new();
        let path = clip(&dir, 0.05);
        let mut playback = AudioPlayback::silent();
        let (chat, message) = ids("a");
        playback.play(chat, message, &path).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while playback.status().unwrap().playing {
            assert!(Instant::now() < deadline, "clip never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(playback.status().unwrap().progress, 1.0);
        playback.seek(0.5);
        assert_eq!(playback.status().unwrap().progress, 0.5);
    }

    #[test]
    fn speed_resamples_without_changing_timeline() {
        let dir = TestDir::new();
        let path = clip(&dir, 20.0);
        let mut playback = AudioPlayback::silent();
        let (chat, message) = ids("a");
        playback.play(chat, message, &path).unwrap();
        playback.seek(0.25);
        let status = playback.status().unwrap();
        assert!((status.progress - 0.25).abs() < 0.001);
        assert!((status.position_secs - 5.0).abs() < 0.01);
        let original_total = playback.track.as_ref().unwrap().player.total_frames();

        playback.set_speed(2.0).unwrap();
        let status = playback.status().unwrap();
        assert_eq!(status.duration_secs, 20.0);
        assert!((status.progress - 0.25).abs() < 0.001);
        assert!((status.position_secs - 5.0).abs() < 0.01);
        let fast_total = playback.track.as_ref().unwrap().player.total_frames();
        assert_eq!(fast_total, original_total / 2);
        assert_eq!(playback.speed(), 2.0);

        playback.seek(0.5);
        let status = playback.status().unwrap();
        assert_eq!(status.progress, 0.5);
        assert_eq!(status.position_secs, 10.0);

        playback.set_speed(1.5).unwrap();
        let status = playback.status().unwrap();
        assert!((status.progress - 0.5).abs() < 0.001);
        assert!((status.position_secs - 10.0).abs() < 0.01);
        assert_eq!(playback.status().unwrap().duration_secs, 20.0);
    }

    #[test]
    fn resampling_shortens_frames_and_interpolates() {
        let samples = vec![0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7];
        let clip = AudioClip::from_pcm_f32(48_000, 1, samples).unwrap();
        let fast = resample_clip(&clip, 2.0).unwrap();
        assert_eq!(fast.total_frames(), 4);
        assert_eq!(fast.sample_rate(), 48_000);
        for (frame, value) in fast.samples().iter().enumerate() {
            assert!((value - frame as f32 * 0.2).abs() < 1e-6);
        }
        let half = resample_clip(&clip, 1.5).unwrap();
        assert_eq!(half.total_frames(), 5);
        assert!((half.samples()[1] - 0.15).abs() < 1e-6);
        let same = resample_clip(&clip, 1.0).unwrap();
        assert_eq!(same.total_frames(), clip.total_frames());
        assert_eq!(normalize_speed(f32::NAN), 1.0);
        assert_eq!(normalize_speed(9.0), 2.0);
    }

    #[test]
    fn bad_files_are_errors_and_stop_the_old_track() {
        let dir = TestDir::new();
        let mut playback = AudioPlayback::silent();
        let (chat, message) = ids("a");
        playback.play(chat, message, &clip(&dir, 1.0)).unwrap();
        let junk = save_temp_attachment(dir.path(), b"not audio", "ogg").unwrap();
        let (chat, message) = ids("b");
        let result = playback.play(chat, message, &junk);
        assert!(matches!(result, Err(MediaError::Decode(_))));
        assert_eq!(playback.status(), None);
    }
}
