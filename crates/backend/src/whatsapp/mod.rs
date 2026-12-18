mod actions;
mod convert;
mod core;
mod ingest;
mod jid;
mod outgoing;
mod voip;
mod worker;

#[cfg(test)]
pub(crate) mod test_support;

use std::path::PathBuf;
use std::sync::Arc;

pub use actions::parse_channel_invite_code;
pub use worker::run_worker;

use crate::bridge::{BackendEvent, WorkerBridge};
use crate::media::VoipAudioOpener;
use crate::storage::ChatStore;

#[derive(Clone)]
pub struct WorkerConfig {
    pub session_db_path: PathBuf,
    pub media_cache_dir: PathBuf,
    pub voip_audio: Arc<dyn VoipAudioOpener>,
}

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
