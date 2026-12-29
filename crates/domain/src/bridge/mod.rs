use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc as std_mpsc;

use tokio::sync::mpsc as tokio_mpsc;

mod commands;
mod events;

pub use crate::domain::{OutgoingMediaKind, WakeFn};
pub use commands::UiCommand;
pub use events::BackendEvent;

pub fn channel(wake: Option<WakeFn>) -> (AppBridge, WorkerBridge) {
    let (command_tx, command_rx) = tokio_mpsc::unbounded_channel();
    let (event_tx, event_rx) = std_mpsc::channel();
    (
        AppBridge {
            commands: command_tx,
            events: event_rx,
            account_epoch: AtomicU64::new(0),
        },
        WorkerBridge {
            commands: command_rx,
            events: EventSink {
                events: event_tx,
                wake,
            },
        },
    )
}

#[derive(Debug)]
pub struct AppBridge {
    commands: tokio_mpsc::UnboundedSender<(u64, UiCommand)>,
    events: std_mpsc::Receiver<BackendEvent>,
    account_epoch: AtomicU64,
}

impl AppBridge {
    pub fn send(&self, command: UiCommand) -> bool {
        let epoch = self.account_epoch.load(Ordering::Acquire);
        self.commands.send((epoch, command)).is_ok()
    }

    pub fn try_recv_event(&self) -> Option<BackendEvent> {
        let event = self.events.try_recv().ok()?;
        if matches!(event, BackendEvent::LoggedOut) {
            self.account_epoch.fetch_add(1, Ordering::AcqRel);
        }
        Some(event)
    }

    pub fn drain_events(&self, out: &mut Vec<BackendEvent>) -> bool {
        let before = out.len();
        while let Some(event) = self.try_recv_event() {
            out.push(event);
        }
        out.len() > before
    }
}

#[derive(Clone)]
pub struct EventSink {
    events: std_mpsc::Sender<BackendEvent>,
    wake: Option<WakeFn>,
}

impl EventSink {
    pub fn emit(&self, event: BackendEvent) -> bool {
        let sent = self.events.send(event).is_ok();
        if sent && let Some(wake) = &self.wake {
            wake();
        }
        sent
    }
}

pub struct WorkerBridge {
    commands: tokio_mpsc::UnboundedReceiver<(u64, UiCommand)>,
    events: EventSink,
}

impl WorkerBridge {
    pub async fn recv_command_with_epoch(&mut self) -> Option<(u64, UiCommand)> {
        self.commands.recv().await
    }

    pub async fn recv_command(&mut self) -> Option<UiCommand> {
        self.recv_command_with_epoch().await.map(|(_, cmd)| cmd)
    }

    pub fn emit(&self, event: BackendEvent) -> bool {
        self.events.emit(event)
    }

    pub fn sink(&self) -> EventSink {
        self.events.clone()
    }
}
