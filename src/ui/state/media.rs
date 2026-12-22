use super::*;

#[derive(Clone, Debug, PartialEq)]
pub struct LightboxPreview {
    pub path: PathBuf,
    pub size_pt: f32,
    pub scale: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LightboxState {
    pub chat_id: ChatId,
    pub message_id: Option<MessageId>,
    pub path: PathBuf,
    pub fallback: Option<PathBuf>,
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub caption: Option<String>,
    pub natural: Option<[u32; 2]>,
    pub preview: Option<LightboxPreview>,
}

impl LightboxState {
    pub fn for_message(msg: &MessageItem, path: PathBuf, caption: Option<String>) -> Self {
        let sender = msg.sender_name.trim();
        let title = if msg.outgoing {
            Some("You".to_owned())
        } else {
            (!sender.is_empty()).then(|| crate::ui::format::phone_display(sender))
        };
        let subtitle = format!(
            "{} at {}",
            crate::ui::format::format_date_divider(msg.timestamp, crate::ui::format::now_ts()),
            crate::ui::format::format_time(msg.timestamp)
        );
        let natural = msg.kind.media().and_then(|m| match (m.width, m.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => Some([w, h]),
            _ => None,
        });
        Self {
            chat_id: msg.chat_id.clone(),
            message_id: Some(msg.id.clone()),
            path,
            fallback: None,
            title,
            subtitle: Some(subtitle),
            caption,
            natural,
            preview: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoLightboxState {
    pub chat_id: ChatId,
    pub message_id: MessageId,
    pub path: PathBuf,
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub caption: Option<String>,
    pub is_gif: bool,
    pub duration_secs: Option<u32>,
    pub error: Option<String>,
}

impl VideoLightboxState {
    pub fn for_message(msg: &MessageItem, path: PathBuf) -> Self {
        let sender = msg.sender_name.trim();
        let title = if msg.outgoing {
            Some("You".to_owned())
        } else {
            (!sender.is_empty()).then(|| crate::ui::format::phone_display(sender))
        };
        let subtitle = format!(
            "{} at {}",
            crate::ui::format::format_date_divider(msg.timestamp, crate::ui::format::now_ts()),
            crate::ui::format::format_time(msg.timestamp)
        );
        let caption = match &msg.kind {
            MessageKind::Video { caption, .. } | MessageKind::Image { caption, .. } => {
                caption.clone()
            }
            _ => None,
        };
        let duration_secs = match &msg.kind {
            MessageKind::Video { duration_secs, .. } => *duration_secs,
            _ => None,
        };
        Self {
            chat_id: msg.chat_id.clone(),
            message_id: msg.id.clone(),
            path,
            title,
            subtitle: Some(subtitle),
            caption,
            is_gif: msg.kind.is_gif(),
            duration_secs,
            error: None,
        }
    }
}

#[derive(Clone)]
pub struct InlineGifEntry {
    pub animation: DecodedAnimation,
    pub first_frame: Option<Image>,
}

struct InlineGifCacheInner {
    entries: VecDeque<((ChatId, MessageId), InlineGifEntry)>,
    bytes: usize,
}

pub struct InlineGifCache {
    inner: RefCell<InlineGifCacheInner>,
}

impl Default for InlineGifCache {
    fn default() -> Self {
        Self {
            inner: RefCell::new(InlineGifCacheInner {
                entries: VecDeque::new(),
                bytes: 0,
            }),
        }
    }
}

impl InlineGifCache {
    pub(crate) fn animation_bytes(animation: &DecodedAnimation) -> usize {
        animation.frames.iter().map(|frame| frame.rgba.len()).sum()
    }

    pub(crate) fn touch(
        entries: &mut VecDeque<((ChatId, MessageId), InlineGifEntry)>,
        chat: &ChatId,
        message_id: &MessageId,
    ) -> Option<InlineGifEntry> {
        let index = entries
            .iter()
            .position(|((c, m), _)| c == chat && m == message_id)?;
        entries.remove(index).map(|(_, entry)| entry)
    }

    pub fn insert(
        &self,
        chat_id: ChatId,
        message_id: MessageId,
        animation: DecodedAnimation,
        first_frame: Option<Image>,
    ) {
        let mut inner = self.inner.borrow_mut();
        let added = Self::animation_bytes(&animation);
        if let Some(old) = Self::touch(&mut inner.entries, &chat_id, &message_id) {
            inner.bytes = inner
                .bytes
                .saturating_sub(Self::animation_bytes(&old.animation));
        }
        while !inner.entries.is_empty()
            && (inner.entries.len() >= INLINE_GIF_CACHE_ENTRIES
                || inner.bytes.saturating_add(added) > INLINE_GIF_CACHE_BYTES)
        {
            if let Some((_, evicted)) = inner.entries.pop_front() {
                inner.bytes = inner
                    .bytes
                    .saturating_sub(Self::animation_bytes(&evicted.animation));
            }
        }
        inner.bytes = inner.bytes.saturating_add(added);
        inner.entries.push_back((
            (chat_id, message_id),
            InlineGifEntry {
                animation,
                first_frame,
            },
        ));
    }

    pub fn contains(&self, chat_id: &ChatId, message_id: &MessageId) -> bool {
        let inner = self.inner.borrow();
        inner
            .entries
            .iter()
            .any(|((c, m), _)| c == chat_id && m == message_id)
    }

    pub fn animation(&self, chat_id: &ChatId, message_id: &MessageId) -> Option<DecodedAnimation> {
        let mut inner = self.inner.borrow_mut();
        let entry = Self::touch(&mut inner.entries, chat_id, message_id)?;
        let animation = entry.animation.clone();
        inner
            .entries
            .push_back(((chat_id.clone(), message_id.clone()), entry));
        Some(animation)
    }

    pub fn preview_image(&self, chat_id: &ChatId, message_id: &MessageId) -> Option<Image> {
        let inner = self.inner.borrow();
        inner
            .entries
            .iter()
            .find(|((c, m), _)| c == chat_id && m == message_id)
            .and_then(|(_, entry)| entry.first_frame.clone())
    }

    pub fn len(&self) -> usize {
        self.inner.borrow().entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.borrow().entries.is_empty()
    }

    pub fn remove_message(&self, chat_id: &ChatId, message_id: &MessageId) {
        let mut inner = self.inner.borrow_mut();
        if let Some(entry) = Self::touch(&mut inner.entries, chat_id, message_id) {
            inner.bytes = inner
                .bytes
                .saturating_sub(Self::animation_bytes(&entry.animation));
        }
    }

    pub fn remove_chat(&self, chat_id: &ChatId) {
        let mut inner = self.inner.borrow_mut();
        let mut bytes = 0usize;
        inner.entries.retain(|((c, _), entry)| {
            if c == chat_id {
                bytes = bytes.saturating_add(Self::animation_bytes(&entry.animation));
                false
            } else {
                true
            }
        });
        inner.bytes = inner.bytes.saturating_sub(bytes);
    }

    pub fn rebind_chat(&self, from: &ChatId, into: &ChatId) {
        let mut inner = self.inner.borrow_mut();
        for ((chat, _), _) in inner.entries.iter_mut() {
            if chat == from {
                *chat = into.clone();
            }
        }
    }
}

pub(crate) fn is_gif_file(media: Option<&MediaMeta>, path: &Path) -> bool {
    let mime_gif = media.is_some_and(|media| {
        media
            .mime_type
            .split(';')
            .next()
            .map(str::trim)
            .is_some_and(|mime| mime.eq_ignore_ascii_case("image/gif"))
    });
    let extension_gif = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"));
    mime_gif || extension_gif
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoDecodePurpose {
    Playback,
    GifPreview,
}

pub struct PendingVideoDecode {
    pub purpose: VideoDecodePurpose,
    pub job: VideoDecodeJob,
    pub rx: Receiver<VideoDecodeOutcome>,
}

impl AppUiState {
    pub fn download_visible_message_ids(&mut self, chat: &ChatId, ids: &[MessageId]) -> bool {
        if !self.settings.auto_download_images {
            return false;
        }
        let connected = self.session.connection == ConnectionState::Connected;
        let wanted: Vec<MessageId> = ids
            .iter()
            .filter(|id| {
                self.message(chat, id).is_some_and(|m| {
                    !m.deleted
                        && !m.view_once
                        && matches!(
                            m.kind,
                            MessageKind::Image { .. }
                                | MessageKind::Video { .. }
                                | MessageKind::Document { .. }
                                | MessageKind::Sticker { .. }
                                | MessageKind::Audio { ptt: true, .. }
                        )
                        && self.settings.should_auto_download(&m.kind)
                        && m.kind.media().is_some_and(|media| match &media.status {
                            MediaStatus::NotDownloaded => true,
                            MediaStatus::Failed(_) => {
                                connected
                                    && !self
                                        .media
                                        .auto_retried_media
                                        .contains(&(chat.clone(), m.id.clone()))
                            }
                            MediaStatus::Downloading(_)
                            | MediaStatus::Ready
                            | MediaStatus::Unavailable
                            | MediaStatus::Deleted
                            | MediaStatus::DeletedPermanently => false,
                        })
                })
            })
            .cloned()
            .collect();
        let mut started = false;
        for id in wanted {
            let retrying_failed = self.message(chat, &id).is_some_and(|m| {
                m.kind
                    .media()
                    .is_some_and(|media| matches!(media.status, MediaStatus::Failed(_)))
            });
            if retrying_failed {
                self.media
                    .auto_retried_media
                    .insert((chat.clone(), id.clone()));
            }
            started |= self.request_media_download(chat.clone(), id);
        }
        started
    }

    pub fn request_view_once_open(&mut self, chat: ChatId, message_id: MessageId) {
        let Some(msg) = self.message(&chat, &message_id).cloned() else {
            return;
        };
        if !msg.view_once || msg.outgoing || msg.view_once_opened || msg.deleted {
            return;
        }
        let ready = msg.kind.media().is_some_and(|media| {
            media.status == MediaStatus::Ready
                && media
                    .local_path
                    .as_ref()
                    .is_some_and(|path| self.runtime.bridge.is_none() || path.is_file())
        });
        if ready {
            self.open_view_once_now(&chat, &message_id);
            return;
        }
        if msg
            .kind
            .media()
            .is_some_and(|media| matches!(media.status, MediaStatus::Downloading(_)))
        {
            self.media.pending_view_once_open.set(chat, message_id);
            return;
        }
        self.media
            .pending_view_once_open
            .set(chat.clone(), message_id.clone());
        self.request_media_download(chat, message_id);
    }

    pub fn open_view_once_now(&mut self, chat: &ChatId, message_id: &MessageId) {
        let Some(msg) = self.message(chat, message_id).cloned() else {
            return;
        };
        if !msg.view_once || msg.outgoing || msg.deleted || msg.view_once_opened {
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
                crate::ui::widgets::open_external(self, &path);
                self.finish_view_once_media(chat, message_id);
            }
            MessageKind::Audio { .. } => {
                self.start_playback((chat.clone(), message_id.clone()));
            }
            _ => {
                crate::ui::widgets::open_external(self, &path);
                self.finish_view_once_media(chat, message_id);
            }
        }
    }

    pub fn finish_view_once_media(&mut self, chat: &ChatId, message_id: &MessageId) {
        let removed = self.chat.messages.get_mut(chat).and_then(|list| {
            let msg = list.iter_mut().find(|m| &m.id == message_id)?;
            if !msg.view_once || !msg.view_once_opened {
                return None;
            }
            let media = msg.kind.media_mut()?;
            let paths = [media.local_path.take(), media.thumbnail_path.take()];
            media.status = MediaStatus::NotDownloaded;
            Some(paths)
        });
        let Some(paths) = removed else {
            return;
        };
        for path in paths.into_iter().flatten() {
            remove_file_async(path);
        }
        self.bump_messages_version(chat);
    }

    pub fn request_media_download(&mut self, chat: ChatId, message_id: MessageId) -> bool {
        let allow_missing_file = self.runtime.bridge.is_none();
        let Some(msg) = self.message_mut(&chat, &message_id) else {
            return false;
        };
        let complete = msg.kind.files_present();
        let Some(media) = msg.kind.media_mut() else {
            return false;
        };
        if matches!(
            media.status,
            MediaStatus::Downloading(_) | MediaStatus::DeletedPermanently
        ) {
            return false;
        }
        if media.status == MediaStatus::Ready
            && (complete || allow_missing_file && media.local_path.is_some())
        {
            return false;
        }
        media.status = MediaStatus::Downloading(0.0);
        self.dispatch(UiCommand::DownloadMedia { chat, message_id });
        true
    }

    pub fn open_lightbox(&mut self, state: LightboxState) {
        let previous = self.media.lightbox.state().cloned();
        if let Some(previous) = previous
            && let Some(id) = previous.message_id.as_ref()
        {
            self.finish_view_once_media(&previous.chat_id, id);
        }
        let effect = self.media.lightbox.step(LightboxEvent::Open(state));
        self.apply_effect(effect);
    }

    pub fn close_lightbox(&mut self) {
        let previous = self.media.lightbox.state().cloned();
        if let Some(previous) = previous
            && let Some(id) = previous.message_id.as_ref()
        {
            self.finish_view_once_media(&previous.chat_id, id);
        }
        let effect = self.media.lightbox.step(LightboxEvent::Close);
        self.apply_effect(effect);
    }
}

#[allow(clippy::large_enum_variant)]
#[derive(Default)]
pub enum LightboxPhase {
    #[default]
    Closed,
    Open(LightboxState),
}

impl LightboxPhase {
    pub fn state(&self) -> Option<&LightboxState> {
        match self {
            Self::Closed => None,
            Self::Open(state) => Some(state),
        }
    }

    pub fn state_mut(&mut self) -> Option<&mut LightboxState> {
        match self {
            Self::Closed => None,
            Self::Open(state) => Some(state),
        }
    }

    pub fn is_open(&self) -> bool {
        matches!(self, Self::Open(_))
    }

    pub fn take(&mut self) -> Option<LightboxState> {
        match std::mem::take(self) {
            Self::Closed => None,
            Self::Open(state) => Some(state),
        }
    }
}

#[allow(clippy::large_enum_variant)]
pub enum LightboxEvent {
    Open(LightboxState),
    Close,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LightboxWait {
    #[default]
    Idle,
    Waiting,
}

impl LightboxWait {
    pub fn is_waiting(self) -> bool {
        matches!(self, Self::Waiting)
    }
}

pub struct LightboxMachine {
    pub phase: LightboxPhase,
    pub zoom: rune_kit::StageZoom,
    pub waiting: std::cell::Cell<LightboxWait>,
}

impl Default for LightboxMachine {
    fn default() -> Self {
        Self {
            phase: LightboxPhase::Closed,
            zoom: rune_kit::StageZoom::default(),
            waiting: std::cell::Cell::new(LightboxWait::Idle),
        }
    }
}

impl LightboxMachine {
    pub fn state(&self) -> Option<&LightboxState> {
        self.phase.state()
    }

    pub fn state_mut(&mut self) -> Option<&mut LightboxState> {
        self.phase.state_mut()
    }

    pub fn is_open(&self) -> bool {
        self.phase.is_open()
    }

    pub fn waiting(&self) -> bool {
        self.waiting.get().is_waiting()
    }

    pub fn set_waiting(&self, waiting: bool) {
        self.waiting.set(if waiting {
            LightboxWait::Waiting
        } else {
            LightboxWait::Idle
        });
    }

    pub fn step(&mut self, event: LightboxEvent) -> Effect {
        match event {
            LightboxEvent::Open(state) => {
                self.phase = LightboxPhase::Open(state);
                self.zoom = rune_kit::StageZoom::default();
                self.waiting.set(LightboxWait::Idle);
                Effect::changed(true)
            }
            LightboxEvent::Close => {
                let changed = self.phase.is_open();
                self.phase = LightboxPhase::Closed;
                self.zoom = rune_kit::StageZoom::default();
                self.waiting.set(LightboxWait::Idle);
                Effect::changed(changed)
            }
        }
    }
}

#[derive(Default)]
pub enum VideoLightboxPhase {
    #[default]
    Closed,
    Open(VideoLightboxState),
}

impl VideoLightboxPhase {
    pub fn state(&self) -> Option<&VideoLightboxState> {
        match self {
            Self::Closed => None,
            Self::Open(state) => Some(state),
        }
    }

    pub fn state_mut(&mut self) -> Option<&mut VideoLightboxState> {
        match self {
            Self::Closed => None,
            Self::Open(state) => Some(state),
        }
    }

    pub fn is_open(&self) -> bool {
        matches!(self, Self::Open(_))
    }

    pub fn is_for_chat(&self, chat: &ChatId) -> bool {
        matches!(self, Self::Open(lightbox) if &lightbox.chat_id == chat)
    }

    pub fn is_for(&self, chat: &ChatId, message_id: &MessageId) -> bool {
        matches!(self, Self::Open(lightbox) if &lightbox.chat_id == chat && &lightbox.message_id == message_id)
    }

    pub fn clone_state(&self) -> Option<VideoLightboxState> {
        self.state().cloned()
    }

    pub fn take(&mut self) -> Option<VideoLightboxState> {
        match std::mem::take(self) {
            Self::Closed => None,
            Self::Open(state) => Some(state),
        }
    }
}

pub enum VideoLightboxEvent {
    Open(VideoLightboxState),
    Close,
    ClearErrorFor {
        chat: ChatId,
        message_id: MessageId,
    },
    SetErrorFor {
        chat: ChatId,
        message_id: MessageId,
        error: String,
    },
}

impl VideoLightboxPhase {
    pub fn step(&mut self, event: VideoLightboxEvent) -> Effect {
        match event {
            VideoLightboxEvent::Open(state) => {
                *self = Self::Open(state);
                Effect::changed(true)
            }
            VideoLightboxEvent::Close => {
                let changed = self.is_open();
                *self = Self::Closed;
                Effect::changed(changed)
            }
            VideoLightboxEvent::ClearErrorFor { chat, message_id } => {
                if let Self::Open(lightbox) = self
                    && lightbox.chat_id == chat
                    && lightbox.message_id == message_id
                {
                    let changed = lightbox.error.is_some();
                    lightbox.error = None;
                    return Effect::changed(changed);
                }
                Effect::none()
            }
            VideoLightboxEvent::SetErrorFor {
                chat,
                message_id,
                error,
            } => {
                if let Self::Open(lightbox) = self
                    && lightbox.chat_id == chat
                    && lightbox.message_id == message_id
                {
                    let changed = lightbox.error.as_deref() != Some(error.as_str());
                    lightbox.error = Some(error);
                    return Effect::changed(changed);
                }
                Effect::none()
            }
        }
    }
}

#[derive(Default)]
pub enum VideoDecodeSlot {
    #[default]
    Idle,
    Decoding(PendingVideoDecode),
}

impl VideoDecodeSlot {
    pub fn pending(&self) -> Option<&PendingVideoDecode> {
        match self {
            Self::Idle => None,
            Self::Decoding(pending) => Some(pending),
        }
    }

    pub fn pending_mut(&mut self) -> Option<&mut PendingVideoDecode> {
        match self {
            Self::Idle => None,
            Self::Decoding(pending) => Some(pending),
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self, Self::Decoding(_))
    }

    pub fn take(&mut self) -> Option<PendingVideoDecode> {
        match std::mem::take(self) {
            Self::Idle => None,
            Self::Decoding(pending) => Some(pending),
        }
    }

    pub fn start(&mut self, pending: PendingVideoDecode) {
        *self = Self::Decoding(pending);
    }

    pub fn clear(&mut self) {
        *self = Self::Idle;
    }
}

#[derive(Default)]
pub enum ViewOnceRequest {
    #[default]
    Idle,
    Waiting {
        chat: ChatId,
        message_id: MessageId,
    },
}

impl ViewOnceRequest {
    pub fn matches(&self, chat: &ChatId, message_id: &MessageId) -> bool {
        matches!(
            self,
            Self::Waiting {
                chat: waiting_chat,
                message_id: waiting_message,
            } if waiting_chat == chat && waiting_message == message_id
        )
    }

    pub fn set(&mut self, chat: ChatId, message_id: MessageId) {
        *self = Self::Waiting { chat, message_id };
    }

    pub fn clear(&mut self) {
        *self = Self::Idle;
    }

    pub fn rebind_chat(&mut self, from: &ChatId, into: &ChatId) {
        if let Self::Waiting { chat, .. } = self
            && chat == from
        {
            *chat = into.clone();
        }
    }
}

#[derive(Default)]
pub struct MediaState {
    pub media_cache_dir: Option<PathBuf>,
    pub gallery: GallerySlot,
    pub gallery_cache: HashMap<ChatId, Vec<MessageItem>>,
    pub pending_view_once_open: ViewOnceRequest,
    pub lightbox: LightboxMachine,
    pub video_lightbox: VideoLightboxPhase,
    pub video_playback: VideoPlayback,
    pub inline_gif_cache: InlineGifCache,
    pub inline_gif_attempted: HashSet<(ChatId, MessageId, PathBuf)>,
    pub pending_video_decode: VideoDecodeSlot,
    pub video_waker: Option<Waker>,
    pub auto_retried_media: HashSet<(ChatId, MessageId)>,
}
