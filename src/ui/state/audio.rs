use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VoiceRecordingAction {
    #[default]
    None,
    Send,
    Cancel,
}

pub const AUDIO_SPEEDS: [f32; 3] = [1.0, 1.5, 2.0];

pub fn next_audio_speed(current: f32) -> f32 {
    let index = AUDIO_SPEEDS
        .iter()
        .position(|speed| (speed - current).abs() < 0.01)
        .unwrap_or(0);
    AUDIO_SPEEDS[(index + 1) % AUDIO_SPEEDS.len()]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaybackStatus {
    #[default]
    Playing,
    Paused,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SeekState {
    #[default]
    None,
    Pending(f32),
}

impl SeekState {
    pub fn take(&mut self) -> Option<f32> {
        match std::mem::take(self) {
            Self::None => None,
            Self::Pending(fraction) => Some(fraction),
        }
    }
}

#[derive(Default)]
pub enum PlaybackState {
    #[default]
    Idle,
    Active {
        target: (ChatId, MessageId),
        status: PlaybackStatus,
        position_secs: f32,
        progress: f32,
        seek: SeekState,
    },
}

impl PlaybackState {
    pub fn target(&self) -> Option<&(ChatId, MessageId)> {
        match self {
            Self::Idle => None,
            Self::Active { target, .. } => Some(target),
        }
    }

    pub fn is_paused(&self) -> bool {
        matches!(
            self,
            Self::Active {
                status: PlaybackStatus::Paused,
                ..
            }
        )
    }

    pub fn position_secs(&self) -> f32 {
        match self {
            Self::Active { position_secs, .. } => *position_secs,
            Self::Idle => 0.0,
        }
    }

    pub fn progress(&self) -> f32 {
        match self {
            Self::Active { progress, .. } => *progress,
            Self::Idle => 0.0,
        }
    }

    pub fn take_seek(&mut self) -> Option<f32> {
        match self {
            Self::Active { seek, .. } => seek.take(),
            Self::Idle => None,
        }
    }
}

#[derive(Default)]
pub enum PendingPlayback {
    #[default]
    None,
    Waiting {
        chat: ChatId,
        message_id: MessageId,
    },
}

impl PendingPlayback {
    pub fn matches(&self, chat: &ChatId, message_id: &MessageId) -> bool {
        matches!(
            self,
            Self::Waiting {
                chat: pending_chat,
                message_id: pending_message,
            } if pending_chat == chat && pending_message == message_id
        )
    }

    pub fn is_waiting(&self) -> bool {
        matches!(self, Self::Waiting { .. })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RecordingPhase {
    #[default]
    Idle,
    Recording,
    Paused,
}

impl RecordingPhase {
    pub fn is_active(self) -> bool {
        !matches!(self, Self::Idle)
    }

    pub fn is_paused(self) -> bool {
        matches!(self, Self::Paused)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewPhase {
    #[default]
    Stopped,
    Playing,
}

impl PreviewPhase {
    pub fn is_playing(self) -> bool {
        matches!(self, Self::Playing)
    }
}

pub struct RecordingState {
    pub phase: RecordingPhase,
    pub elapsed_secs: f32,
    pub level: Live<f32>,
    pub preview: PreviewPhase,
    pub preview_position_secs: f32,
    pub preview_progress: f32,
    pub action: VoiceRecordingAction,
    pub view_once: bool,
}

impl Default for RecordingState {
    fn default() -> Self {
        Self {
            phase: RecordingPhase::Idle,
            elapsed_secs: 0.0,
            level: Live::new(0.0),
            preview: PreviewPhase::Stopped,
            preview_position_secs: 0.0,
            preview_progress: 0.0,
            action: VoiceRecordingAction::None,
            view_once: false,
        }
    }
}

impl RecordingState {
    pub fn is_active(&self) -> bool {
        self.phase.is_active()
    }

    pub fn is_paused(&self) -> bool {
        self.phase.is_paused()
    }

    pub fn preview_is_playing(&self) -> bool {
        self.preview.is_playing()
    }

    fn reset_preview(&mut self) -> bool {
        let changed = self.preview.is_playing()
            || self.preview_position_secs != 0.0
            || self.preview_progress != 0.0;
        self.preview = PreviewPhase::Stopped;
        self.preview_position_secs = 0.0;
        self.preview_progress = 0.0;
        changed
    }

    pub fn take_action(&mut self) -> VoiceRecordingAction {
        std::mem::take(&mut self.action)
    }
}

pub enum AudioEvent {
    StartPlayback {
        target: (ChatId, MessageId),
    },
    TogglePause,
    Stop,
    Seek {
        fraction: f32,
        duration_secs: Option<f32>,
    },
    CycleSpeed,
    RuntimeResetPosition,
    RuntimeProgress {
        position_secs: f32,
        progress: f32,
    },
    SetPendingPlayback {
        chat: ChatId,
        message_id: MessageId,
    },
    ClearPendingPlayback,
    RecordingRequestStart,
    RecordingStartFailed,
    RecordingToggleViewOnce,
    RecordingPauseRequest,
    RecordingResumeRequest,
    RecordingForcePaused(bool),
    RecordingReset,
    RecordingEnd(VoiceRecordingAction),
    RecordingCancel {
        notify: bool,
    },
    RecordingPreviewToggle,
    RecordingPreviewReset,
    RecordingPreviewSetPlaying(bool),
    RecordingPreviewProgress {
        position_secs: f32,
        progress: f32,
    },
    RecordingPreviewEnded {
        duration: f32,
    },
    RecordingElapsed {
        elapsed_secs: f32,
    },
    RecordingInterrupted {
        reason: String,
    },
}

pub struct AudioState {
    pub playback: PlaybackState,
    pub pending: PendingPlayback,
    pub speed: f32,
    pub recording: RecordingState,
}

impl Default for AudioState {
    fn default() -> Self {
        Self {
            playback: PlaybackState::default(),
            pending: PendingPlayback::default(),
            speed: 1.0,
            recording: RecordingState::default(),
        }
    }
}

impl AudioState {
    pub fn playing_target(&self) -> Option<&(ChatId, MessageId)> {
        self.playback.target()
    }

    pub fn is_playing_target(&self, chat: &ChatId, message_id: &MessageId) -> bool {
        self.playback
            .target()
            .is_some_and(|(c, m)| c == chat && m == message_id)
    }

    pub fn is_paused(&self) -> bool {
        self.playback.is_paused()
    }

    pub fn position_secs(&self) -> f32 {
        self.playback.position_secs()
    }

    pub fn progress(&self) -> f32 {
        self.playback.progress()
    }

    pub fn take_seek(&mut self) -> Option<f32> {
        self.playback.take_seek()
    }

    pub fn rebind_chat(&mut self, from: &ChatId, into: &ChatId) {
        if let PlaybackState::Active { target, .. } = &mut self.playback
            && &target.0 == from
        {
            target.0 = into.clone();
        }
        if let PendingPlayback::Waiting { chat, .. } = &mut self.pending
            && chat == from
        {
            *chat = into.clone();
        }
    }

    pub fn step(&mut self, event: AudioEvent) -> Effect {
        match event {
            AudioEvent::StartPlayback { target } => {
                self.playback = PlaybackState::Active {
                    target,
                    status: PlaybackStatus::Playing,
                    position_secs: 0.0,
                    progress: 0.0,
                    seek: SeekState::None,
                };
                Effect::changed(true)
            }
            AudioEvent::TogglePause => {
                if let PlaybackState::Active { status, .. } = &mut self.playback {
                    *status = match *status {
                        PlaybackStatus::Playing => PlaybackStatus::Paused,
                        PlaybackStatus::Paused => PlaybackStatus::Playing,
                    };
                    return Effect::changed(true);
                }
                Effect::none()
            }
            AudioEvent::Stop => {
                let changed = !matches!(self.playback, PlaybackState::Idle);
                self.playback = PlaybackState::Idle;
                Effect::changed(changed)
            }
            AudioEvent::Seek {
                fraction,
                duration_secs,
            } => {
                if let PlaybackState::Active {
                    position_secs,
                    progress,
                    seek,
                    ..
                } = &mut self.playback
                {
                    *progress = fraction;
                    *position_secs = fraction * duration_secs.unwrap_or(0.0);
                    *seek = SeekState::Pending(fraction);
                    return Effect::changed(true);
                }
                Effect::none()
            }
            AudioEvent::CycleSpeed => {
                self.speed = next_audio_speed(self.speed);
                Effect::changed(true)
            }
            AudioEvent::RuntimeResetPosition => {
                if let PlaybackState::Active {
                    position_secs,
                    progress,
                    ..
                } = &mut self.playback
                {
                    let changed = *position_secs != 0.0 || *progress != 0.0;
                    *position_secs = 0.0;
                    *progress = 0.0;
                    return Effect::changed(changed);
                }
                Effect::none()
            }
            AudioEvent::RuntimeProgress {
                position_secs,
                progress,
            } => {
                if let PlaybackState::Active {
                    position_secs: current_position,
                    progress: current_progress,
                    ..
                } = &mut self.playback
                {
                    let changed =
                        *current_position != position_secs || *current_progress != progress;
                    *current_position = position_secs;
                    *current_progress = progress;
                    return Effect::changed(changed);
                }
                Effect::none()
            }
            AudioEvent::SetPendingPlayback { chat, message_id } => {
                self.pending = PendingPlayback::Waiting { chat, message_id };
                Effect::changed(true)
            }
            AudioEvent::ClearPendingPlayback => {
                let changed = self.pending.is_waiting();
                self.pending = PendingPlayback::None;
                Effect::changed(changed)
            }
            AudioEvent::RecordingRequestStart => {
                self.recording.phase = RecordingPhase::Recording;
                self.recording.elapsed_secs = 0.0;
                self.recording.preview = PreviewPhase::Stopped;
                self.recording.preview_position_secs = 0.0;
                self.recording.preview_progress = 0.0;
                self.recording.action = VoiceRecordingAction::None;
                self.recording.view_once = false;
                Effect::changed(true)
            }
            AudioEvent::RecordingStartFailed => {
                let changed = self.recording.phase.is_active();
                self.recording.phase = RecordingPhase::Idle;
                self.recording.view_once = false;
                Effect::changed(changed)
            }
            AudioEvent::RecordingToggleViewOnce => {
                if !self.recording.phase.is_active() {
                    return Effect::none();
                }
                self.recording.view_once = !self.recording.view_once;
                Effect::changed(true)
            }
            AudioEvent::RecordingPauseRequest => {
                if self.recording.phase != RecordingPhase::Recording {
                    return Effect::none();
                }
                self.recording.phase = RecordingPhase::Paused;
                self.recording.preview = PreviewPhase::Stopped;
                self.recording.preview_position_secs = 0.0;
                self.recording.preview_progress = 0.0;
                Effect::changed(true)
            }
            AudioEvent::RecordingResumeRequest => {
                if self.recording.phase != RecordingPhase::Paused {
                    return Effect::none();
                }
                self.recording.phase = RecordingPhase::Recording;
                self.recording.preview = PreviewPhase::Stopped;
                Effect::changed(true)
            }
            AudioEvent::RecordingForcePaused(paused) => {
                if !self.recording.phase.is_active() {
                    return Effect::none();
                }
                let next = if paused {
                    RecordingPhase::Paused
                } else {
                    RecordingPhase::Recording
                };
                let changed = self.recording.phase != next;
                self.recording.phase = next;
                Effect::changed(changed)
            }
            AudioEvent::RecordingReset => {
                let phase_changed = self.recording.phase == RecordingPhase::Paused;
                if phase_changed {
                    self.recording.phase = RecordingPhase::Recording;
                }
                let preview_changed = self.recording.reset_preview();
                let view_once_changed = self.recording.view_once;
                self.recording.view_once = false;
                Effect::changed(phase_changed || preview_changed || view_once_changed)
            }
            AudioEvent::RecordingEnd(action) => {
                self.recording.phase = RecordingPhase::Idle;
                self.recording.action = action;
                self.recording.elapsed_secs = 0.0;
                self.recording.level.set(0.0);
                self.recording.preview = PreviewPhase::Stopped;
                self.recording.preview_position_secs = 0.0;
                self.recording.preview_progress = 0.0;
                Effect::changed(true)
            }
            AudioEvent::RecordingCancel { notify } => {
                if !self.recording.phase.is_active() {
                    return Effect::none();
                }
                self.recording.phase = RecordingPhase::Idle;
                self.recording.action = VoiceRecordingAction::Cancel;
                self.recording.preview = PreviewPhase::Stopped;
                self.recording.preview_position_secs = 0.0;
                self.recording.preview_progress = 0.0;
                self.recording.view_once = false;
                let mut effect = Effect::changed(true);
                if notify {
                    effect.sides.push(SideEffect::Toast {
                        message: "Voice recording cancelled".to_owned(),
                        is_error: false,
                    });
                }
                effect
            }
            AudioEvent::RecordingPreviewToggle => {
                if self.recording.phase != RecordingPhase::Paused {
                    return Effect::none();
                }
                if self.recording.preview.is_playing() {
                    self.recording.preview = PreviewPhase::Stopped;
                } else {
                    if self.recording.preview_progress >= 0.999 {
                        self.recording.preview_progress = 0.0;
                        self.recording.preview_position_secs = 0.0;
                    }
                    self.recording.preview = PreviewPhase::Playing;
                }
                Effect::changed(true)
            }
            AudioEvent::RecordingPreviewReset => Effect::changed(self.recording.reset_preview()),
            AudioEvent::RecordingPreviewSetPlaying(playing) => {
                let next = if playing {
                    PreviewPhase::Playing
                } else {
                    PreviewPhase::Stopped
                };
                let changed = self.recording.preview != next;
                self.recording.preview = next;
                Effect::changed(changed)
            }
            AudioEvent::RecordingPreviewProgress {
                position_secs,
                progress,
            } => {
                let changed = (self.recording.preview_progress - progress).abs() > 0.0001
                    || (self.recording.preview_position_secs - position_secs).abs() > 0.01;
                self.recording.preview_progress = progress;
                self.recording.preview_position_secs = position_secs;
                Effect::changed(changed)
            }
            AudioEvent::RecordingPreviewEnded { duration } => {
                self.recording.preview = PreviewPhase::Stopped;
                self.recording.preview_position_secs = duration;
                self.recording.preview_progress = 1.0;
                Effect::changed(true)
            }
            AudioEvent::RecordingElapsed { elapsed_secs } => {
                let changed = self.recording.elapsed_secs != elapsed_secs;
                self.recording.elapsed_secs = elapsed_secs;
                Effect::changed(changed)
            }
            AudioEvent::RecordingInterrupted { reason } => {
                if self.recording.phase != RecordingPhase::Recording {
                    return Effect::none();
                }
                self.recording.phase = RecordingPhase::Paused;
                self.recording.action = VoiceRecordingAction::None;
                self.recording.level.set(0.0);
                self.recording.preview = PreviewPhase::Stopped;
                self.recording.preview_position_secs = 0.0;
                self.recording.preview_progress = 0.0;
                Effect::changed(true).toast(format!("Recording stopped: {reason}"), true)
            }
        }
    }
}

impl AppUiState {
    pub fn audio_step(&mut self, event: AudioEvent) -> bool {
        let effect = self.audio.step(event);
        self.apply_effect(effect)
    }

    pub fn start_playback(&mut self, target: (ChatId, MessageId)) {
        let (chat, id) = (target.0.clone(), target.1.clone());
        if self
            .message(&chat, &id)
            .is_some_and(|m| m.view_once && !m.view_once_opened)
        {
            return;
        }
        if let Some((prev_chat, prev_id)) = self.audio.playing_target().cloned()
            && (&prev_chat, &prev_id) != (&chat, &id)
        {
            self.finish_view_once_media(&prev_chat, &prev_id);
        }
        let notify_played = self.message(&chat, &id).is_some_and(|msg| {
            !msg.outgoing
                && !msg.deleted
                && matches!(msg.kind, MessageKind::Audio { ptt: true, .. })
        });
        let mut effect = self.audio.step(AudioEvent::StartPlayback { target });
        if notify_played {
            effect
                .sides
                .push(SideEffect::Command(UiCommand::MarkAudioPlayed {
                    chat,
                    message_id: id,
                }));
        }
        self.apply_effect(effect);
    }

    pub fn seek_audio(&mut self, fraction: f32) {
        if !fraction.is_finite() || self.audio.playing_target().is_none() {
            return;
        }
        let fraction = fraction.clamp(0.0, 1.0);
        let duration = self
            .audio
            .playing_target()
            .and_then(|(chat, id)| {
                self.message(chat, id).map(|msg| match &msg.kind {
                    MessageKind::Audio { duration_secs, .. } => duration_secs.map(|s| s as f32),
                    MessageKind::Sticker {
                        sound: Some(sound), ..
                    } => sound.duration_secs.map(|s| s as f32),
                    _ => None,
                })
            })
            .flatten();
        self.audio_step(AudioEvent::Seek {
            fraction,
            duration_secs: duration,
        });
    }

    pub fn cycle_audio_speed(&mut self) {
        self.audio_step(AudioEvent::CycleSpeed);
    }

    pub fn toggle_audio_playback(&mut self, target: (ChatId, MessageId)) {
        self.audio_step(AudioEvent::ClearPendingPlayback);
        if self.audio.playing_target() == Some(&target) {
            self.audio_step(AudioEvent::TogglePause);
        } else {
            self.start_playback(target);
        }
    }

    pub fn autoplay_next_voice(&mut self, chat: &ChatId, current: &MessageId) -> bool {
        if self.chat.active_chat.id() != Some(chat) {
            return false;
        }
        let Some(messages) = self.chat.messages.get(chat) else {
            return false;
        };
        let Some(index) = messages.iter().position(|msg| &msg.id == current) else {
            return false;
        };
        let Some(current_msg) = messages.get(index) else {
            return false;
        };
        if current_msg.deleted
            || current_msg.view_once
            || !matches!(current_msg.kind, MessageKind::Audio { ptt: true, .. })
        {
            return false;
        }
        let Some(next) = messages.get(index + 1) else {
            return false;
        };
        if next.deleted
            || next.view_once
            || next.sender_id != current_msg.sender_id
            || next.outgoing != current_msg.outgoing
        {
            return false;
        }
        let MessageKind::Audio {
            media, ptt: true, ..
        } = &next.kind
        else {
            return false;
        };
        let next_id = next.id.clone();
        let status = media.status.clone();
        let playable = status == MediaStatus::Ready
            && (self.runtime.bridge.is_none()
                || media.local_path.as_ref().is_some_and(|path| path.is_file()));
        let auto_download = match status {
            MediaStatus::NotDownloaded => self.settings.should_auto_download(&next.kind),
            MediaStatus::Downloading(_) => true,
            _ => false,
        };
        if !playable && !auto_download {
            return false;
        }
        self.audio_step(AudioEvent::Stop);
        if playable {
            self.start_playback((chat.clone(), next_id));
        } else {
            self.download_and_play(chat.clone(), next_id);
        }
        true
    }

    pub fn download_and_play(&mut self, chat: ChatId, message_id: MessageId) {
        if self
            .message(&chat, &message_id)
            .is_some_and(|m| m.view_once && !m.view_once_opened)
        {
            return;
        }
        self.audio_step(AudioEvent::SetPendingPlayback {
            chat: chat.clone(),
            message_id: message_id.clone(),
        });
        self.request_media_download(chat, message_id);
    }

    pub fn stop_audio_playback(&mut self) {
        let previous = self.audio.playing_target().cloned();
        self.audio_step(AudioEvent::Stop);
        if let Some((chat, id)) = previous {
            self.finish_view_once_media(&chat, &id);
        }
    }

    pub fn reset_recording_state(&mut self) {
        self.audio_step(AudioEvent::RecordingReset);
    }

    pub fn cancel_voice_recording(&mut self, notify: bool) -> bool {
        if !self.audio.recording.is_active() {
            return false;
        }
        self.audio_step(AudioEvent::RecordingCancel { notify })
    }
}
