use super::*;

pub const DEFAULT_MESSAGE_PAGE_SIZE: usize = 50;

pub(crate) const PREFETCH_CHATS: usize = 20;

pub const TOAST_LIFETIME_SECS: f64 = 4.0;

pub(crate) const TOAST_WAKE_KEY: WakeKey = WakeKey::new(0x70A5_7E01);

pub const HIGHLIGHT_HOLD_SECS: f64 = 1.6;

pub(crate) const HIGHLIGHT_WAKE_KEY: WakeKey = WakeKey::new(0x4161_1E01);

pub(crate) const PINNED_IMAGE_CAPACITY: usize = 256;

pub(crate) const STATUS_VIEWER_WAKE_KEY: WakeKey = WakeKey::new(0x57A7_0501);

pub(crate) const CALL_TIMER_WAKE_KEY: WakeKey = WakeKey::new(0xCA11_0001);

pub(crate) const CALL_REACTION_WAKE_KEY: WakeKey = WakeKey::new(0xCA11_2E01);

pub const INCOMING_CALL_TIMEOUT_SECS: f64 = 60.0;

pub(crate) const INCOMING_CALL_WAKE_KEY: WakeKey = WakeKey::new(0xCA11_71E0);

pub(crate) const VIDEO_WAKE_KEY: WakeKey = WakeKey::new(0x5744_0E01);

pub(crate) const INLINE_GIF_CACHE_ENTRIES: usize = 8;

pub(crate) const INLINE_GIF_CACHE_BYTES: usize = 24 * 1024 * 1024;

pub const STATUS_DEFAULT_BACKGROUND: u32 = 0xFF1E6E4F;

pub const STATUS_VIEWER_TEXT_SECS: f64 = 5.0;

pub const STATUS_VIEWER_IMAGE_SECS: f64 = 5.0;

pub const STATUS_VIEWER_VIDEO_SECS: f64 = 8.0;
impl AppUiState {
    pub fn pin_image(&self, image: &Image) {
        self.runtime.pinned_images.borrow_mut().pin(image);
    }

    pub fn apply_effect(&mut self, effect: Effect) -> bool {
        let changed = effect.changed;
        for side in effect.sides {
            match side {
                SideEffect::Command(command) => self.dispatch(command),
                SideEffect::Toast { message, is_error } => self.push_toast(message, is_error),
                SideEffect::ResetAccount => self.reset_account(),
                SideEffect::AppLockCrypto(request) => self.start_app_lock_crypto(request),
                SideEffect::AppLockPasswordSet { hash } => {
                    self.settings.app_lock_hash = Some(hash);
                    self.settings.app_lock_failed_attempts = 0;
                    self.settings.app_lock_lockout_until = 0;
                    self.app_lock.state = AppLockState::Unlocked;
                    self.app_lock.error = None;
                    let _ = self.app_lock.step(AppLockEvent::Activity);
                    let settings = self.settings.clone();
                    self.dispatch(UiCommand::UpdateSettings(settings));
                    self.push_toast("App lock on", false);
                }
                SideEffect::AppLockPasswordCleared => {
                    self.settings.app_lock_hash = None;
                    self.settings.app_lock_failed_attempts = 0;
                    self.settings.app_lock_lockout_until = 0;
                    self.app_lock.state = AppLockState::Disabled;
                    self.app_lock.error = None;
                    self.app_lock.forgot_confirm = ConfirmPhase::Closed;
                    let settings = self.settings.clone();
                    self.dispatch(UiCommand::UpdateSettings(settings));
                    self.push_toast("App lock off", false);
                }
                SideEffect::ClearNotifications => {
                    self.runtime.clear_notifications = true;
                }
            }
        }
        changed
    }

    pub fn dispatch(&mut self, command: UiCommand) {
        if let Some(bridge) = &self.runtime.bridge {
            let _ = bridge.send(command);
        } else {
            self.runtime.dispatched_commands.push(command);
        }
    }

    pub fn try_recv_backend_event(&self) -> Option<BackendEvent> {
        self.runtime.bridge.as_ref()?.try_recv_event()
    }

    pub(crate) fn reset_account(&mut self) {
        self.cancel_chat_lock_crypto();
        self.prepare_logout();
        let old = std::mem::take(self);
        let toasts = old.toasts;
        let updates = old.updates;
        let search_request_id = old.search.search_request_id;
        let mut media = MediaState::default();
        media.media_cache_dir = old.media.media_cache_dir;
        media.video_waker = old.media.video_waker;
        if let Some(waker) = media.video_waker.clone() {
            media.video_playback.set_waker(waker);
        }
        let waker = old.runtime.waker;
        let image_cache = old.runtime.image_cache.map(|_| {
            ImageCache::new(
                waker
                    .clone()
                    .unwrap_or_else(|| std::sync::Arc::new(|| {})),
            )
        });
        let runtime = RuntimeState {
            image_cache,
            window: old.runtime.window,
            bridge: old.runtime.bridge,
            dispatched_commands: old.runtime.dispatched_commands,
            waker,
            stop_photo_camera: old.runtime.stop_photo_camera,
            ..RuntimeState::default()
        };
        *self = Self {
            settings: old.settings,
            toasts,
            updates,
            media,
            runtime,
            search: SearchState {
                search_request_id,
                ..SearchState::default()
            },
            ..Self::default()
        };
    }
}

fn ui_contains(lower: &str, markers: &[&str]) -> bool {
    markers.iter().any(|marker| lower.contains(marker))
}

fn ui_looks_technical(message: &str) -> bool {
    const MARKERS: &[&str] = &[
        "code=", "class=", "backoff=", "text=bad-request", "iq request",
        "server error response", "os error", "sqlite", "rusqlite",
        "signalprotocol", "decodeerror", "nosenderkeystate", "hyper::",
        "reqwest", "wacore", "protobuf", "error=", "(server code",
        "status 4", "status 5", "http 4", "http 5", ": err(", "panicked",
    ];
    let lower = message.to_ascii_lowercase();
    ui_contains(&lower, MARKERS)
        || message
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|token| token.eq_ignore_ascii_case("eof"))
}

pub(super) fn sanitize_ui_error(message: String) -> String {
    if !ui_looks_technical(&message) {
        return message;
    }
    let lower = message.to_ascii_lowercase();
    if ui_contains(&lower, &["not connected", "not_connected", "disconnected", "offline", "socket", "transport", "broken pipe", "connection reset", "connection refused", "connection closed", "channel closed", "not logged in"]) {
        return "You're offline. Check your connection and try again.".to_owned();
    }
    if ui_contains(&lower, &["timed out", "timeout", "deadline exceeded"]) {
        return "This is taking too long. Check your connection and try again.".to_owned();
    }
    if ui_contains(&lower, &["rate limit", "rate-limit", "rate_limit", "code=429", "status 429", "rate-overlimit", "too many"]) {
        return "Too many requests right now. Please wait a moment and try again.".to_owned();
    }
    if ui_contains(&lower, &["permission", "code=401", "code=403", "not-authorized", "not authorized", "unauthorized", "forbidden"]) {
        return "You don't have permission to do that.".to_owned();
    }
    if ui_contains(&lower, &["not found", "code=404", "status 404", "item-not-found"]) {
        return "That item is no longer available.".to_owned();
    }
    if ui_contains(&lower, &["server unavailable", "code=500", "code=502", "code=503", "code=504", "status 500", "status 502", "status 503", "internal-server-error", "service-unavailable"]) {
        return "WhatsApp is temporarily unavailable. Please try again in a moment.".to_owned();
    }
    "Something went wrong. Please try again.".to_owned()
}

pub(crate) fn remove_file_async(path: PathBuf) {
    let _ = std::thread::spawn(move || {
        let _ = std::fs::remove_file(path);
    });
}

pub(crate) fn upsert_chat_vec(chats: &mut Vec<ChatSummary>, chat: ChatSummary) {
    if let Some(existing) = chats.iter_mut().find(|c| c.id == chat.id) {
        let typing = std::mem::take(&mut existing.typing_users);
        *existing = chat;
        if existing.typing_users.is_empty() {
            existing.typing_users = typing;
        }
    } else {
        chats.push(chat);
    }
}

pub(crate) fn upsert_message_vec(messages: &mut Vec<MessageItem>, msg: MessageItem) {
    if let Some(existing) = messages.iter_mut().find(|m| m.id == msg.id) {
        *existing = msg;
    } else {
        messages.push(msg);
    }
}

pub(crate) fn sort_contacts(contacts: &mut [ContactInfo]) {
    contacts.sort_by_cached_key(|c| {
        let name = c.display_name();
        (name.starts_with('+'), name.to_lowercase(), c.id.clone())
    });
}

