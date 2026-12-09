//! One-at-a-time voice note and audio playback.

use std::path::{Path, PathBuf};

use rune::{AudioClip, AudioClipPlayer, AudioOutputState, Waker};

use super::Result;
use crate::domain::{ChatId, MessageId};

#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackStatus {
    pub chat_id: ChatId,
    pub message_id: MessageId,
    pub playing: bool,
    pub position_secs: f32,
    pub duration_secs: f32,
    /// `0.0..=1.0`.
    pub progress: f32,
}

struct Track {
    chat_id: ChatId,
    message_id: MessageId,
    path: PathBuf,
    player: AudioClipPlayer,
}

/// Plays one clip at a time. Nothing wakes the UI as the position advances: while
/// [`status`](Self::status) says `playing`, poll it on a timer.
///
/// Headless Rune runs get a silent output automatically. Without a usable audio device,
/// [`play`](Self::play) returns an error.
#[derive(Default)]
pub struct AudioPlayback {
    track: Option<Track>,
    waker: Option<Waker>,
    silent: bool,
}

impl AudioPlayback {
    pub fn new() -> Self {
        Self::default()
    }

    /// Never touches audio hardware: for tests.
    pub fn silent() -> Self {
        Self {
            silent: true,
            ..Self::default()
        }
    }

    /// Wakes the UI when a clip ends or the output device is lost.
    pub fn set_waker(&mut self, waker: Waker) {
        if let Some(track) = &self.track {
            track.player.set_waker(waker.clone());
        }
        self.waker = Some(waker);
    }

    /// Starts `path`, replacing whatever was playing. The same message resumes where it was
    /// (from the start once ended). Decodes on the calling thread.
    pub fn play(&mut self, chat_id: ChatId, message_id: MessageId, path: &Path) -> Result<()> {
        if let Some(track) = &self.track
            && track.chat_id == chat_id
            && track.message_id == message_id
            && track.path == path
            && !matches!(track.player.state(), AudioOutputState::DeviceLost(_))
        {
            track.player.play();
            return Ok(());
        }
        self.stop();
        let clip = AudioClip::from_file(path)?;
        let player = if self.silent {
            AudioClipPlayer::open_silent(clip)?
        } else {
            AudioClipPlayer::open(clip)?
        };
        if let Some(waker) = &self.waker {
            player.set_waker(waker.clone());
        }
        player.play();
        self.track = Some(Track {
            chat_id,
            message_id,
            path: path.to_path_buf(),
            player,
        });
        Ok(())
    }

    /// Returns whether it's playing now. After a lost device the track is dropped, so the next
    /// [`play`](Self::play) reopens the output.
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

    pub fn stop(&mut self) {
        if let Some(track) = self.track.take() {
            track.player.stop();
        }
    }

    /// Jumps to a fraction of the clip, keeping it playing or paused. Non-finite is ignored.
    pub fn seek(&mut self, fraction: f32) {
        if let Some(track) = &self.track
            && fraction.is_finite()
        {
            let total = track.player.total_frames();
            let frame = (f64::from(fraction.clamp(0.0, 1.0)) * total as f64) as u64;
            // An ended player restarts from zero on `play`, discarding the seek.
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
        let rate = f64::from(track.player.sample_rate());
        Some(PlaybackStatus {
            chat_id: track.chat_id.clone(),
            message_id: track.message_id.clone(),
            playing: track.player.is_playing(),
            position_secs: (frame as f64 / rate) as f32,
            duration_secs: track.player.duration().as_secs_f32(),
            progress: (frame as f64 / total as f64) as f32,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::media::MediaError;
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
