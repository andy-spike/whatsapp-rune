use super::WorkerConfig;
use super::core::{ChatFlags, Core, LinkingEffect, LinkingEvent, lock};
use super::ingest::{self, Signal};
use super::voip::VoipManager;
use super::{actions, outgoing};
use super::{core, errors, jid};
use crate::bridge::{BackendEvent, OutgoingMediaKind, UiCommand, WorkerBridge};
use crate::domain::{
    AccountSwitchPrompt, AuthPrompt, ChatDraft, ChatFilter, ChatId, ConnectionState, MessageCursor,
    MessageId, full_avatar_path,
};
use crate::storage::{SqliteChatStore, StagedHistoryKey, StagedHistoryMeta};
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
use whatsapp_rust::{HistorySyncDurabilityHook, HistorySyncKey, HistorySyncMetadata, Jid};

const SYNC_IDLE: Duration = Duration::from_secs(20);
const INITIAL_SYNC_IDLE: Duration = Duration::from_secs(45);
const REMOTE_HISTORY_TIMEOUT: Duration = Duration::from_secs(25);
const OUTBOX_DRAIN_TIMEOUT: Duration = Duration::from_secs(3);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
const AVATAR_CONCURRENCY: usize = 4;
const DOWNLOAD_CONCURRENCY: usize = 3;
const PRIORITY_CONCURRENCY: usize = 4;
const AVATAR_BATCH_LIMIT: usize = 80;
const ROUTINE_BACKUP_INTERVAL: Duration = Duration::from_secs(6 * 3600);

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
mod wipe;

pub(crate) use self::durability::recover_staged_chunks;

pub(crate) async fn learn_lid(core: &Core, client: &Client, address: &Jid) {
    let epoch = core.wipe_epoch();
    identities::learn_lid(core, client, address, epoch).await;
}

use self::drafts::*;
use self::durability::*;
use self::events::*;
use self::identities::*;
use self::lifecycle::*;
use self::remote_history::*;
use self::session::*;
use self::sync::*;
use self::tasks::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AppStateSyncHealth {
    Clean,
    NeedsResync,
    Resyncing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AppStateSyncEvent {
    SessionStarted,
    SessionEnded {
        drain: bool,
        pump_timed_out: bool,
    },
    Connected,
    ResyncFinished {
        ok: bool,
    },
    StorageFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AppStateSyncEffect {
    PersistNeedsResync(bool),
    StartResync,
}

pub(super) fn step_app_state_sync(
    current: AppStateSyncHealth,
    event: AppStateSyncEvent,
) -> (AppStateSyncHealth, Vec<AppStateSyncEffect>) {
    match event {
        AppStateSyncEvent::SessionStarted => (
            current,
            vec![AppStateSyncEffect::PersistNeedsResync(true)],
        ),
        AppStateSyncEvent::SessionEnded {
            drain,
            pump_timed_out,
        } => {
            if !drain || pump_timed_out || current != AppStateSyncHealth::Clean {
                (
                    AppStateSyncHealth::NeedsResync,
                    vec![AppStateSyncEffect::PersistNeedsResync(true)],
                )
            } else {
                (
                    AppStateSyncHealth::Clean,
                    vec![AppStateSyncEffect::PersistNeedsResync(false)],
                )
            }
        }
        AppStateSyncEvent::Connected => {
            if current == AppStateSyncHealth::NeedsResync {
                (
                    AppStateSyncHealth::Resyncing,
                    vec![AppStateSyncEffect::StartResync],
                )
            } else {
                (current, Vec::new())
            }
        }
        AppStateSyncEvent::ResyncFinished { ok } => {
            if ok && current == AppStateSyncHealth::Resyncing {
                (AppStateSyncHealth::Clean, Vec::new())
            } else {
                (AppStateSyncHealth::NeedsResync, Vec::new())
            }
        }
        AppStateSyncEvent::StorageFailed => (
            AppStateSyncHealth::NeedsResync,
            vec![AppStateSyncEffect::PersistNeedsResync(true)],
        ),
    }
}

struct Worker {
    core: Arc<Core>,
    session_db: PathBuf,
    session: Option<Session>,
    active_session: ActiveSession,
    signals: mpsc::UnboundedSender<(u64, Signal)>,
    generation: u64,
    account_epoch: u64,
    lifecycle: WorkerPhase,
    app_state_sync: AppStateSyncHealth,
    tasks: JoinSet<()>,
    bg_tasks: JoinSet<()>,
    offline_outbox: mpsc::UnboundedSender<Job>,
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
    pending_account_switch: Option<(Option<String>, Option<String>)>,
    startup_housekeeping: Option<oneshot::Receiver<()>>,
    startup_reads: Option<oneshot::Receiver<()>>,
    update_policy: crate::updates::UpdatePolicy,
    voip: VoipManager,
    draft_writes: DraftWrites,
}

fn startup_housekeeping(core: &Core) {
    let Some((epoch, _db_guard)) = core.begin_blocking_db_work() else {
        return;
    };
    if let Some(flags) = core.checked(core.store.get_wipe_flags())
        && flags.wipe_media
        && !flags.wipe_db
        && !flags.wipe_session
    {
        if core.finish_pending_wipe() {
            let _ = core.checked(core.store.clear_wipe_media());
        }
        if core.is_fenced(epoch) {
            return;
        }
    }
    core.reconcile_unmerged_lid_chats();
    if core.is_fenced(epoch) {
        return;
    }
    let _ = core.checked(
        core.store
            .expire_stale_ongoing_calls(super::core::now().saturating_sub(120)),
    );
    let _ = core.checked(
        core.store
            .prune_pending_mutations_before(super::core::now().saturating_sub(30 * 86_400)),
    );
    if core.is_fenced(epoch) {
        return;
    }
    recover_staged_chunks(core);
    if core.is_fenced(epoch) {
        return;
    }
    core.wake_expiry();
    if let Some(targets) =
        core.checked(core.store.list_pending_mutation_targets_for_existing_messages())
    {
        for (chat, id) in targets {
            if core.is_fenced(epoch) {
                return;
            }
            ingest::apply_pending_mutations(core, &chat, &id);
        }
    }
    if core.is_fenced(epoch) {
        return;
    }
    let _ = core.checked(core.store.scrub_all_deleted_messages());
    let _ = core.checked(core.store.scrub_opened_view_once_messages());
    if core.is_fenced(epoch) {
        return;
    }
    let _ = crate::media::core::cache::remove_stale_part_files(&core.media_dir, Duration::ZERO);
    let _ = crate::media::core::cache::remove_stale_part_files(&core.cache_dir, Duration::ZERO);
    actions::retry_pending_file_deletes(core);
}

pub(crate) fn scrub_opened_view_once_on_shutdown(core: &Core) {
    if core.is_quarantined() {
        return;
    }
    let _ = core.checked(core.store.scrub_opened_view_once_messages());
    actions::retry_pending_file_deletes(core);
}

fn load_secondary_startup_data(core: &Core) {
    let Some((epoch, _db_guard)) = core.begin_blocking_db_work() else {
        return;
    };
    core.load_chats(ChatFilter::Archived);
    if core.is_fenced(epoch) {
        return;
    }
    actions::load_statuses(core);
    if core.is_fenced(epoch) {
        return;
    }
    actions::load_call_logs(core);
}

pub async fn run_worker(config: WorkerConfig, store: Arc<SqliteChatStore>, mut bridge: WorkerBridge) {
    let wipe_clean = core::finish_pending_wipe_before_init(
        store.as_ref(),
        &config.media_cache_dir,
        &config.session_db_path,
    );
    let core = Arc::new(Core::new(store, bridge.sink(), config.media_cache_dir));
    let app_state_sync = if wipe_clean {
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
        if core
            .checked(core.store.get_app_state_needs_resync())
            .unwrap_or(false)
        {
            AppStateSyncHealth::NeedsResync
        } else {
            AppStateSyncHealth::Clean
        }
    } else {
        core.set_quarantined(true);
        core.emit(BackendEvent::LogoutFailed {
            message: "Couldn't finish erasing previous account data. Check disk permissions and try again.".to_owned(),
        });
        AppStateSyncHealth::NeedsResync
    };
    let mut bg_tasks = JoinSet::new();
    let offline_outbox = spawn_offline_outbox(&mut bg_tasks);
    let (signals, mut signal_rx) = mpsc::unbounded_channel();
    let mut worker = Worker {
        core,
        session_db: config.session_db_path,
        session: None,
        active_session: Arc::new(Mutex::new(None)),
        signals,
        generation: 0,
        account_epoch: 0,
        lifecycle: WorkerPhase::Idle,
        app_state_sync,
        tasks: JoinSet::new(),
        bg_tasks,
        offline_outbox,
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
        pending_account_switch: None,
        startup_housekeeping: None,
        startup_reads: None,
        update_policy: config.updates,
        voip: VoipManager::with_media_and_screen(
            config.voip_audio,
            config.voip_video,
            config.screen_share,
        ),
        draft_writes: DraftWrites::default(),
    };
    if wipe_clean {
        worker.run_startup_initialization();
    }
    loop {
        tokio::select! {
            command = bridge.recv_command_with_epoch() => match command {
                None | Some((_, UiCommand::Shutdown)) => break,
                Some((epoch, command)) => {
                    if epoch == worker.account_epoch {
                        worker.command(command).await;
                    }
                }
            },
            Some((generation, signal)) = signal_rx.recv() => {
                if generation == worker.generation && worker.session.is_some() {
                    worker.signal(signal).await;
                }
            }
            Some(_) = worker.tasks.join_next() => {}
            Some(_) = worker.bg_tasks.join_next() => {}
        }
    }
    worker.cancel_exports();
    if let Some(done) = worker.startup_housekeeping.take() {
        let _ = done.await;
    }
    if let Some(done) = worker.startup_reads.take() {
        let _ = done.await;
    }
    flush_drafts(&worker.core, &worker.draft_writes);
    scrub_opened_view_once_on_shutdown(&worker.core);
    worker.end_session(true).await;
    worker.bg_tasks.shutdown().await;
}

impl Worker {
    pub(super) fn run_startup_initialization(&mut self) {
        if !self.core.mark_startup_initialized() {
            return;
        }
        let _ = self.core.checked(self.core.store.fail_all_pending_outgoing());
        self.core.load_chats(ChatFilter::All);
        self.core.load_chats(ChatFilter::Locked);
        actions::load_contacts(&self.core);
        self.core.emit_labels();
        self.core.emit_quick_replies();
        if let Some(drafts) = self.core.checked(self.core.store.list_drafts())
            && !drafts.is_empty()
        {
            self.core.emit(BackendEvent::DraftsLoaded(drafts));
        }
        let _ = self
            .core
            .checked(self.core.store.mark_publishing_scheduled_unconfirmed());
        if let Some(scheduled) = self
            .core
            .checked(self.core.store.list_scheduled_messages(None))
            && !scheduled.is_empty()
        {
            self.core
                .emit(BackendEvent::ScheduledMessagesLoaded(scheduled));
        }
        if let Some(themes) = self.core.checked(self.core.store.list_chat_themes())
            && !themes.is_empty()
        {
            self.core.emit(BackendEvent::ChatThemesLoaded(themes));
        }
        let (housekeeping_done, housekeeping_rx) = oneshot::channel();
        let (housekeeping_bg_done, housekeeping_bg_rx) = oneshot::channel();
        let (reads_done, reads_rx) = oneshot::channel();
        let housekeeping_core = self.core.clone();
        let reads_core = self.core.clone();
        self.spawn_blocking_read(move || {
            startup_housekeeping(&housekeeping_core);
            let _ = housekeeping_done.send(());
            let _ = housekeeping_bg_done.send(());
            load_secondary_startup_data(&reads_core);
            let _ = reads_done.send(());
        });
        let prune_core = self.core.clone();
        self.bg_tasks.spawn(async move {
            let _ = housekeeping_bg_rx.await;
            let _ = tokio::task::spawn_blocking(move || {
                let Some((epoch, _db_guard)) = prune_core.begin_blocking_db_work() else {
                    return;
                };
                if prune_core.is_fenced(epoch) {
                    return;
                }
                prune_core.prune_media_cache(core::MEDIA_CACHE_MAX_BYTES);
            })
            .await;
        });
        self.startup_housekeeping = Some(housekeeping_rx);
        self.startup_reads = Some(reads_rx);
        self.spawn_expiry_scheduler();
        self.spawn_offline_flush_scheduler();
        self.spawn_update_checks(self.update_policy);
        let backfill_core = self.core.clone();
        self.bg_tasks.spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let _ =
                tokio::task::spawn_blocking(move || backfill_media_sha256(&backfill_core)).await;
        });
        self.spawn_routine_backup_task();
    }

    pub(super) fn spawn_offline_flush_scheduler(&mut self) {
        let core = self.core.clone();
        let active_session = self.active_session.clone();
        self.bg_tasks.spawn(async move {
            loop {
                let notified = core.offline_flush_notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if !core.offline_flush_requested() {
                    notified.await;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
                let epoch = core.wipe_epoch();
                if core.is_fenced(epoch) {
                    let _ = core.take_offline_flush_requested();
                    continue;
                }
                let client = lock(&active_session).as_ref().map(|(c, _)| c.clone());
                let Some(client) = client.filter(|c| c.is_logged_in()) else {
                    let _ = core.take_offline_flush_requested();
                    continue;
                };
                actions::flush_offline_queue(core.clone(), client).await;
            }
        });
    }

    pub(super) fn spawn_routine_backup_task(&mut self) {
        let backup_core = self.core.clone();
        self.bg_tasks.spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            loop {
                let step_core = backup_core.clone();
                let result = tokio::task::spawn_blocking(move || {
                    let Some((epoch, _db_guard)) = step_core.begin_blocking_db_work() else {
                        return Ok(None);
                    };
                    if step_core.is_fenced(epoch) {
                        return Ok(None);
                    }
                    step_core.store.create_routine_backup_if_due(core::now())
                })
                .await;
                match result {
                    Ok(Ok(Some(_))) => tracing::info!("created routine database backup"),
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        tracing::warn!(%error, "could not create routine database backup")
                    }
                    Err(error) => tracing::warn!(%error, "routine database backup task failed"),
                }
                tokio::time::sleep(ROUTINE_BACKUP_INTERVAL).await;
            }
        });
    }
}

pub(crate) fn backfill_media_sha256(core: &Core) {
    let Some((epoch, _db_guard)) = core.begin_blocking_db_work() else {
        return;
    };
    let mut after_row_id = 0i64;
    loop {
        if core.is_fenced(epoch) {
            return;
        }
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
        if core.is_fenced(epoch) {
            return;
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
#[cfg(test)]
mod tests_wave2;
#[cfg(test)]
mod tests_wave3;
#[cfg(test)]
mod tests_wave5;
#[cfg(test)]
mod tests_wave8;
#[cfg(test)]
mod tests_wave9;
#[cfg(test)]
mod tests_wave10;
