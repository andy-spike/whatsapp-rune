#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayWindow {
    Visible,
    Hidden,
}

impl TrayWindow {
    pub fn is_visible(self) -> bool {
        matches!(self, Self::Visible)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayState {
    Disconnected { unread: u32, window: TrayWindow },
    Connected { unread: u32, window: TrayWindow },
}

impl Default for TrayState {
    fn default() -> Self {
        Self::Disconnected {
            unread: 0,
            window: TrayWindow::Hidden,
        }
    }
}

impl TrayState {
    pub fn from_parts(unread: u32, connected: bool, window_visible: bool) -> Self {
        let window = if window_visible {
            TrayWindow::Visible
        } else {
            TrayWindow::Hidden
        };
        if connected {
            Self::Connected { unread, window }
        } else {
            Self::Disconnected { unread, window }
        }
    }

    pub fn unread(self) -> u32 {
        match self {
            Self::Disconnected { unread, .. } | Self::Connected { unread, .. } => unread,
        }
    }

    pub fn connected(self) -> bool {
        matches!(self, Self::Connected { .. })
    }

    pub fn window(self) -> TrayWindow {
        match self {
            Self::Disconnected { window, .. } | Self::Connected { window, .. } => window,
        }
    }

    pub fn with_unread(self, unread: u32) -> Self {
        match self {
            Self::Disconnected { window, .. } => Self::Disconnected { unread, window },
            Self::Connected { window, .. } => Self::Connected { unread, window },
        }
    }

    pub fn with_connected(self, connected: bool) -> Self {
        let unread = self.unread();
        let window = self.window();
        if connected {
            Self::Connected { unread, window }
        } else {
            Self::Disconnected { unread, window }
        }
    }

    pub fn with_window(self, window: TrayWindow) -> Self {
        let unread = self.unread();
        match self {
            Self::Disconnected { .. } => Self::Disconnected { unread, window },
            Self::Connected { .. } => Self::Connected { unread, window },
        }
    }

    pub fn tooltip(self) -> String {
        let (connected, unread) = (self.connected(), self.unread());
        let status = match (connected, unread) {
            (false, _) => "Disconnected".to_owned(),
            (true, 0) => "Connected".to_owned(),
            (true, 1) => "1 unread message".to_owned(),
            (true, n) => format!("{n} unread messages"),
        };
        format!("WhatsApp: {status}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    Sync {
        unread: u32,
        connected: bool,
        window_visible: bool,
    },
    UnreadChanged(u32),
    ConnectionChanged(bool),
    WindowVisibilityChanged(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEffect {
    Icon {
        unread: u32,
        connected: bool,
    },
    Tooltip {
        unread: u32,
        connected: bool,
    },
    Menu {
        unread: u32,
        connected: bool,
        window_visible: bool,
    },
}

impl TrayEffect {
    fn full(state: TrayState) -> Vec<Self> {
        let unread = state.unread();
        let connected = state.connected();
        vec![
            Self::Icon { unread, connected },
            Self::Tooltip { unread, connected },
            Self::Menu {
                unread,
                connected,
                window_visible: state.window().is_visible(),
            },
        ]
    }
}

pub fn transition_tray(state: TrayState, event: TrayEvent) -> (TrayState, Vec<TrayEffect>) {
    let (next, effects) = match event {
        TrayEvent::Sync {
            unread,
            connected,
            window_visible,
        } => {
            let next = TrayState::from_parts(unread, connected, window_visible);
            let effects = TrayEffect::full(next);
            (next, effects)
        }
        TrayEvent::UnreadChanged(unread) => {
            let next = state.with_unread(unread);
            let effects = TrayEffect::full(next);
            (next, effects)
        }
        TrayEvent::ConnectionChanged(connected) => {
            let next = state.with_connected(connected);
            let effects = TrayEffect::full(next);
            (next, effects)
        }
        TrayEvent::WindowVisibilityChanged(window_visible) => {
            let window = if window_visible {
                TrayWindow::Visible
            } else {
                TrayWindow::Hidden
            };
            let next = state.with_window(window);
            let effects = vec![TrayEffect::Menu {
                unread: next.unread(),
                connected: next.connected(),
                window_visible,
            }];
            (next, effects)
        }
    };
    (next, effects)
}
