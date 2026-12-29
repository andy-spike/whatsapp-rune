use super::*;

impl DesktopRuntime {
    pub(super) fn clear_playing(&mut self, s: &mut AppUiState) {
        self.playback.stop();
        if let Some((chat, id)) = self.playing.take() {
            s.finish_view_once_media(&chat, &id);
        }
        self.playing = None;
        self.audio_paused = false;
        s.audio_step(AudioEvent::Stop);
    }

    pub(super) fn sync_playback(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        if s.is_app_lock_locked() {
            let mut changed = false;
            if self.playing.is_some()
                || s.audio.playing_target().is_some()
                || self.playback.status().is_some()
            {
                self.clear_playing(s);
                changed = true;
            }
            changed |= self.clear_recording_preview(s);
            return changed;
        }
        if s.audio.recording.is_active() {
            if self.playing.is_some() || s.audio.playing_target().is_some() {
                self.clear_playing(s);
                return true;
            }
            return false;
        }
        let mut changed = false;
        if (self.audio_speed - s.audio.speed).abs() > 1e-3 {
            self.audio_speed = s.audio.speed;
            if let Err(error) = self.playback.set_speed(self.audio_speed) {
                tracing::warn!(%error, "could not change playback speed");
            }
            changed = true;
        }
        if s.audio.playing_target() != self.playing.as_ref() {
            self.playback.stop();
            self.playing = s.audio.playing_target().cloned();
            self.audio_paused = s.audio.is_paused();
            self.download_requested = None;
            s.audio_step(AudioEvent::RuntimeResetPosition);
        }
        let Some((chat, id)) = self.playing.clone() else {
            return changed;
        };
        let still_valid = s.message(&chat, &id).is_some_and(|m| !m.deleted);
        if !still_valid {
            self.clear_playing(s);
            return true;
        }
        if self.playback.status().is_some()
            && let Some(fraction) = s.audio.take_seek()
        {
            self.playback.seek(fraction);
            changed = true;
        }
        if let Some(status) = self.playback.status() {
            if status.message_id != id || status.chat_id != chat {
                return changed;
            }
            if self.playback.is_ended() {
                if s.autoplay_next_voice(&chat, &id) {
                    s.finish_view_once_media(&chat, &id);
                    self.playback.stop();
                    self.playing = None;
                    self.audio_paused = false;
                    self.download_requested = None;
                    tx.wake_after(PLAYBACK_TICK);
                    return true;
                }
                self.clear_playing(s);
                return true;
            }
            let desired_paused = s.audio.is_paused();
            if desired_paused != self.audio_paused {
                self.audio_paused = desired_paused;
                self.playback.set_paused(self.audio_paused);
            }
            let pos = status.position_secs;
            let progress = if status.duration_secs > 0.0 {
                status.progress.clamp(0.0, 1.0)
            } else {
                let dur = s
                    .message(&chat, &id)
                    .and_then(|m| match &m.kind {
                        MessageKind::Audio { duration_secs, .. } => *duration_secs,
                        MessageKind::Sticker {
                            sound: Some(sound), ..
                        } => sound.duration_secs,
                        _ => None,
                    })
                    .unwrap_or(0) as f32;
                if dur > 0.0 {
                    (pos / dur).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            };
            let ui_changed = (pos as u32) != (s.audio.position_secs() as u32)
                || ((progress * 40.0) as u32) != ((s.audio.progress() * 40.0) as u32);
            s.audio_step(AudioEvent::RuntimeProgress {
                position_secs: pos,
                progress,
            });
            if !self.audio_paused {
                tx.wake_after(PLAYBACK_TICK);
            }
            return changed || ui_changed;
        }
        let source = s.message(&chat, &id).and_then(|m| match &m.kind {
            MessageKind::Audio { media, .. } => {
                Some((media.status.clone(), media.local_path.clone()))
            }
            MessageKind::Sticker {
                media,
                sound: Some(_),
            } => Some((
                media.status.clone(),
                m.kind.sound_path().filter(|p| p.is_file()),
            )),
            _ => None,
        });
        let Some((status, path)) = source else {
            self.clear_playing(s);
            return true;
        };
        match (&status, path) {
            (MediaStatus::Ready, Some(path)) => {
                if let Err(error) = self.playback.play(chat, id, &path) {
                    tracing::warn!(%error, "audio playback failed");
                    self.clear_playing(s);
                    s.push_toast(format!("Couldn't play audio: {error}"), true);
                    return true;
                }
                if let Some(fraction) = s.audio.take_seek() {
                    self.playback.seek(fraction);
                    changed = true;
                }
                self.audio_paused = s.audio.is_paused();
                if self.audio_paused {
                    self.playback.set_paused(true);
                } else {
                    tx.wake_after(PLAYBACK_TICK);
                }
                changed
            }
            (MediaStatus::Downloading(_), _) => changed,
            _ => {
                let target = (chat.clone(), id.clone());
                if self.download_requested.as_ref() != Some(&target) {
                    self.download_requested = Some(target);
                    s.request_media_download(chat, id) || changed
                } else {
                    changed
                }
            }
        }
    }

    fn stop_video_audio(&mut self) -> bool {
        let had_track = self.video_audio_track.take().is_some();
        let had_status = self.video_audio.status().is_some();
        if had_track || had_status {
            self.video_audio.stop();
        }
        had_track || had_status
    }

    pub(super) fn sync_video_audio(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        if s.is_app_lock_locked() || s.audio.recording.is_active() {
            return self.stop_video_audio();
        }
        let Some(status) = s.media.video_playback.status() else {
            return self.stop_video_audio();
        };
        if !status.playing || status.muted || !status.has_audio {
            return self.stop_video_audio();
        }
        let Some(audio_path) = s.media.video_playback.audio_path().map(PathBuf::from) else {
            return self.stop_video_audio();
        };
        let matches = self.video_audio_track.as_ref().is_some_and(|(c, m, p)| {
            c == &status.chat_id && m == &status.message_id && p == &audio_path
        });
        if !matches {
            self.video_audio.stop();
            if let Err(error) = self.video_audio.play(
                status.chat_id.clone(),
                status.message_id.clone(),
                &audio_path,
            ) {
                tracing::warn!(%error, "video audio playback failed");
                self.video_audio_track = None;
                s.media.video_playback.set_muted(true);
                return true;
            }
            self.video_audio_track = Some((
                status.chat_id.clone(),
                status.message_id.clone(),
                audio_path,
            ));
            if status.duration_secs > 0.0 && status.position_secs > 0.0 {
                let progress = (status.position_secs / status.duration_secs).clamp(0.0, 1.0) as f32;
                self.video_audio.seek(progress);
            }
            tx.wake_after(PLAYBACK_TICK);
            return true;
        }
        if self.video_audio.is_ended()
            && status.position_secs + 0.25 < status.duration_secs
            && status.duration_secs > 0.0
        {
            let progress = (status.position_secs / status.duration_secs).clamp(0.0, 1.0) as f32;
            self.video_audio.stop();
            if let Err(error) = self.video_audio.play(
                status.chat_id.clone(),
                status.message_id.clone(),
                &audio_path,
            ) {
                tracing::warn!(%error, "video audio playback failed");
                self.video_audio_track = None;
                s.media.video_playback.set_muted(true);
                return true;
            }
            self.video_audio.seek(progress);
        } else if let Some(audio) = self.video_audio.status()
            && status.duration_secs > 0.0
        {
            let drift = (f64::from(audio.position_secs) - status.position_secs).abs();
            if drift > 0.45 {
                let progress = (status.position_secs / status.duration_secs).clamp(0.0, 1.0) as f32;
                self.video_audio.seek(progress);
            }
        }
        if status.playing {
            tx.wake_after(PLAYBACK_TICK);
        }
        false
    }
}
