//! WhatsApp transport worker: owns the `whatsapp-rust` client, consumes
//! [`UiCommand`](crate::bridge::UiCommand)s and emits [`BackendEvent`](crate::bridge::BackendEvent)s.
//!
//! The worker does nothing on the network until it receives `Connect`; cached chats and
//! settings are emitted as soon as it starts.

mod actions;
mod convert;
mod core;
mod ingest;
mod jid;
mod outgoing;
mod worker;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;

pub use worker::run_worker;

use crate::bridge::{BackendEvent, WorkerBridge};
use crate::storage::ChatStore;

#[derive(Clone, Debug)]
pub struct WorkerConfig {
    /// `whatsapp-rust`'s session database. Deleted on logout.
    pub session_db_path: PathBuf,
    /// Downloaded and sent media are kept in a `wa/` subdirectory, removed on logout.
    pub media_cache_dir: PathBuf,
}

/// Runs [`run_worker`] on its own thread and Tokio runtime until `UiCommand::Shutdown` or
/// until the UI drops its bridge.
pub fn spawn_worker(
    config: WorkerConfig,
    store: Arc<dyn ChatStore>,
    bridge: WorkerBridge,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("whatsapp-worker".into())
        .spawn(move || {
            match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("whatsapp-rt")
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(run_worker(config, store, bridge)),
                Err(error) => {
                    bridge.emit(BackendEvent::Error {
                        chat: None,
                        message: format!("Could not start the WhatsApp worker: {error}"),
                    });
                }
            }
        })
        .expect("the OS can spawn a thread")
}
