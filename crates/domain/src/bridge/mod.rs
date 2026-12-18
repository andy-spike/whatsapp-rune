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
    commands: tokio_mpsc::UnboundedSender<UiCommand>,
    events: std_mpsc::Receiver<BackendEvent>,
}

impl AppBridge {
    pub fn send(&self, command: UiCommand) -> bool {
        self.commands.send(command).is_ok()
    }

    pub fn drain_events(&self, out: &mut Vec<BackendEvent>) -> bool {
        let before = out.len();
        out.extend(self.events.try_iter());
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
    commands: tokio_mpsc::UnboundedReceiver<UiCommand>,
    events: EventSink,
}

impl WorkerBridge {
    pub async fn recv_command(&mut self) -> Option<UiCommand> {
        self.commands.recv().await
    }

    pub fn emit(&self, event: BackendEvent) -> bool {
        self.events.emit(event)
    }

    pub fn sink(&self) -> EventSink {
        self.events.clone()
    }
}
