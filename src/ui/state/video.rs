use super::*;

impl AppUiState {
    pub fn stop_video_playback(&mut self) {
        self.media.video_playback.stop();
        if self
            .media
            .pending_video_decode
            .pending()
            .is_some_and(|pending| pending.purpose == VideoDecodePurpose::Playback)
        {
            self.media.pending_video_decode.clear();
        }
    }

    pub fn open_view_once_now(&mut self, chat: &ChatId, message_id: &MessageId) {
        let Some(msg) = self.message(chat, message_id).cloned() else {
            return;
        };
        if !msg.view_once || msg.outgoing || msg.deleted || msg.view_once_opened {
            return;
        }
        if !matches!(
            msg.kind,
            MessageKind::Image { .. } | MessageKind::Video { .. } | MessageKind::Audio { .. }
        ) {
            self.push_toast("Open this view-once message on your phone", false);
            return;
        }
        let Some(media) = msg.kind.media() else {
            return;
        };
        let Some(path) = media
            .local_path
            .clone()
            .filter(|path| self.runtime.bridge.is_none() || path.is_file())
        else {
            return;
        };
        if let Some(target) = self.message_mut(chat, message_id) {
            target.view_once_opened = true;
        }
        self.bump_messages_version(chat);
        self.dispatch(UiCommand::MarkViewOnceOpened {
            chat: chat.clone(),
            message_id: message_id.clone(),
        });
        match &msg.kind {
            MessageKind::Image { caption, .. } => {
                let mut state = LightboxState::for_message(&msg, path.clone(), caption.clone());
                if let Some(size) = crate::ui::media::displayed_dimensions(&state.path) {
                    state.natural = Some(size);
                }
                self.open_lightbox(state);
            }
            MessageKind::Video { .. } => {
                let state = VideoLightboxState::for_message(&msg, path);
                self.open_video_lightbox(state);
            }
            MessageKind::Audio { .. } => {
                self.start_playback((chat.clone(), message_id.clone()));
            }
            _ => {}
        }
    }

    pub fn finish_view_once_media(&mut self, chat: &ChatId, message_id: &MessageId) {
        let removed = self.chat.messages.get_mut(chat).and_then(|list| {
            let msg = list.iter_mut().find(|m| &m.id == message_id)?;
            if !msg.view_once || !msg.view_once_opened {
                return None;
            }
            let media = msg.kind.media_mut()?;
            if media.status == MediaStatus::DeletedPermanently
                && media.local_path.is_none()
                && media.thumbnail_path.is_none()
            {
                return None;
            }
            let paths = [media.local_path.take(), media.thumbnail_path.take()];
            media.status = MediaStatus::DeletedPermanently;
            Some(paths)
        });
        let Some(paths) = removed else {
            return;
        };
        self.media.inline_gif_cache.remove_message(chat, message_id);
        self.media
            .inline_gif_attempted
            .retain(|(c, m, _)| !(c == chat && m == message_id));
        self.bump_messages_version(chat);
        if self.runtime.bridge.is_some() {
            self.dispatch(UiCommand::FinishViewOnceMedia {
                chat: chat.clone(),
                message_id: message_id.clone(),
            });
        } else {
            for path in paths.into_iter().flatten() {
                remove_file_async(path);
            }
        }
    }

    fn finish_known_view_once_media(&mut self, chat: &ChatId, message_id: &MessageId) {
        let present = self
            .chat
            .messages
            .get(chat)
            .is_some_and(|list| list.iter().any(|m| &m.id == message_id));
        if present {
            self.finish_view_once_media(chat, message_id);
        } else if self.runtime.bridge.is_some() {
            self.media.inline_gif_cache.remove_message(chat, message_id);
            self.media
                .inline_gif_attempted
                .retain(|(c, m, _)| !(c == chat && m == message_id));
            self.dispatch(UiCommand::FinishViewOnceMedia {
                chat: chat.clone(),
                message_id: message_id.clone(),
            });
        }
    }

    pub fn close_video_lightbox(&mut self) {
        let previous = self.media.video_lightbox.clone_state();
        let effect = self.media.video_lightbox.step(VideoLightboxEvent::Close);
        self.apply_effect(effect);
        self.stop_video_playback();
        if let Some(previous) = previous
            && previous.view_once
        {
            self.finish_known_view_once_media(&previous.chat_id, &previous.message_id);
        }
    }

    pub(crate) fn clear_video_error_for(&mut self, chat_id: &ChatId, message_id: &MessageId) {
        let effect = self
            .media
            .video_lightbox
            .step(VideoLightboxEvent::ClearErrorFor {
                chat: chat_id.clone(),
                message_id: message_id.clone(),
            });
        self.apply_effect(effect);
    }

    pub(crate) fn set_video_error_for(
        &mut self,
        chat_id: &ChatId,
        message_id: &MessageId,
        error: String,
    ) {
        let effect = self
            .media
            .video_lightbox
            .step(VideoLightboxEvent::SetErrorFor {
                chat: chat_id.clone(),
                message_id: message_id.clone(),
                error,
            });
        self.apply_effect(effect);
    }

    pub fn open_video_lightbox(&mut self, state: VideoLightboxState) {
        let previous = self.media.video_lightbox.clone_state();
        if let Some(previous) = previous
            && previous.view_once
            && (&previous.chat_id, &previous.message_id) != (&state.chat_id, &state.message_id)
        {
            self.stop_video_playback();
            self.finish_known_view_once_media(&previous.chat_id, &previous.message_id);
        }
        let chat_id = state.chat_id.clone();
        let message_id = state.message_id.clone();
        let path = state.path.clone();
        let is_gif = state.is_gif;
        let active = self
            .media
            .video_playback
            .is_active_for(&chat_id, &message_id);
        let effect = self
            .media
            .video_lightbox
            .step(VideoLightboxEvent::Open(state));
        self.apply_effect(effect);
        if active {
            self.clear_video_error_for(&chat_id, &message_id);
            if !self.media.video_playback.is_playing() {
                self.media.video_playback.play();
            }
            return;
        }
        self.start_video_playback(chat_id, message_id, path, is_gif);
    }

    pub fn start_video_playback(
        &mut self,
        chat_id: ChatId,
        message_id: MessageId,
        path: PathBuf,
        is_gif: bool,
    ) {
        if self
            .media
            .video_playback
            .is_active_for(&chat_id, &message_id)
        {
            self.media.video_playback.play();
            self.clear_video_error_for(&chat_id, &message_id);
            return;
        }
        if self
            .media
            .pending_video_decode
            .pending()
            .is_some_and(|pending| {
                pending.purpose == VideoDecodePurpose::Playback
                    && pending.job.chat_id == chat_id
                    && pending.job.message_id == message_id
            })
        {
            return;
        }
        self.stop_audio_playback();
        self.media.video_playback.stop();
        if self
            .media
            .pending_video_decode
            .pending()
            .is_some_and(|pending| pending.purpose == VideoDecodePurpose::Playback)
        {
            self.media.pending_video_decode.clear();
        }
        if is_gif
            && let Some(animation) = self.media.inline_gif_cache.animation(&chat_id, &message_id)
        {
            match self.media.video_playback.load_decoded(
                chat_id.clone(),
                message_id.clone(),
                path,
                true,
                animation.frames,
                None,
            ) {
                Ok(()) => {
                    self.media.video_playback.set_muted(true);
                    self.media.video_playback.play();
                    self.clear_video_error_for(&chat_id, &message_id);
                }
                Err(error) => {
                    let message = format!("Couldn't play GIF: {error}");
                    self.push_toast(message.clone(), true);
                    self.set_video_error_for(&chat_id, &message_id, message);
                }
            }
            return;
        }
        let cache_dir = self
            .media
            .media_cache_dir
            .clone()
            .unwrap_or_else(std::env::temp_dir);
        let gif_file = is_gif_file(
            self.message(&chat_id, &message_id)
                .and_then(|msg| msg.kind.media()),
            &path,
        );
        let job = VideoDecodeJob {
            chat_id: chat_id.clone(),
            message_id: message_id.clone(),
            path,
            is_gif,
            gif_file,
            cache_dir,
            max_dim: if is_gif || gif_file {
                GIF_MAX_DIM
            } else {
                VIDEO_PREVIEW_MAX_DIM
            },
            max_frames: GIF_MAX_FRAMES,
            fps: VIDEO_PREVIEW_FPS,
            max_secs: VIDEO_PREVIEW_MAX_SECS,
            extract_audio: !is_gif,
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let waker = self
            .media
            .video_waker
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(|| {}));
        match crate::media::spawn_video_decode(waker, job.clone(), tx) {
            Ok(()) => {
                self.media.pending_video_decode.start(PendingVideoDecode {
                    purpose: VideoDecodePurpose::Playback,
                    job,
                    rx,
                });
                self.clear_video_error_for(&chat_id, &message_id);
            }
            Err(error) => {
                let message = format!("Couldn't play video: {error}");
                self.push_toast(message.clone(), true);
                self.set_video_error_for(&chat_id, &message_id, message);
            }
        }
    }

    pub fn toggle_inline_video(
        &mut self,
        chat_id: ChatId,
        message_id: MessageId,
        path: PathBuf,
        is_gif: bool,
    ) {
        if self
            .media
            .video_playback
            .is_active_for(&chat_id, &message_id)
        {
            self.media.video_playback.toggle_play();
            return;
        }
        self.start_video_playback(chat_id, message_id, path, is_gif);
    }

    pub fn toggle_video_lightbox_playback(&mut self) {
        let Some(lightbox) = self.media.video_lightbox.clone_state() else {
            return;
        };
        if self
            .media
            .video_playback
            .is_active_for(&lightbox.chat_id, &lightbox.message_id)
        {
            self.media.video_playback.toggle_play();
            return;
        }
        let loading_same = self
            .media
            .pending_video_decode
            .pending()
            .is_some_and(|pending| {
                pending.purpose == VideoDecodePurpose::Playback
                    && pending.job.chat_id == lightbox.chat_id
                    && pending.job.message_id == lightbox.message_id
            });
        if loading_same && lightbox.error.is_none() {
            return;
        }
        self.start_video_playback(
            lightbox.chat_id,
            lightbox.message_id,
            lightbox.path,
            lightbox.is_gif,
        );
    }

    pub fn toggle_video_mute(&mut self) {
        if self.media.video_playback.status().is_some() {
            self.media.video_playback.toggle_mute();
        }
    }

    pub fn seek_video(&mut self, fraction: f32) {
        self.media.video_playback.seek(fraction);
    }

    pub fn video_is_loading(&self, chat_id: &ChatId, message_id: &MessageId) -> bool {
        self.media
            .pending_video_decode
            .pending()
            .is_some_and(|pending| {
                pending.purpose == VideoDecodePurpose::Playback
                    && &pending.job.chat_id == chat_id
                    && &pending.job.message_id == message_id
            })
    }

    pub fn video_lightbox_error(&self) -> Option<&str> {
        self.media
            .video_lightbox
            .state()
            .and_then(|lightbox| lightbox.error.as_deref())
    }

    pub(crate) fn apply_video_decode(
        &mut self,
        purpose: VideoDecodePurpose,
        outcome: VideoDecodeOutcome,
    ) -> bool {
        let chat_id = outcome.job.chat_id.clone();
        let message_id = outcome.job.message_id.clone();
        let path = outcome.job.path.clone();
        let job_is_gif = outcome.job.is_gif;
        match outcome.result {
            Ok(DecodedMedia::Animation(animation)) => {
                let first_frame = animation
                    .frames
                    .first()
                    .and_then(|frame| self.media.video_playback.image_for_frame(frame));
                let frames = animation.frames.clone();
                self.media.inline_gif_cache.insert(
                    chat_id.clone(),
                    message_id.clone(),
                    animation,
                    first_frame,
                );
                if purpose == VideoDecodePurpose::Playback {
                    match self.media.video_playback.load_decoded(
                        chat_id.clone(),
                        message_id.clone(),
                        path,
                        job_is_gif,
                        frames,
                        None,
                    ) {
                        Ok(()) => {
                            self.media.video_playback.set_muted(job_is_gif);
                            self.media.video_playback.play();
                            self.clear_video_error_for(&chat_id, &message_id);
                        }
                        Err(error) => {
                            let message = format!("Couldn't play GIF: {error}");
                            self.push_toast(message.clone(), true);
                            self.set_video_error_for(&chat_id, &message_id, message);
                        }
                    }
                }
                true
            }
            Ok(DecodedMedia::Video(video)) if job_is_gif => {
                let width = video.width;
                let height = video.height;
                let total_duration_secs = video.duration_secs;
                let (frames, audio) = video.into_parts();
                if let Some(audio) = audio {
                    remove_file_async(audio);
                }
                let animation = DecodedAnimation {
                    width,
                    height,
                    frames,
                    total_duration_secs,
                };
                let first_frame = animation
                    .frames
                    .first()
                    .and_then(|frame| self.media.video_playback.image_for_frame(frame));
                let playback_frames = if purpose == VideoDecodePurpose::Playback {
                    animation.frames.clone()
                } else {
                    Vec::new()
                };
                self.media.inline_gif_cache.insert(
                    chat_id.clone(),
                    message_id.clone(),
                    animation,
                    first_frame,
                );
                if purpose == VideoDecodePurpose::Playback {
                    match self.media.video_playback.load_decoded(
                        chat_id.clone(),
                        message_id.clone(),
                        path,
                        true,
                        playback_frames,
                        None,
                    ) {
                        Ok(()) => {
                            self.media.video_playback.set_muted(true);
                            self.media.video_playback.play();
                            self.clear_video_error_for(&chat_id, &message_id);
                        }
                        Err(error) => {
                            let message = format!("Couldn't play GIF: {error}");
                            self.push_toast(message.clone(), true);
                            self.set_video_error_for(&chat_id, &message_id, message);
                        }
                    }
                }
                true
            }
            Ok(DecodedMedia::Video(video)) => {
                if purpose != VideoDecodePurpose::Playback {
                    return false;
                }
                let has_audio = video.audio_path.is_some();
                let (frames, audio) = video.into_parts();
                match self.media.video_playback.load_decoded(
                    chat_id.clone(),
                    message_id.clone(),
                    path,
                    false,
                    frames,
                    audio,
                ) {
                    Ok(()) => {
                        self.media.video_playback.set_muted(!has_audio);
                        self.media.video_playback.play();
                        self.clear_video_error_for(&chat_id, &message_id);
                        true
                    }
                    Err(error) => {
                        let message = format!("Couldn't play video: {error}");
                        self.push_toast(message.clone(), true);
                        self.set_video_error_for(&chat_id, &message_id, message);
                        true
                    }
                }
            }
            Err(error) => {
                if purpose == VideoDecodePurpose::Playback {
                    let message = format!("Couldn't play video: {error}");
                    self.push_toast(message.clone(), true);
                    self.set_video_error_for(&chat_id, &message_id, message);
                    true
                } else {
                    tracing::debug!(%error, "could not decode media preview");
                    false
                }
            }
        }
    }

    pub(crate) fn poll_video_decode(&mut self) -> bool {
        let state = match self.media.pending_video_decode.pending() {
            None => return false,
            Some(pending) => pending.rx.try_recv(),
        };
        match state {
            Ok(outcome) => {
                let Some(pending) = self.media.pending_video_decode.take() else {
                    return false;
                };
                self.apply_video_decode(pending.purpose, outcome)
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                let Some(pending) = self.media.pending_video_decode.take() else {
                    return false;
                };
                if pending.purpose == VideoDecodePurpose::Playback {
                    let message = "Couldn't play video: decoding stopped".to_owned();
                    self.push_toast(message.clone(), true);
                    self.set_video_error_for(
                        &pending.job.chat_id,
                        &pending.job.message_id,
                        message,
                    );
                    true
                } else {
                    false
                }
            }
        }
    }

    pub(crate) fn schedule_gif_prefetch(&mut self) -> bool {
        if self.media.pending_video_decode.is_active() {
            return false;
        }
        let Some(chat_id) = self.chat.active_chat.id_cloned() else {
            return false;
        };
        let candidate = {
            let Some(messages) = self.chat.messages.get(&chat_id) else {
                return false;
            };
            messages.iter().find_map(|msg| {
                if msg.deleted || msg.view_once || !msg.kind.is_gif() {
                    return None;
                }
                let media = msg.kind.media()?;
                if media.status != MediaStatus::Ready {
                    return None;
                }
                let path = media.local_path.as_ref()?.clone();
                if !path.is_file() {
                    return None;
                }
                if self.media.inline_gif_cache.contains(&chat_id, &msg.id)
                    || self.media.inline_gif_attempted.contains(&(
                        chat_id.clone(),
                        msg.id.clone(),
                        path.clone(),
                    ))
                    || self.media.video_playback.is_active_for(&chat_id, &msg.id)
                {
                    return None;
                }
                let gif_file = is_gif_file(Some(media), &path);
                Some((msg.id.clone(), path, gif_file))
            })
        };
        let Some((message_id, path, gif_file)) = candidate else {
            return false;
        };
        self.media
            .inline_gif_attempted
            .insert((chat_id.clone(), message_id.clone(), path.clone()));
        let cache_dir = self
            .media
            .media_cache_dir
            .clone()
            .unwrap_or_else(std::env::temp_dir);
        let job = VideoDecodeJob {
            chat_id: chat_id.clone(),
            message_id: message_id.clone(),
            path,
            is_gif: true,
            gif_file,
            cache_dir,
            max_dim: GIF_MAX_DIM,
            max_frames: GIF_MAX_FRAMES,
            fps: VIDEO_PREVIEW_FPS,
            max_secs: VIDEO_PREVIEW_MAX_SECS,
            extract_audio: false,
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let waker = self
            .media
            .video_waker
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(|| {}));
        match crate::media::spawn_video_decode(waker, job.clone(), tx) {
            Ok(()) => {
                self.media.pending_video_decode.start(PendingVideoDecode {
                    purpose: VideoDecodePurpose::GifPreview,
                    job,
                    rx,
                });
                true
            }
            Err(error) => {
                tracing::debug!(%error, "could not start GIF preview decode");
                false
            }
        }
    }

    pub fn poll_video_playback(&mut self, now: f64, tx: &mut Tx) -> bool {
        let mut changed = self.poll_video_decode();
        changed |= self.schedule_gif_prefetch();
        if self.media.video_playback.is_playing() {
            let advance = self.media.video_playback.advance(now);
            changed |= advance.frame_changed || advance.finished;
            if let Some(delay) = advance.next_wake_delay {
                tx.wake_at_key(VIDEO_WAKE_KEY, now + delay);
            } else {
                tx.cancel_wake(VIDEO_WAKE_KEY);
            }
        } else {
            tx.cancel_wake(VIDEO_WAKE_KEY);
        }
        changed
    }
}
