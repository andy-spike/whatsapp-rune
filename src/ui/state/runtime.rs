use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowVisibility {
    #[default]
    Visible,
    Hidden,
}

impl WindowVisibility {
    pub fn is_visible(self) -> bool {
        matches!(self, Self::Visible)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowFocus {
    #[default]
    Focused,
    Unfocused,
}

impl WindowFocus {
    pub fn is_focused(self) -> bool {
        matches!(self, Self::Focused)
    }
}

pub enum WindowEvent {
    Focus(bool),
    Visibility(bool),
    HideAndBlur,
    Show,
}

pub struct WindowState {
    pub visibility: WindowVisibility,
    pub focus: WindowFocus,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            visibility: WindowVisibility::Visible,
            focus: WindowFocus::Focused,
        }
    }
}

impl WindowState {
    pub fn is_visible(&self) -> bool {
        self.visibility.is_visible()
    }

    pub fn is_focused(&self) -> bool {
        self.focus.is_focused()
    }

    pub fn step(&mut self, event: WindowEvent) -> Effect {
        match event {
            WindowEvent::Focus(focused) => {
                let next = if focused {
                    WindowFocus::Focused
                } else {
                    WindowFocus::Unfocused
                };
                let old_focus = self.focus;
                let old_visibility = self.visibility;
                self.focus = next;
                if focused {
                    self.visibility = WindowVisibility::Visible;
                }
                Effect::changed(old_focus != self.focus || old_visibility != self.visibility)
            }
            WindowEvent::Visibility(visible) => {
                let next = if visible {
                    WindowVisibility::Visible
                } else {
                    WindowVisibility::Hidden
                };
                let changed = self.visibility != next;
                self.visibility = next;
                Effect::changed(changed)
            }
            WindowEvent::HideAndBlur => {
                let changed = self.visibility.is_visible() || self.focus.is_focused();
                self.visibility = WindowVisibility::Hidden;
                self.focus = WindowFocus::Unfocused;
                Effect::changed(changed)
            }
            WindowEvent::Show => {
                let changed = !self.visibility.is_visible();
                self.visibility = WindowVisibility::Visible;
                Effect::changed(changed)
            }
        }
    }
}

#[derive(Default)]
pub struct ImagePinCache {
    order: VecDeque<(ImageId, Image)>,
    ids: HashSet<ImageId>,
}

impl ImagePinCache {
    pub fn pin(&mut self, image: &Image) {
        let id = image.id();
        if self.ids.contains(&id) {
            return;
        }
        if self.order.len() >= PINNED_IMAGE_CAPACITY
            && let Some((evicted, _)) = self.order.pop_front()
        {
            self.ids.remove(&evicted);
        }
        self.ids.insert(id);
        self.order.push_back((id, image.clone()));
    }
}

pub struct RuntimeState {
    pub image_cache: Option<ImageCache>,
    pub pinned_images: RefCell<ImagePinCache>,
    pub window: WindowState,
    pub bridge: Option<AppBridge>,
    pub dispatched_commands: Vec<UiCommand>,
    pub location_lookup: Option<std::sync::mpsc::Receiver<Result<Coordinates, String>>>,
    pub waker: Option<Waker>,
    pub stop_photo_camera: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    pub spell_check_synced: Option<Option<String>>,
    pub polite_announcements: Vec<String>,
    pub clear_notifications: bool,
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            image_cache: None,
            pinned_images: RefCell::new(ImagePinCache::default()),
            window: WindowState::default(),
            bridge: None,
            dispatched_commands: Vec::new(),
            location_lookup: None,
            waker: None,
            stop_photo_camera: None,
            spell_check_synced: None,
            polite_announcements: Vec::new(),
            clear_notifications: false,
        }
    }
}

impl AppUiState {
    pub fn queue_polite_announcement(&mut self, text: impl Into<String>) {
        if self.is_app_lock_locked() {
            return;
        }
        let text = text.into();
        if text.trim().is_empty() {
            return;
        }
        self.runtime.polite_announcements.push(text);
    }

    pub fn flush_announcements(&mut self, tx: &mut rune::Tx) -> bool {
        if self.is_app_lock_locked() {
            let had = !self.runtime.polite_announcements.is_empty();
            self.runtime.polite_announcements.clear();
            return had;
        }
        let pending = std::mem::take(&mut self.runtime.polite_announcements);
        if pending.is_empty() {
            return false;
        }
        for text in pending {
            tx.announce(text, rune::LiveRegion::Polite);
        }
        true
    }

    pub fn sync_spell_check_language(&mut self) {
        let desired = self.settings.spell_check_language.clone();
        if self.runtime.spell_check_synced.as_ref() == Some(&desired) {
            return;
        }
        match &desired {
            Some(tag) => rune::spell::set_languages(std::slice::from_ref(tag)),
            None => rune::spell::set_languages(&[]),
        }
        self.runtime.spell_check_synced = Some(desired);
    }

    pub fn window_step(&mut self, event: WindowEvent) -> bool {
        let effect = self.runtime.window.step(event);
        self.apply_effect(effect)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateState {
    #[default]
    UpToDate,
    Available(String),
    Dismissed(String),
}

pub enum UpdateEvent {
    Found(String),
    Dismiss,
}

impl UpdateState {
    pub fn newer_version(&self) -> Option<&str> {
        match self {
            Self::UpToDate => None,
            Self::Available(version) | Self::Dismissed(version) => Some(version),
        }
    }

    pub fn step(&mut self, event: UpdateEvent) -> Effect {
        let next = match (&*self, event) {
            (Self::Dismissed(seen), UpdateEvent::Found(version)) if *seen == version => {
                return Effect::none();
            }
            (_, UpdateEvent::Found(version)) => Self::Available(version),
            (Self::Available(version), UpdateEvent::Dismiss) => Self::Dismissed(version.clone()),
            (_, UpdateEvent::Dismiss) => return Effect::none(),
        };
        let changed = *self != next;
        *self = next;
        Effect::changed(changed)
    }
}

impl AppUiState {
    pub fn updates_step(&mut self, event: UpdateEvent) -> bool {
        let effect = self.updates.step(event);
        self.apply_effect(effect)
    }
}
