use super::*;

#[allow(clippy::large_enum_variant)]
pub enum SideEffect {
    Command(UiCommand),
    Toast { message: String, is_error: bool },
    ResetAccount,
    AppLockCrypto(AppLockCryptoRequest),
    AppLockPasswordSet { hash: String },
    AppLockPasswordCleared,
    ClearNotifications,
}

pub struct Effect {
    pub changed: bool,
    pub sides: Vec<SideEffect>,
}

impl Effect {
    pub fn none() -> Self {
        Self {
            changed: false,
            sides: Vec::new(),
        }
    }

    pub fn changed(changed: bool) -> Self {
        Self {
            changed,
            sides: Vec::new(),
        }
    }

    pub fn with_side(mut self, side: SideEffect) -> Self {
        self.sides.push(side);
        self
    }

    pub fn command(self, command: UiCommand) -> Self {
        self.with_side(SideEffect::Command(command))
    }

    pub fn toast(self, message: impl Into<String>, is_error: bool) -> Self {
        self.with_side(SideEffect::Toast {
            message: message.into(),
            is_error,
        })
    }

    pub fn merge(&mut self, other: Effect) {
        self.changed |= other.changed;
        self.sides.extend(other.sides);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LoadState {
    #[default]
    Idle,
    Loading,
    Loaded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadEvent {
    Start,
    Finish,
    Reset,
}

impl LoadState {
    pub fn step(&mut self, event: LoadEvent) -> Effect {
        let next = match event {
            LoadEvent::Start => LoadState::Loading,
            LoadEvent::Finish => LoadState::Loaded,
            LoadEvent::Reset => LoadState::Idle,
        };
        let changed = *self != next;
        *self = next;
        Effect::changed(changed)
    }

    pub fn is_loading(self) -> bool {
        matches!(self, LoadState::Loading)
    }

    pub fn is_loaded(self) -> bool {
        matches!(self, LoadState::Loaded)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DialogSlot<T> {
    #[default]
    Closed,
    Open(T),
}

impl<T> DialogSlot<T> {
    pub fn is_open(&self) -> bool {
        matches!(self, Self::Open(_))
    }

    pub fn is_closed(&self) -> bool {
        matches!(self, Self::Closed)
    }

    pub fn state(&self) -> Option<&T> {
        match self {
            Self::Closed => None,
            Self::Open(data) => Some(data),
        }
    }

    pub fn state_mut(&mut self) -> Option<&mut T> {
        match self {
            Self::Closed => None,
            Self::Open(data) => Some(data),
        }
    }

    pub fn take_state(&mut self) -> Option<T> {
        match std::mem::take(self) {
            Self::Closed => None,
            Self::Open(data) => Some(data),
        }
    }

    pub fn as_ref(&self) -> Option<&T> {
        self.state()
    }

    pub fn as_mut(&mut self) -> Option<&mut T> {
        self.state_mut()
    }

    pub fn take(&mut self) -> Option<T> {
        self.take_state()
    }

    pub fn is_some(&self) -> bool {
        self.is_open()
    }

    pub fn is_none(&self) -> bool {
        self.is_closed()
    }

    pub fn open(&mut self, data: T) -> bool {
        let changed = !self.is_open();
        *self = Self::Open(data);
        changed
    }

    pub fn close(&mut self) -> bool {
        let changed = self.is_open();
        *self = Self::Closed;
        changed
    }
}

pub enum DialogEvent<T> {
    Open(T),
    Close,
}

impl<T> DialogSlot<T> {
    pub fn step(&mut self, event: DialogEvent<T>) -> Effect {
        match event {
            DialogEvent::Open(data) => {
                let changed = !self.is_open();
                *self = Self::Open(data);
                Effect::changed(changed)
            }
            DialogEvent::Close => Effect::changed(self.close()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConfirmPhase {
    #[default]
    Closed,
    Confirming,
}

impl ConfirmPhase {
    pub fn is_open(self) -> bool {
        matches!(self, Self::Confirming)
    }
}

pub enum ConfirmEvent {
    Request,
    Cancel,
}

impl ConfirmPhase {
    pub fn step(&mut self, event: ConfirmEvent) -> Effect {
        let next = match event {
            ConfirmEvent::Request => Self::Confirming,
            ConfirmEvent::Cancel => Self::Closed,
        };
        let changed = *self != next;
        *self = next;
        Effect::changed(changed)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditPhase {
    #[default]
    Viewing,
    Editing,
}

impl EditPhase {
    pub fn is_editing(self) -> bool {
        matches!(self, Self::Editing)
    }
}

pub enum EditEvent {
    Start,
    Stop,
}

impl EditPhase {
    pub fn step(&mut self, event: EditEvent) -> Effect {
        let next = match event {
            EditEvent::Start => Self::Editing,
            EditEvent::Stop => Self::Viewing,
        };
        let changed = *self != next;
        *self = next;
        Effect::changed(changed)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SelectedSlot<T> {
    #[default]
    None,
    Selected(T),
}

impl<T> SelectedSlot<T> {
    pub fn selected(&self) -> Option<&T> {
        match self {
            Self::None => None,
            Self::Selected(value) => Some(value),
        }
    }

    pub fn as_ref(&self) -> Option<&T> {
        self.selected()
    }

    pub fn as_mut(&mut self) -> Option<&mut T> {
        match self {
            Self::None => None,
            Self::Selected(value) => Some(value),
        }
    }

    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    pub fn is_some(&self) -> bool {
        matches!(self, Self::Selected(_))
    }

    pub fn is_selected(&self, value: &T) -> bool
    where
        T: PartialEq,
    {
        matches!(self, Self::Selected(current) if current == value)
    }

    pub fn select(&mut self, value: T) -> bool
    where
        T: PartialEq,
    {
        let changed = !self.is_selected(&value);
        *self = Self::Selected(value);
        changed
    }

    pub fn clear(&mut self) -> bool {
        let changed = self.is_some();
        *self = Self::None;
        changed
    }

    pub fn take(&mut self) -> Option<T> {
        match std::mem::take(self) {
            Self::None => None,
            Self::Selected(value) => Some(value),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DisclosurePhase {
    #[default]
    Collapsed,
    Expanded,
}

impl DisclosurePhase {
    pub fn is_expanded(self) -> bool {
        matches!(self, Self::Expanded)
    }
}

pub enum DisclosureEvent {
    Toggle,
    Expand,
    Collapse,
}

impl DisclosurePhase {
    pub fn step(&mut self, event: DisclosureEvent) -> Effect {
        let next = match event {
            DisclosureEvent::Toggle => {
                if self.is_expanded() {
                    Self::Collapsed
                } else {
                    Self::Expanded
                }
            }
            DisclosureEvent::Expand => Self::Expanded,
            DisclosureEvent::Collapse => Self::Collapsed,
        };
        let changed = *self != next;
        *self = next;
        Effect::changed(changed)
    }
}
