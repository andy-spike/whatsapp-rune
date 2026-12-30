mod actions;
mod convert;
mod core;
mod errors;
mod expiry;
mod ingest;
mod jid;
mod notification_policy;
mod notifications;
mod outgoing;
mod voip;
mod worker;

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod app_lock_tests;

#[cfg(test)]
mod spell_check_tests;

#[cfg(test)]
mod track_i_tests;

#[cfg(test)]
mod tests_phone;

use std::path::PathBuf;
use std::sync::Arc;

pub use actions::parse_channel_invite_code;
pub use worker::run_worker;

use crate::bridge::{BackendEvent, WorkerBridge};
use crate::media::{ScreenShareProvider, VoipAudioOpener, VoipVideoOpener};
use crate::storage::SqliteChatStore;
use crate::updates::UpdatePolicy;

#[derive(Clone)]
pub struct WorkerConfig {
    pub session_db_path: PathBuf,
    pub media_cache_dir: PathBuf,
    pub voip_audio: Arc<dyn VoipAudioOpener>,
    pub voip_video: Arc<dyn VoipVideoOpener>,
    pub screen_share: Arc<dyn ScreenShareProvider>,
    pub updates: UpdatePolicy,
}

pub fn spawn_worker(
    config: WorkerConfig,
    store: Arc<SqliteChatStore>,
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
                    tracing::warn!(error = %error, "could not start the WhatsApp worker runtime");
                    bridge.emit(BackendEvent::Error {
                        chat: None,
                        message: errors::friendly_action_error(
                            "Couldn't start WhatsApp. Please reopen the app and try again.",
                            &error.to_string(),
                        ),
                    });
                }
            }
        })
        .expect("the OS can spawn a thread")
}
