use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusPostTab {
    #[default]
    Text,
    Media,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum StatusAudienceSyncState {
    #[default]
    Unknown,
    Loading,
    Known(StatusAudience),
}

impl StatusAudienceSyncState {
    pub fn known(&self) -> Option<&StatusAudience> {
        match self {
            Self::Known(audience) => Some(audience),
            _ => None,
        }
    }
}

pub struct StatusPostDialogState {
    pub tab: StatusPostTab,
    pub text_input: TextEdit,
    pub background_argb: u32,
    pub font: i32,
    pub media_path: Option<PathBuf>,
    pub caption_input: TextEdit,
    pub audience_choice: StatusAudienceChoice,
    pub audience_query: TextEdit,
}

impl StatusPostDialogState {
    pub fn effective_audience(
        &self,
        sync: &StatusAudienceSyncState,
    ) -> Option<StatusAudience> {
        match &self.audience_choice {
            StatusAudienceChoice::PhoneSetting => sync.known().cloned(),
            StatusAudienceChoice::Custom(audience) => Some(audience.clone()),
        }
    }

    pub fn audience_ready(&self, sync: &StatusAudienceSyncState) -> bool {
        match &self.audience_choice {
            StatusAudienceChoice::PhoneSetting => sync.known().is_some(),
            StatusAudienceChoice::Custom(audience) => {
                audience.mode == StatusAudienceMode::Contacts || !audience.users.is_empty()
            }
        }
    }

    pub fn edit_custom_audience(
        &mut self,
        sync: &StatusAudienceSyncState,
        change: impl FnOnce(&mut StatusAudience),
    ) {
        let mut audience = self.effective_audience(sync).unwrap_or_default();
        change(&mut audience);
        self.audience_choice = StatusAudienceChoice::Custom(audience);
    }
}

pub struct StatusViewersDialogState {
    pub status_id: MessageId,
    pub viewers: Vec<StatusViewerEntry>,
    pub load: LoadState,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusViewerPlayback {
    #[default]
    Playing,
    Paused,
}

impl StatusViewerPlayback {
    pub fn is_paused(self) -> bool {
        matches!(self, Self::Paused)
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Playing => Self::Paused,
            Self::Paused => Self::Playing,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ViewerClock {
    #[default]
    Unset,
    At(f64),
}

impl ViewerClock {
    pub fn get(self) -> Option<f64> {
        match self {
            Self::Unset => None,
            Self::At(tick) => Some(tick),
        }
    }

    pub fn at(self, tick: f64) -> Self {
        Self::At(tick)
    }

    pub fn clear(&mut self) {
        *self = Self::Unset;
    }
}

pub struct StatusViewerState {
    pub author: UserId,
    pub item_index: usize,
    pub playback: StatusViewerPlayback,
    pub reply_input: TextEdit,
}

pub enum StatusViewerEvent {
    ShowItem { index: usize },
    ShowAuthor { author: UserId, item_index: usize },
    TogglePlayback,
}

impl StatusViewerState {
    pub fn step(&mut self, event: StatusViewerEvent) -> Effect {
        match event {
            StatusViewerEvent::ShowItem { index } => {
                let changed = self.item_index != index || !self.reply_input.text.is_empty();
                self.item_index = index;
                self.reply_input = TextEdit::default();
                Effect::changed(changed)
            }
            StatusViewerEvent::ShowAuthor { author, item_index } => {
                let changed = self.author != author
                    || self.item_index != item_index
                    || !self.reply_input.text.is_empty();
                self.author = author;
                self.item_index = item_index;
                self.reply_input = TextEdit::default();
                Effect::changed(changed)
            }
            StatusViewerEvent::TogglePlayback => {
                self.playback = self.playback.toggle();
                Effect::changed(true)
            }
        }
    }
}

impl AppUiState {
    pub fn status_unviewed_count(&self) -> usize {
        self.status
            .statuses
            .iter()
            .filter(|group| !group.is_own && !group.muted)
            .map(|group| group.unviewed_count)
            .sum()
    }

    pub fn current_status(&self) -> Option<(&StatusAuthorGroup, &StatusItem)> {
        let viewer = self.status.status_viewer.as_ref()?;
        let group = self
            .status
            .statuses
            .iter()
            .find(|group| group.author == viewer.author)?;
        let item = group.items.get(viewer.item_index)?;
        Some((group, item))
    }

    pub fn status_viewer_duration(&self) -> f64 {
        match self.current_status().map(|(_, item)| &item.content) {
            Some(StatusContent::Text { .. }) => STATUS_VIEWER_TEXT_SECS,
            Some(StatusContent::Image { .. }) => STATUS_VIEWER_IMAGE_SECS,
            Some(StatusContent::Video { duration_secs, .. }) => duration_secs
                .map(|secs| f64::from(secs).clamp(5.0, 30.0))
                .unwrap_or(STATUS_VIEWER_VIDEO_SECS),
            None => STATUS_VIEWER_TEXT_SECS,
        }
    }

    pub fn reset_status_viewer_timing(&mut self) {
        self.status.status_viewer_progress = 0.0;
        self.status.status_viewer_elapsed = 0.0;
        self.status.status_viewer_last_tick = ViewerClock::Unset;
    }

    pub fn close_status_viewer_for_lock(&mut self) -> bool {
        let was_open = self.status.status_viewer.is_open();
        let had_timing = self.status.status_viewer_progress != 0.0
            || self.status.status_viewer_elapsed != 0.0
            || self.status.status_viewer_last_tick.get().is_some();
        self.status.status_viewer.close();
        self.reset_status_viewer_timing();
        was_open || had_timing
    }

    pub fn ensure_status_media_download(&mut self) -> bool {
        let Some((author, index)) = self
            .status
            .status_viewer
            .as_ref()
            .map(|viewer| (viewer.author.clone(), viewer.item_index))
        else {
            return false;
        };
        let id = {
            let Some(item) = self
                .status
                .statuses
                .iter_mut()
                .find(|group| group.author == author)
                .and_then(|group| group.items.get_mut(index))
            else {
                return false;
            };
            let Some(media) = item.content.media_mut() else {
                return false;
            };
            if matches!(media.status, MediaStatus::NotDownloaded) {
                media.status = MediaStatus::Downloading(0.0);
                Some(item.id.clone())
            } else {
                None
            }
        };
        if let Some(id) = id {
            self.dispatch(UiCommand::DownloadStatusMedia { id });
            true
        } else {
            false
        }
    }

    pub fn poll_status_viewer(&mut self, now: f64, tx: &mut Tx) -> bool {
        if self.is_app_lock_locked() {
            let closed = self.close_status_viewer_for_lock();
            tx.cancel_wake(STATUS_VIEWER_WAKE_KEY);
            return closed;
        }
        if self.status.status_viewer.is_none() {
            let had_timing = self.status.status_viewer_progress != 0.0
                || self.status.status_viewer_elapsed != 0.0
                || self.status.status_viewer_last_tick.get().is_some();
            self.reset_status_viewer_timing();
            tx.cancel_wake(STATUS_VIEWER_WAKE_KEY);
            return had_timing;
        }
        if self
            .status
            .status_viewer
            .state()
            .is_some_and(|viewer| viewer.playback.is_paused())
        {
            self.status.status_viewer_last_tick.clear();
            tx.cancel_wake(STATUS_VIEWER_WAKE_KEY);
            return false;
        }
        let duration = self.status_viewer_duration().max(0.1);
        if let Some(last) = self.status.status_viewer_last_tick.get() {
            self.status.status_viewer_elapsed += (now - last).max(0.0);
        }
        self.status.status_viewer_last_tick = ViewerClock::At(now);
        let progress = (self.status.status_viewer_elapsed / duration).clamp(0.0, 1.0) as f32;
        let mut changed = false;
        if (progress - self.status.status_viewer_progress).abs() > 0.001 {
            self.status.status_viewer_progress = progress;
            changed = true;
        }
        if self.status.status_viewer_elapsed >= duration {
            crate::ui::status::viewer_next(self);
            self.reset_status_viewer_timing();
            return true;
        }
        let remaining = (duration - self.status.status_viewer_elapsed).max(0.05);
        tx.wake_at_key(STATUS_VIEWER_WAKE_KEY, now + remaining);
        changed
    }
}

pub struct StatusState {
    pub statuses: Vec<StatusAuthorGroup>,
    pub archived: Vec<ArchivedStatus>,
    pub archive_view: DialogSlot<MessageId>,
    pub load: LoadState,
    pub muted_expanded: DisclosurePhase,
    pub status_viewer: DialogSlot<StatusViewerState>,
    pub status_viewer_progress: f32,
    pub status_viewer_elapsed: f64,
    pub status_viewer_last_tick: ViewerClock,
    pub status_post_dialog: DialogSlot<StatusPostDialogState>,
    pub status_viewers_dialog: DialogSlot<StatusViewersDialogState>,
    pub audience_sync: StatusAudienceSyncState,
}

impl Default for StatusState {
    fn default() -> Self {
        Self {
            statuses: Vec::new(),
            archived: Vec::new(),
            archive_view: DialogSlot::default(),
            load: LoadState::Idle,
            muted_expanded: DisclosurePhase::default(),
            status_viewer: DialogSlot::default(),
            status_viewer_progress: 0.0,
            status_viewer_elapsed: 0.0,
            status_viewer_last_tick: ViewerClock::Unset,
            status_post_dialog: DialogSlot::default(),
            status_viewers_dialog: DialogSlot::default(),
            audience_sync: StatusAudienceSyncState::default(),
        }
    }
}

impl AppUiState {
    pub fn apply_status_audience_loaded(&mut self, sync: StatusAudienceSync) -> bool {
        let next = match sync {
            StatusAudienceSync::Known(audience) => StatusAudienceSyncState::Known(audience),
            StatusAudienceSync::Unknown => StatusAudienceSyncState::Unknown,
        };
        let changed = self.status.audience_sync != next;
        self.status.audience_sync = next;
        changed
    }

    pub fn apply_archived_statuses(&mut self, archived: Vec<ArchivedStatus>) -> bool {
        let changed = self.status.archived != archived;
        let closed = self
            .status
            .archive_view
            .state()
            .is_some_and(|id| !archived.iter().any(|entry| &entry.status.id == id));
        self.status.archived = archived;
        if closed {
            self.status.archive_view.close();
        }
        changed || closed
    }

    pub fn open_archived_status(&mut self, status_id: MessageId) {
        self.status.archive_view.open(status_id);
    }

    pub fn close_archived_status(&mut self) {
        self.status.archive_view.close();
    }

    pub fn open_status_viewers(&mut self, status_id: MessageId) {
        self.status
            .status_viewers_dialog
            .open(StatusViewersDialogState {
                status_id: status_id.clone(),
                viewers: Vec::new(),
                load: LoadState::Loading,
            });
        self.dispatch(UiCommand::LoadStatusViewers { status_id });
    }

    pub fn close_status_viewers(&mut self) {
        self.status.status_viewers_dialog.close();
    }

    pub fn apply_status_viewers(
        &mut self,
        status_id: MessageId,
        viewers: Vec<StatusViewerEntry>,
    ) -> bool {
        let Some(dialog) = self.status.status_viewers_dialog.as_mut() else {
            return false;
        };
        if dialog.status_id != status_id {
            return false;
        }
        let changed = dialog.viewers != viewers || dialog.load.is_loading();
        dialog.viewers = viewers;
        dialog.load = LoadState::Loaded;
        changed
    }
}
