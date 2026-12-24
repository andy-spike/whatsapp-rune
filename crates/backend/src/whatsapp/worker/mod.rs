use super::WorkerConfig;
use super::core::{ChatFlags, Core, LinkingEffect, LinkingEvent, lock};
use super::ingest::{self, Signal};
use super::voip::VoipManager;
use super::{actions, outgoing};
use super::{core, errors, jid};
use crate::bridge::{BackendEvent, OutgoingMediaKind, UiCommand, WorkerBridge};
use crate::domain::{
    AuthPrompt, ChatDraft, ChatFilter, ChatId, ConnectionState, MessageCursor, MessageId,
    full_avatar_path,
};
use crate::storage::{ChatStore, StagedHistoryKey, StagedHistoryMeta};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio::task::{JoinHandle, JoinSet};
use whatsapp_rust::InboundDurabilityHook;
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::prelude::wa::device_props::PlatformType;
use whatsapp_rust::prelude::{Bot, Client, SqliteStore};
use whatsapp_rust::types::events::{Event, EventHandler, InboundMessage};
use whatsapp_rust::wacore::store::device::{DevicePropsOverride, default_history_sync_config};
use whatsapp_rust::wacore_binary::JidExt;
use whatsapp_rust::{HistorySyncDurabilityHook, HistorySyncKey, HistorySyncMetadata};

const SYNC_IDLE: Duration = Duration::from_secs(20);
const INITIAL_SYNC_IDLE: Duration = Duration::from_secs(45);
const REMOTE_HISTORY_TIMEOUT: Duration = Duration::from_secs(25);
const OUTBOX_DRAIN_TIMEOUT: Duration = Duration::from_secs(3);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
const AVATAR_CONCURRENCY: usize = 4;
const DOWNLOAD_CONCURRENCY: usize = 3;
const PRIORITY_CONCURRENCY: usize = 4;
const AVATAR_BATCH_LIMIT: usize = 80;

mod commands;
mod drafts;
mod durability;
mod events;
mod expiry;
mod identities;
mod lifecycle;
mod remote_history;
mod session;
mod signals;
mod sync;
mod tasks;
mod updates;

pub(crate) use self::durability::recover_staged_chunks;
pub(crate) use self::identities::learn_lid;

use self::drafts::*;
use self::durability::*;
use self::events::*;
use self::identities::*;
use self::lifecycle::*;
use self::remote_history::*;
use self::session::*;
use self::sync::*;
use self::tasks::*;

struct Worker {
    core: Arc<Core>,
    session_db: PathBuf,
    session: Option<Session>,
    signals: mpsc::UnboundedSender<(u64, Signal)>,
    generation: u64,
    lifecycle: WorkerPhase,
    tasks: JoinSet<()>,
    downloads: Downloads,
    status_downloads: Arc<Mutex<HashSet<MessageId>>>,
    export_cancels: Arc<Mutex<HashMap<u64, Arc<std::sync::atomic::AtomicBool>>>>,
    remote_history_in_flight: Arc<Mutex<HashMap<ChatId, RemoteHistoryRequest>>>,
    avatar_checked: Arc<Mutex<HashSet<(ChatId, bool)>>>,
    avatar_in_flight: Arc<Mutex<HashSet<(ChatId, bool)>>>,
    group_info_in_flight: Arc<Mutex<HashSet<ChatId>>>,
    latest_search_request: Arc<AtomicU64>,
    avatar_permits: Arc<Semaphore>,
    download_permits: Arc<Semaphore>,
    priority_avatar_permits: Arc<Semaphore>,
    priority_download_permits: Arc<Semaphore>,
    online: bool,
    open_chat: Option<ChatId>,
    pairing_phone: Option<String>,
    startup_housekeeping: Option<oneshot::Receiver<()>>,
    startup_reads: Option<oneshot::Receiver<()>>,
    voip: VoipManager,
    draft_writes: DraftWrites,
}

fn startup_housekeeping(core: &Core) {
    let _ = core.checked(core.store.fail_all_pending_outgoing());
    let _ = core.checked(
        core.store
            .expire_stale_ongoing_calls(super::core::now().saturating_sub(120)),
    );
    let _ = core.checked(
        core.store
            .prune_pending_mutations_before(super::core::now().saturating_sub(30 * 86_400)),
    );
    recover_staged_chunks(core);
}

fn load_secondary_startup_data(core: &Core) {
    core.load_chats(ChatFilter::Archived);
    core.load_chats(ChatFilter::Locked);
    actions::load_statuses(core);
    actions::load_call_logs(core);
}

pub async fn run_worker(config: WorkerConfig, store: Arc<dyn ChatStore>, mut bridge: WorkerBridge) {
    let core = Arc::new(Core::new(store, bridge.sink(), config.media_cache_dir));
    if let Some(error) = core.settings_load_error() {
        core.emit(BackendEvent::SettingsLoadFailed {
            message: errors::friendly_action_error(
                "Couldn't load your settings. Try again.",
                &error,
            ),
        });
    } else {
        core.emit(BackendEvent::SettingsLoaded(core.settings()));
    }
    core.load_chats(ChatFilter::All);
    actions::load_contacts(&core);
    core.emit_labels();
    core.emit_quick_replies();
    if let Some(drafts) = core.checked(core.store.list_drafts())
        && !drafts.is_empty()
    {
        core.emit(BackendEvent::DraftsLoaded(drafts));
    }
    let _ = core
        .checked(core.store.mark_publishing_scheduled_unconfirmed());
    if let Some(scheduled) = core.checked(core.store.list_scheduled_messages(None))
        && !scheduled.is_empty()
    {
        core.emit(BackendEvent::ScheduledMessagesLoaded(scheduled));
    }
    if let Some(themes) = core.checked(core.store.list_chat_themes())
        && !themes.is_empty()
    {
        core.emit(BackendEvent::ChatThemesLoaded(themes));
    }

    let (signals, mut signal_rx) = mpsc::unbounded_channel();
    let mut worker = Worker {
        core,
        session_db: config.session_db_path,
        session: None,
        signals,
        generation: 0,
        lifecycle: WorkerPhase::Idle,
        tasks: JoinSet::new(),
        downloads: Downloads::default(),
        status_downloads: Arc::new(Mutex::new(HashSet::new())),
        export_cancels: Arc::new(Mutex::new(HashMap::new())),
        remote_history_in_flight: Arc::new(Mutex::new(HashMap::new())),
        avatar_checked: Arc::new(Mutex::new(HashSet::new())),
        avatar_in_flight: Arc::new(Mutex::new(HashSet::new())),
        group_info_in_flight: Arc::new(Mutex::new(HashSet::new())),
        latest_search_request: Arc::new(AtomicU64::new(0)),
        avatar_permits: Arc::new(Semaphore::new(AVATAR_CONCURRENCY)),
        download_permits: Arc::new(Semaphore::new(DOWNLOAD_CONCURRENCY)),
        priority_avatar_permits: Arc::new(Semaphore::new(PRIORITY_CONCURRENCY)),
        priority_download_permits: Arc::new(Semaphore::new(PRIORITY_CONCURRENCY)),
        online: false,
        open_chat: None,
        pairing_phone: None,
        startup_housekeeping: None,
        startup_reads: None,
        voip: VoipManager::with_media_and_screen(
            config.voip_audio,
            config.voip_video,
            config.screen_share,
        ),
        draft_writes: DraftWrites::default(),
    };
    let (housekeeping_done, housekeeping_rx) = oneshot::channel();
    let (reads_done, reads_rx) = oneshot::channel();
    let housekeeping_core = worker.core.clone();
    let reads_core = worker.core.clone();
    worker.spawn_blocking_read(move || {
        startup_housekeeping(&housekeeping_core);
        let _ = housekeeping_done.send(());
        load_secondary_startup_data(&reads_core);
        let _ = reads_done.send(());
    });
    worker.startup_housekeeping = Some(housekeeping_rx);
    worker.startup_reads = Some(reads_rx);
    worker.spawn_expiry_scheduler();
    worker.spawn_update_checks(config.updates);
    let backfill_core = worker.core.clone();
    worker.tasks.spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let _ = tokio::task::spawn_blocking(move || backfill_media_sha256(&backfill_core)).await;
    });
    loop {
        tokio::select! {
            command = bridge.recv_command() => match command {
                None | Some(UiCommand::Shutdown) => break,
                Some(command) => worker.command(command).await,
            },
            Some((generation, signal)) = signal_rx.recv() => {
                if generation == worker.generation && worker.session.is_some() {
                    worker.signal(signal).await;
                }
            }
            Some(_) = worker.tasks.join_next() => {}
        }
    }
    if let Some(done) = worker.startup_housekeeping.take() {
        let _ = done.await;
    }
    if let Some(done) = worker.startup_reads.take() {
        let _ = done.await;
    }
    flush_drafts(&worker.core, &worker.draft_writes);
    worker.end_session(true).await;
}

pub(crate) fn backfill_media_sha256(core: &Core) {
    let mut after_row_id = 0i64;
    loop {
        let batch = match core.store.list_unindexed_media_raw_after(after_row_id, 500) {
            Ok(batch) => batch,
            Err(error) => {
                tracing::warn!(%error, "could not scan unindexed media hashes");
                return;
            }
        };
        if batch.is_empty() {
            return;
        }
        let mut entries = Vec::new();
        for (row_id, chat_id, message_id, raw) in batch {
            after_row_id = row_id;
            let Ok(message) = whatsapp_rust::waproto::codec::message_decode(&raw) else {
                continue;
            };
            if let Some(hash) = actions::media_file_sha256(&message) {
                entries.push((chat_id, message_id, hash.to_vec()));
            }
        }
        if !entries.is_empty()
            && let Err(error) = core.store.set_media_sha256_batch(&entries)
        {
            tracing::warn!(%error, "could not index media hashes");
            return;
        }
    }
}

#[cfg(test)]
mod tests;
