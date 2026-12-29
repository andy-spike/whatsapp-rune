use super::*;

impl DesktopRuntime {
    pub(super) fn sync_recording(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        if s.is_app_lock_locked() {
            let mut changed = self.clear_recording_preview(s);
            if self.recorder.is_recording()
                || s.audio.recording.is_active()
                || self.recording_chat.is_some()
                || self.recording_secs != 0
            {
                s.audio_step(AudioEvent::RecordingEnd(VoiceRecordingAction::Cancel));
                changed |= self.finish_recording(s);
                self.recording_chat = None;
                self.recording_secs = 0;
            }
            return changed;
        }
        if self.recorder.is_recording()
            && (!s.runtime.window.is_visible()
                || s.chat.active_chat.id() != self.recording_chat.as_ref())
        {
            s.audio_step(AudioEvent::RecordingEnd(VoiceRecordingAction::Cancel));
            return self.finish_recording(s);
        }
        match (s.audio.recording.is_active(), self.recorder.is_recording()) {
            (true, false) => self.start_recording(s, tx),
            (true, true) => {
                let mut changed = self.sync_recording_pause(s);
                if !s.audio.recording.is_paused() {
                    changed |= self.poll_recording(s, tx);
                }
                if s.audio.recording.is_active() && self.recorder.is_recording() {
                    changed |= self.sync_recording_preview(s, tx);
                }
                changed
            }
            (false, true) => self.finish_recording(s),
            (false, false) => false,
        }
    }

    fn sync_recording_pause(&mut self, s: &mut AppUiState) -> bool {
        let desired = s.audio.recording.is_paused();
        if desired == self.recorder.is_paused() {
            return false;
        }
        if desired {
            if let Err(error) = self.recorder.pause() {
                s.audio_step(AudioEvent::RecordingForcePaused(false));
                s.push_toast(format!("Couldn't pause recording: {error}"), true);
                return true;
            }
            self.clear_recording_preview(s);
            if let Some(chat) = self.recording_chat.clone() {
                s.dispatch(UiCommand::SetTyping {
                    chat,
                    state: PresenceState::Available,
                });
            }
        } else {
            self.clear_recording_preview(s);
            if let Err(error) = self.recorder.resume() {
                s.audio_step(AudioEvent::RecordingForcePaused(true));
                s.push_toast(format!("Couldn't resume recording: {error}"), true);
                return true;
            }
            if let Some(chat) = self.recording_chat.clone() {
                s.dispatch(UiCommand::SetTyping {
                    chat,
                    state: PresenceState::Recording,
                });
            }
        }
        true
    }

    pub(super) fn clear_recording_preview(&mut self, s: &mut AppUiState) -> bool {
        let had = self.preview.status().is_some()
            || self.preview_file.is_some()
            || self.preview_playing
            || s.audio.recording.preview_is_playing()
            || s.audio.recording.preview_progress > 0.0
            || s.audio.recording.preview_position_secs > 0.0;
        if !had {
            return false;
        }
        self.preview.stop();
        self.preview_playing = false;
        if let Some(path) = self.preview_file.take() {
            let _ = std::fs::remove_file(path);
        }
        s.audio_step(AudioEvent::RecordingPreviewReset);
        true
    }

    fn sync_recording_preview(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        if !s.audio.recording.is_paused() {
            return self.clear_recording_preview(s);
        }
        let mut changed = false;
        if !s.audio.recording.preview_is_playing() {
            if self.preview_playing {
                self.preview.set_paused(true);
                self.preview_playing = false;
                if let Some(status) = self.preview.status() {
                    s.audio_step(AudioEvent::RecordingPreviewProgress {
                        position_secs: status.position_secs,
                        progress: status.progress.clamp(0.0, 1.0),
                    });
                }
                changed = true;
            }
            return changed;
        }
        if self.preview_file.is_none() {
            match self.recorder.preview() {
                Ok(Some(preview)) => self.preview_file = Some(preview.path),
                Ok(None) => {
                    s.audio_step(AudioEvent::RecordingPreviewReset);
                    return true;
                }
                Err(error) => {
                    s.audio_step(AudioEvent::RecordingPreviewSetPlaying(false));
                    s.push_toast(format!("Couldn't preview recording: {error}"), true);
                    return true;
                }
            }
        }
        let Some(path) = self.preview_file.clone() else {
            return changed;
        };
        if !self.preview_playing {
            let chat = ChatId::new("__voice_preview__");
            let id = MessageId::new("preview");
            match self.preview.play(chat, id, &path) {
                Ok(()) => {
                    self.preview_playing = true;
                    changed = true;
                }
                Err(error) => {
                    s.audio_step(AudioEvent::RecordingPreviewSetPlaying(false));
                    s.push_toast(format!("Couldn't play the preview: {error}"), true);
                    return true;
                }
            }
        }
        if self.preview.is_ended() {
            let duration = self
                .preview
                .status()
                .map_or(0.0, |status| status.duration_secs);
            self.preview_playing = false;
            s.audio_step(AudioEvent::RecordingPreviewEnded { duration });
            return true;
        }
        if let Some(status) = self.preview.status() {
            let progress = status.progress.clamp(0.0, 1.0);
            if (progress - s.audio.recording.preview_progress).abs() > 0.0001
                || (status.position_secs - s.audio.recording.preview_position_secs).abs() > 0.01
            {
                s.audio_step(AudioEvent::RecordingPreviewProgress {
                    position_secs: status.position_secs,
                    progress,
                });
                changed = true;
            }
        }
        if self.preview_playing {
            tx.wake_after(PLAYBACK_TICK);
        }
        changed
    }

    fn start_recording(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        self.clear_playing(s);
        s.stop_video_playback();
        self.clear_recording_preview(s);
        s.reset_recording_state();
        let Some(chat) = s.chat.active_chat.id_cloned() else {
            s.audio_step(AudioEvent::RecordingStartFailed);
            return true;
        };
        if let Err(error) = self.recorder.start() {
            s.audio_step(AudioEvent::RecordingStartFailed);
            s.push_toast(format!("Couldn't record: {error}"), true);
            return true;
        }
        s.audio.recording.action = VoiceRecordingAction::None;
        s.dispatch(UiCommand::SetTyping {
            chat: chat.clone(),
            state: PresenceState::Recording,
        });
        self.recording_chat = Some(chat);
        self.recording_secs = 0;
        tx.wake_after(RECORDING_TICK);
        true
    }

    fn poll_recording(&mut self, s: &mut AppUiState, tx: &mut Tx) -> bool {
        let mut changed = false;
        if let Some(status) = self.recorder.poll() {
            let paused = status.phase == RecordingPhase::Paused;
            s.audio
                .recording
                .level
                .set(if paused { 0.0 } else { status.level });
            s.audio_step(AudioEvent::RecordingElapsed {
                elapsed_secs: status.elapsed_secs,
            });
            let secs = status.elapsed_secs as u32;
            if secs != self.recording_secs {
                self.recording_secs = secs;
                changed = true;
            }
            if let RecordingPhase::Interrupted(reason) = status.phase {
                let _ = self.recorder.pause();
                self.clear_recording_preview(s);
                if let Some(chat) = self.recording_chat.clone() {
                    s.dispatch(UiCommand::SetTyping {
                        chat,
                        state: PresenceState::Available,
                    });
                }
                s.audio_step(AudioEvent::RecordingInterrupted { reason });
                return true;
            }
        }
        if !s.audio.recording.is_paused() {
            tx.wake_after(RECORDING_TICK);
        }
        changed
    }

    fn finish_recording(&mut self, s: &mut AppUiState) -> bool {
        self.clear_recording_preview(s);
        let view_once = s.audio.recording.view_once;
        s.reset_recording_state();
        let action = s.audio.recording.take_action();
        let chat = self.recording_chat.take();
        s.audio.recording.level.set(0.0);
        s.audio.recording.elapsed_secs = 0.0;
        if let Some(chat) = &chat {
            s.dispatch(UiCommand::SetTyping {
                chat: chat.clone(),
                state: PresenceState::Available,
            });
        }
        match (action, chat) {
            (VoiceRecordingAction::Send, Some(chat)) => {
                if self.recorder.is_paused() {
                    let _ = self.recorder.resume();
                }
                match self.recorder.finish() {
                    Ok(note) => {
                        let (reply_to, reply_chat) = s
                            .composer
                            .take_reply()
                            .map_or((None, None), |q| (Some(q.message_id), q.remote_jid));
                        s.prepare_for_send(&chat);
                        s.dispatch(UiCommand::SendVoiceNote {
                            chat,
                            path: note.path,
                            duration_secs: note.duration_secs,
                            waveform: note.waveform,
                            reply_to,
                            reply_chat,
                            view_once,
                        });
                    }
                    Err(crate::media::MediaError::TooShort) => {
                        s.push_toast("Hold on a little longer to record a voice message", false);
                    }
                    Err(error) => {
                        s.push_toast(format!("Couldn't save the recording: {error}"), true)
                    }
                }
            }
            _ => self.recorder.cancel(),
        }
        true
    }
}
