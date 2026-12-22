use std::sync::mpsc::{self, Receiver};

use rune::{Tray, TrayEvent, TrayItem, TraySpec};

use super::APP_ID;
use crate::domain::WakeFn;

pub mod state;

mod icon;

use state::{TrayEffect, TrayEvent as StateEvent, TrayState, transition_tray};

const TITLE: &str = "WhatsApp";
const SHOW: &str = "show";
const HIDE: &str = "hide";
const LOCK_NOW: &str = "lock-now";
const QUIT: &str = "quit";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    ShowWindow,
    HideWindow,
    ToggleWindow,
    LockNow,
    Quit,
}

fn menu(state: TrayState, lock_enabled: bool) -> Vec<TrayItem> {
    let toggle = if state.window().is_visible() {
        TrayItem::action(HIDE, "Hide window")
    } else {
        TrayItem::action(SHOW, "Show window")
    };
    let mut items = vec![
        TrayItem::action("status", state.tooltip()).enabled(false),
        TrayItem::Separator,
        toggle,
    ];
    if lock_enabled {
        items.push(TrayItem::action(LOCK_NOW, "Lock now"));
    }
    items.push(TrayItem::action(QUIT, "Quit"));
    items
}

fn synced_state(unread: u32, connected: bool, window_visible: bool) -> TrayState {
    let (state, _) = transition_tray(
        TrayState::default(),
        StateEvent::Sync {
            unread,
            connected,
            window_visible,
        },
    );
    state
}

pub fn build_tray_spec(
    unread: u32,
    connected: bool,
    window_visible: bool,
    lock_enabled: bool,
) -> TraySpec {
    let state = synced_state(unread, connected, window_visible);
    TraySpec::new(APP_ID, TITLE, icon::icon(state.unread(), state.connected()))
        .tooltip(state.tooltip())
        .menu(menu(state, lock_enabled))
}

pub fn update_tray(
    tray: &Tray,
    unread: u32,
    connected: bool,
    window_visible: bool,
    lock_enabled: bool,
) {
    let (_, effects) = transition_tray(
        TrayState::default(),
        StateEvent::Sync {
            unread,
            connected,
            window_visible,
        },
    );
    for effect in effects {
        match effect {
            TrayEffect::Icon { unread, connected } => {
                let _ = tray.set_icon(icon::icon(unread, connected));
            }
            TrayEffect::Tooltip { unread, connected } => {
                let state = TrayState::from_parts(unread, connected, false);
                tray.set_tooltip(state.tooltip());
            }
            TrayEffect::Menu {
                unread,
                connected,
                window_visible,
            } => {
                let state = TrayState::from_parts(unread, connected, window_visible);
                tray.set_menu(menu(state, lock_enabled));
            }
        }
    }
}

fn action_for(event: &TrayEvent) -> Option<TrayAction> {
    match event {
        TrayEvent::Activate { .. } => Some(TrayAction::ToggleWindow),
        TrayEvent::Menu(id) => match id.as_str() {
            SHOW => Some(TrayAction::ShowWindow),
            HIDE => Some(TrayAction::HideWindow),
            LOCK_NOW => Some(TrayAction::LockNow),
            QUIT => Some(TrayAction::Quit),
            _ => None,
        },
        _ => None,
    }
}

pub fn spawn_tray(
    unread: u32,
    connected: bool,
    lock_enabled: bool,
    wake: Option<WakeFn>,
) -> Option<(Tray, Receiver<TrayAction>)> {
    let (tx, rx) = mpsc::channel();
    let tray = Tray::new(build_tray_spec(unread, connected, true, lock_enabled), move |event| {
        if let Some(action) = action_for(&event)
            && tx.send(action).is_ok()
            && let Some(wake) = &wake
        {
            wake();
        }
    })
    .ok()?;
    Some((tray, rx))
}
