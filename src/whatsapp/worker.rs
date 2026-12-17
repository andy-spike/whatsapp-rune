use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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

use super::WorkerConfig;
use super::core::{ChatFlags, Core, lock};
use super::ingest::{self, Signal};
use super::voip::VoipManager;
use super::{actions, outgoing};
use crate::bridge::{BackendEvent, OutgoingMediaKind, UiCommand, WorkerBridge};
use crate::domain::{
    AuthPrompt, ChatFilter, ChatId, ConnectionState, MessageCursor, MessageId, full_avatar_path,
};
use crate::storage::{ChatStore, StagedHistoryKey, StagedHistoryMeta};

const SYNC_IDLE: Duration = Duration::from_secs(20);
const REMOTE_HISTORY_TIMEOUT: Duration = Duration::from_secs(25);
const OUTBOX_DRAIN_TIMEOUT: Duration = Duration::from_secs(3);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
const AVATAR_CONCURRENCY: usize = 4;
const DOWNLOAD_CONCURRENCY: usize = 3;
const PRIORITY_CONCURRENCY: usize = 4;
const AVATAR_BATCH_LIMIT: usize = 80;

struct Forward(mpsc::UnboundedSender<Arc<Event>>);

struct Durable {
    core: Arc<Core>,
}

struct HistoryDurable {
    core: Arc<Core>,
}

fn staged_key(key: &HistorySyncKey) -> StagedHistoryKey {
    StagedHistoryKey {
        chat: key.chat.clone(),
        sender: key.sender.clone(),
        id: key.id.clone(),
    }
}

fn staged_meta(meta: &HistorySyncMetadata<'_>) -> StagedHistoryMeta {
    StagedHistoryMeta {
        sync_type: meta.sync_type,
        chunk_order: meta.chunk_order,
        progress: meta.progress,
        session_id: meta.peer_data_request_session_id.map(str::to_owned),
    }
}

#[async_trait::async_trait]
impl HistorySyncDurabilityHook for HistoryDurable {
    async fn on_notification(
        &self,
        key: &HistorySyncKey,
        metadata: &HistorySyncMetadata<'_>,
        notification: &[u8],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let core = self.core.clone();
        let key = staged_key(key);
        let meta = staged_meta(metadata);
        let owned = notification.to_vec();
        let created_at = super::core::now();
        tokio::task::spawn_blocking(move || {
            core.store
                .stage_history_notification(&key, &meta, &owned, created_at)
        })
        .await??;
        Ok(())
    }

    async fn on_compressed_chunk(
        &self,
        key: &HistorySyncKey,
        metadata: &HistorySyncMetadata<'_>,
        compressed: &[u8],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let core = self.core.clone();
        let key = staged_key(key);
        let meta = staged_meta(metadata);
        let owned = compressed.to_vec();
        let created_at = super::core::now();
        tokio::task::spawn_blocking(move || {
            core.store
                .stage_history_chunk(&key, &meta, &owned, created_at)
        })
        .await??;
        Ok(())
    }
}

pub(crate) fn recover_staged_chunks(core: &Core) {
    let Some(chunks) = core.checked(core.store.list_pending_staged_history_chunks()) else {
        return;
    };
    for chunk in chunks {
        match ingest::history_stream(
            core,
            &chunk.compressed,
            whatsapp_rust::wacore::history_sync::MAX_DECOMPRESSED,
        ) {
            Ok(_) => {
                let _ = core.checked(core.store.mark_staged_history_ingested_by_key(&chunk.key));
            }
            Err(error) => {
                tracing::error!(
                    sync_type = ?chunk.meta.sync_type,
                    chunk_order = ?chunk.meta.chunk_order,
                    %error,
                    "discarded corrupt staged history chunk"
                );
                let _ = core.checked(core.store.mark_staged_history_ingested_by_key(&chunk.key));
            }
        }
    }
}

#[async_trait::async_trait]
impl InboundDurabilityHook for Durable {
    async fn on_messages(
        &self,
        client: Arc<Client>,
        batch: &[InboundMessage],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        learn_batch_identities(&self.core, &client, batch).await;
        let core = self.core.clone();
        let owned = batch.to_vec();
        let failures_before = core.storage_failures();
        let failed = tokio::task::spawn_blocking(move || {
            ingest::persist_batch(&core, &owned);
            core.storage_failures() != failures_before
        })
        .await?;
        if failed {
            return Err("could not save incoming messages; WhatsApp will resend them".into());
        }
        Ok(())
    }
}

async fn learn_batch_identities(core: &Core, client: &Client, batch: &[InboundMessage]) {
    if core.own().pn.is_none() {
        core.set_own(client.pn().as_ref(), client.lid().as_ref());
    }
    for inbound in batch {
        for address in [&inbound.info.source.chat, &inbound.info.source.sender] {
            learn_lid(core, client, address).await;
        }
    }
}

pub(super) async fn learn_lid(core: &Core, client: &Client, address: &whatsapp_rust::Jid) {
    if !address.is_lid() || address.is_group() || core.knows_lid(&address.to_non_ad_string()) {
        return;
    }
    if let Ok(Some(entry)) = client.get_lid_pn_entry(address).await
        && let Some(pn) = super::jid::parse(&format!("{}@s.whatsapp.net", entry.phone_number))
    {
        core.learn(address, &pn);
    }
}

impl EventHandler for Forward {
    fn handle_event(&self, event: Arc<Event>) {
        if self.0.send(event).is_err() {
            tracing::warn!("dropped a WhatsApp event because the event pump has stopped");
        }
    }
}

type Job = Pin<Box<dyn Future<Output = ()> + Send>>;

struct Session {
    client: Arc<Client>,
    handle: whatsapp_rust::bot::BotHandle,
    stop: oneshot::Sender<bool>,
    pump: JoinHandle<()>,
    outbox: mpsc::UnboundedSender<Job>,
    outbox_task: JoinHandle<()>,
    started_at: i64,
    replayed_staged_notifications: bool,
    ended: bool,
    disconnected: bool,
}

type Downloads = Arc<Mutex<HashSet<(ChatId, MessageId)>>>;

struct RemoteHistoryRequest {
    session_id: Option<String>,
    before: MessageCursor,
    limit: usize,
}

struct Worker {
    core: Arc<Core>,
    session_db: PathBuf,
    session: Option<Session>,
    signals: mpsc::UnboundedSender<(u64, Signal)>,
    generation: u64,
    tasks: JoinSet<()>,
    downloads: Downloads,
    status_downloads: Arc<Mutex<HashSet<MessageId>>>,
    remote_history_in_flight: Arc<Mutex<HashMap<ChatId, RemoteHistoryRequest>>>,
    avatar_checked: Arc<Mutex<HashSet<(ChatId, bool)>>>,
    avatar_in_flight: Arc<Mutex<HashSet<(ChatId, bool)>>>,
    group_info_in_flight: Arc<Mutex<HashSet<ChatId>>>,
    pairing_in_flight: Arc<AtomicBool>,
    latest_search_request: Arc<AtomicU64>,
    avatar_permits: Arc<Semaphore>,
    download_permits: Arc<Semaphore>,
    priority_avatar_permits: Arc<Semaphore>,
    priority_download_permits: Arc<Semaphore>,
    online: bool,
    open_chat: Option<ChatId>,
    voip: VoipManager,
}

pub async fn run_worker(config: WorkerConfig, store: Arc<dyn ChatStore>, mut bridge: WorkerBridge) {
    let core = Arc::new(Core::new(store, bridge.sink(), config.media_cache_dir));
    let _ = core.checked(core.store.fail_all_pending_outgoing());
    let _ = core.checked(
        core.store
            .prune_pending_mutations_before(super::core::now().saturating_sub(30 * 86_400)),
    );
    core.emit(BackendEvent::SettingsLoaded(core.settings()));
    recover_staged_chunks(&core);
    core.load_chats(ChatFilter::All);
    core.load_chats(ChatFilter::Archived);
    core.load_chats(ChatFilter::Locked);
    core.emit_labels();
    actions::load_statuses(&core);
    actions::load_call_logs(&core);

    let (signals, mut signal_rx) = mpsc::unbounded_channel();
    let mut worker = Worker {
        core,
        session_db: config.session_db_path,
        session: None,
        signals,
        generation: 0,
        tasks: JoinSet::new(),
        downloads: Downloads::default(),
        status_downloads: Arc::new(Mutex::new(HashSet::new())),
        remote_history_in_flight: Arc::new(Mutex::new(HashMap::new())),
        avatar_checked: Arc::new(Mutex::new(HashSet::new())),
        avatar_in_flight: Arc::new(Mutex::new(HashSet::new())),
        group_info_in_flight: Arc::new(Mutex::new(HashSet::new())),
        pairing_in_flight: Arc::new(AtomicBool::new(false)),
        latest_search_request: Arc::new(AtomicU64::new(0)),
        avatar_permits: Arc::new(Semaphore::new(AVATAR_CONCURRENCY)),
        download_permits: Arc::new(Semaphore::new(DOWNLOAD_CONCURRENCY)),
        priority_avatar_permits: Arc::new(Semaphore::new(PRIORITY_CONCURRENCY)),
        priority_download_permits: Arc::new(Semaphore::new(PRIORITY_CONCURRENCY)),
        online: false,
        open_chat: None,
        voip: VoipManager::new(),
    };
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
    worker.end_session(true).await;
}

async fn pump(
    core: Arc<Core>,
    client: Arc<Client>,
    mut events: mpsc::UnboundedReceiver<Arc<Event>>,
    mut stop: oneshot::Receiver<bool>,
    generation: u64,
    signals: mpsc::UnboundedSender<(u64, Signal)>,
) {
    let mut syncing = false;
    loop {
        let event = tokio::select! {
            biased;
            drain = &mut stop => {
                if drain.unwrap_or(false) {
                    while let Ok(event) = events.try_recv() {
                        learn_identities(&core, &client, &event).await;
                        let _ = process_event(&core, event).await;
                    }
                }
                break;
            }
            event = events.recv() => event,
            () = tokio::time::sleep(SYNC_IDLE), if syncing => {
                syncing = false;
                if client.is_logged_in() {
                    core.emit(BackendEvent::ConnectionChanged(ConnectionState::Connected));
                }
                continue;
            }
        };
        let Some(event) = event else { break };
        learn_identities(&core, &client, &event).await;
        let results = process_event(&core, event).await;
        for signal in results {
            if let Signal::Syncing { done } = signal {
                syncing = !done;
                if done {
                    core.emit(BackendEvent::ConnectionChanged(ConnectionState::Connected));
                    let _ = signals.send((generation, Signal::RefreshAvatars));
                }
            } else if signals.send((generation, signal)).is_err() {
                return;
            }
        }
    }
}

async fn process_event(core: &Arc<Core>, event: Arc<Event>) -> Vec<Signal> {
    if matches!(&*event, Event::HistorySync(_)) {
        let core = core.clone();
        tokio::task::spawn_blocking(move || ingest::handle(&core, &event))
            .await
            .unwrap_or_else(|error| {
                tracing::error!(%error, "history sync ingestion failed");
                Vec::new()
            })
    } else {
        ingest::handle(core, &event)
    }
}

async fn learn_identities(core: &Core, client: &Client, event: &Event) {
    if core.own().pn.is_none() {
        core.set_own(client.pn().as_ref(), client.lid().as_ref());
    }
    for address in event_addresses(event) {
        learn_lid(core, client, address).await;
    }
}

fn event_addresses(event: &Event) -> Vec<&whatsapp_rust::Jid> {
    let mut addresses = Vec::new();
    match event {
        Event::Messages(batch) => {
            for inbound in batch.iter() {
                addresses.push(&inbound.info.source.chat);
                addresses.push(&inbound.info.source.sender);
            }
        }
        Event::Receipt(receipt) => {
            addresses.push(&receipt.source.chat);
            addresses.push(&receipt.source.sender);
        }
        Event::ChatPresence(update) => {
            addresses.push(&update.source.chat);
            addresses.push(&update.source.sender);
        }
        Event::Presence(update) => addresses.push(&update.from),
        Event::UndecryptableMessage(update) => {
            addresses.push(&update.info.source.chat);
            addresses.push(&update.info.source.sender);
        }
        Event::PinUpdate(u) => addresses.push(&u.jid),
        Event::MuteUpdate(u) => addresses.push(&u.jid),
        Event::ArchiveUpdate(u) => addresses.push(&u.jid),
        Event::LockChatUpdate(u) => addresses.push(&u.jid),
        Event::LabelAssociationUpdate(u) => addresses.push(&u.chat_jid),
        Event::MarkChatAsReadUpdate(u) => addresses.push(&u.jid),
        Event::DeleteChatUpdate(u) => addresses.push(&u.jid),
        Event::ClearChatUpdate(u) => addresses.push(&u.jid),
        Event::StarUpdate(u) => addresses.push(&u.chat_jid),
        Event::DeleteMessageForMeUpdate(u) => addresses.push(&u.chat_jid),
        Event::PictureUpdate(u) => addresses.push(&u.jid),
        Event::UserStatusMuteUpdate(u) => addresses.push(&u.jid),
        Event::ContactUpdate(u) => addresses.push(&u.jid),
        Event::ContactRemoved(u) => addresses.push(&u.jid),
        Event::IncomingCall(call) => {
            addresses.push(&call.from);
            if let whatsapp_rust::types::call::CallAction::Offer {
                caller_pn: Some(pn),
                ..
            } = &call.action
            {
                addresses.push(pn);
            }
            if let Some(group) = call
                .group
                .as_ref()
                .and_then(|group| group.group_jid.as_ref())
            {
                addresses.push(group);
            }
        }
        Event::MissedCall(call) => addresses.push(&call.from),
        Event::CallEndedElsewhere(call) => addresses.push(&call.from),
        Event::CallLogSync(call) => addresses.push(&call.call_creator_jid),
        Event::CallLogHistory(call) => {
            if let Some(creator) = &call.call_creator_jid {
                addresses.push(creator);
            }
        }
        Event::ServerAck(u) => {
            if let Some(from) = &u.from {
                addresses.push(from);
            }
        }
        _ => {}
    }
    addresses
}

fn device_props() -> DevicePropsOverride {
    DevicePropsOverride::new()
        .with_platform_type(PlatformType::UWP)
        .with_require_full_sync(true)
        .with_history_sync_config(
            default_history_sync_config()
                .with_full_sync_days_limit(365)
                .with_on_demand_ready(true)
                .with_complete_on_demand_ready(true),
        )
}

fn remove_session_files(path: &Path) {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        if let Err(error) = std::fs::remove_file(&file)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, "could not remove the session database");
        }
    }
}

async fn start_session(
    core: &Arc<Core>,
    session_db: &Path,
    generation: u64,
    signals: mpsc::UnboundedSender<(u64, Signal)>,
) -> Result<Session, String> {
    let started_at = super::core::now();
    if let Some(parent) = session_db.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let path = session_db
        .to_str()
        .ok_or("The session path is not valid UTF-8")?;
    let store = SqliteStore::open(path).await.map_err(|e| e.to_string())?;
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let bot = Bot::builder()
        .with_backend(store)
        .with_device_props(device_props())
        .with_event_handler(Forward(event_tx))
        .with_inbound_durability_hook(Durable { core: core.clone() })
        .with_history_sync_durability_hook(HistoryDurable { core: core.clone() })
        .build()
        .await
        .map_err(|e| e.to_string())?;
    let client = bot.client();
    core.set_own(client.pn().as_ref(), client.lid().as_ref());
    core.reset_linking();

    let (stop, stop_rx) = oneshot::channel();
    let pump = tokio::spawn(pump(
        core.clone(),
        client.clone(),
        event_rx,
        stop_rx,
        generation,
        signals,
    ));
    let (outbox, mut jobs) = mpsc::unbounded_channel::<Job>();
    let outbox_task = tokio::spawn(async move {
        while let Some(job) = jobs.recv().await {
            job.await;
        }
    });
    Ok(Session {
        handle: bot.spawn(),
        client,
        stop,
        pump,
        outbox,
        outbox_task,
        started_at,
        replayed_staged_notifications: false,
        ended: false,
        disconnected: false,
    })
}

impl Worker {
    fn client(&self) -> Option<Arc<Client>> {
        self.session
            .as_ref()
            .filter(|s| !s.ended)
            .map(|s| s.client.clone())
    }

    fn enqueue(&mut self, job: impl Future<Output = ()> + Send + 'static) {
        match &self.session {
            Some(session) => {
                let _ = session.outbox.send(Box::pin(job));
            }
            None => {
                self.tasks.spawn(job);
            }
        }
    }

    fn spawn_blocking_read(&mut self, read: impl FnOnce() + Send + 'static) {
        self.tasks.spawn(async move {
            let _ = tokio::task::spawn_blocking(read).await;
        });
    }

    fn send(&mut self, delivery: Option<outgoing::Delivery>) {
        if let Some(delivery) = delivery {
            let job = outgoing::deliver(self.core.clone(), self.client(), delivery);
            self.enqueue(job);
        }
    }

    fn prepare_then_send(
        &mut self,
        prepare: impl Future<Output = Option<outgoing::Delivery>> + Send + 'static,
    ) {
        let core = self.core.clone();
        let client = self.client();
        let outbox = self.session.as_ref().map(|s| s.outbox.clone());
        self.tasks.spawn(async move {
            let Some(delivery) = prepare.await else {
                return;
            };
            let job = outgoing::deliver(core, client, delivery);
            match outbox {
                Some(outbox) => {
                    if let Err(rejected) = outbox.send(Box::pin(job)) {
                        rejected.0.await;
                    }
                }
                None => job.await,
            }
        });
    }

    fn download(&mut self, chat: ChatId, message_id: MessageId, auto: bool) {
        let key = (chat.clone(), message_id.clone());
        if !lock(&self.downloads).insert(key.clone()) {
            return;
        }
        actions::mark_downloading(&self.core, &chat, &message_id, auto);
        let downloads = self.downloads.clone();
        let permits = if auto {
            self.download_permits.clone()
        } else {
            self.priority_download_permits.clone()
        };
        let job = actions::download(self.core.clone(), self.client(), chat, message_id, auto);
        self.tasks.spawn(async move {
            let _permit = permits.acquire_owned().await;
            job.await;
            lock(&downloads).remove(&key);
        });
    }

    fn queue_avatar(&mut self, chat: ChatId, full: bool, force: bool) {
        let Some(client) = self.client() else {
            return;
        };
        if !force {
            let has_file = self.core.current_avatar(&chat).is_some_and(|p| {
                if full {
                    full_avatar_path(&p).is_file()
                } else {
                    p.is_file()
                }
            });
            if has_file || !lock(&self.avatar_checked).insert((chat.clone(), full)) {
                return;
            }
        } else {
            lock(&self.avatar_checked).insert((chat.clone(), full));
        }
        if !lock(&self.avatar_in_flight).insert((chat.clone(), full)) {
            return;
        }
        let core = self.core.clone();
        let permits = if full {
            self.priority_avatar_permits.clone()
        } else {
            self.avatar_permits.clone()
        };
        let checked = self.avatar_checked.clone();
        let in_flight = self.avatar_in_flight.clone();
        self.tasks.spawn(async move {
            let _permit = permits.acquire_owned().await;
            if _permit.is_ok() {
                let ok = actions::fetch_avatar(core, client, chat.clone(), full).await;
                if !ok {
                    lock(&checked).remove(&(chat.clone(), full));
                }
            } else {
                lock(&checked).remove(&(chat.clone(), full));
            }
            lock(&in_flight).remove(&(chat, full));
        });
    }

    fn queue_group_info(&mut self, chat: ChatId) {
        let Some(client) = self.client() else {
            return;
        };
        if !lock(&self.group_info_in_flight).insert(chat.clone()) {
            return;
        }
        let core = self.core.clone();
        let in_flight = self.group_info_in_flight.clone();
        self.tasks.spawn(async move {
            actions::group_info(core, Some(client), chat.clone()).await;
            lock(&in_flight).remove(&chat);
        });
    }

    fn queue_missing_avatars(&mut self, filter: ChatFilter) {
        if self.client().is_none() {
            return;
        }
        let Some(chats) = self.core.checked(self.core.store.list_chats(filter)) else {
            return;
        };
        let mut queued = 0usize;
        for chat in chats {
            if queued >= AVATAR_BATCH_LIMIT {
                break;
            }
            let has_file = chat.avatar_path.as_ref().is_some_and(|p| p.is_file());
            let already = lock(&self.avatar_checked).contains(&(chat.id.clone(), false))
                || lock(&self.avatar_in_flight).contains(&(chat.id.clone(), false));
            if has_file || already {
                continue;
            }
            self.queue_avatar(chat.id, false, false);
            queued += 1;
        }
    }

    async fn connect(&mut self) {
        if self
            .session
            .as_ref()
            .is_some_and(|s| !s.ended && !s.disconnected)
        {
            return;
        }
        if self.session.is_some() {
            self.end_session(false).await;
        }
        self.generation += 1;
        let state = |s| self.core.emit(BackendEvent::ConnectionChanged(s));
        state(ConnectionState::Connecting);
        let started = start_session(
            &self.core,
            &self.session_db,
            self.generation,
            self.signals.clone(),
        );
        match started.await {
            Ok(session) => {
                if session.client.pn().is_none() {
                    state(ConnectionState::Linking);
                }
                self.session = Some(session);
            }
            Err(error) => {
                state(ConnectionState::Disconnected {
                    reason: error.clone(),
                });
                self.core
                    .error(None, format!("Could not start WhatsApp: {error}"));
            }
        }
    }

    fn fail_inflight_sends(&self) {
        let stuck_sending: Vec<(String, ChatId)> = lock(&self.core.sending).drain().collect();
        for (raw_id, chat) in stuck_sending {
            let chat = self.core.resolve_merged(&chat);
            let id = MessageId::new(raw_id);
            if self
                .core
                .get_message(&chat, &id)
                .is_some_and(|m| m.receipt == crate::domain::ReceiptState::Pending)
            {
                self.core
                    .receipts(&chat, &[id], crate::domain::ReceiptState::Failed);
            }
        }
    }

    fn fail_inflight_remote_history(&self) {
        let interrupted: Vec<ChatId> = lock(&self.remote_history_in_flight)
            .drain()
            .map(|(chat, _)| chat)
            .collect();
        for chat in interrupted {
            self.core
                .emit(BackendEvent::RemoteHistoryFetched { chat, added: 0 });
        }
    }

    fn fetch_remote_history(
        &mut self,
        chat: ChatId,
        oldest_id: MessageId,
        oldest_from_me: bool,
        oldest_timestamp: i64,
        count: u32,
    ) {
        let core = self.core.clone();
        let chat = core.resolve_merged(&chat);
        let limit = if count == 0 {
            50
        } else {
            (count as usize).clamp(1, 100)
        };
        {
            let mut in_flight = lock(&self.remote_history_in_flight);
            if in_flight.contains_key(&chat) {
                return;
            }
            in_flight.insert(
                chat.clone(),
                RemoteHistoryRequest {
                    session_id: None,
                    before: MessageCursor {
                        timestamp: oldest_timestamp,
                        id: oldest_id.clone(),
                    },
                    limit,
                },
            );
        }
        let client = self.client();
        let in_flight = self.remote_history_in_flight.clone();
        self.tasks.spawn(async move {
            let Some(request_id) = actions::fetch_remote_history(
                core.clone(),
                client,
                chat.clone(),
                oldest_id,
                oldest_from_me,
                oldest_timestamp,
                count,
            )
            .await
            else {
                lock(&in_flight).remove(&chat);
                return;
            };
            {
                let mut map = lock(&in_flight);
                let Some(request) = map.get_mut(&chat) else {
                    return;
                };
                request.session_id = Some(request_id.clone());
            }
            tokio::time::sleep(REMOTE_HISTORY_TIMEOUT).await;
            let timed_out = {
                let mut map = lock(&in_flight);
                let matches = map.get(&chat).is_some_and(|request| {
                    request.session_id.as_deref() == Some(request_id.as_str())
                });
                if matches {
                    map.remove(&chat);
                }
                matches
            };
            if timed_out {
                core.emit(BackendEvent::RemoteHistoryFetched { chat, added: 0 });
            }
        });
    }

    async fn end_session(&mut self, drain: bool) {
        self.voip.shutdown(&self.core).await;
        self.pairing_in_flight.store(false, Ordering::SeqCst);
        let Some(session) = self.session.take() else {
            self.tasks.shutdown().await;
            self.fail_inflight_sends();
            self.fail_inflight_remote_history();
            return;
        };
        let Session {
            client,
            handle,
            stop,
            mut pump,
            outbox,
            mut outbox_task,
            ..
        } = session;
        self.tasks.shutdown().await;
        self.fail_inflight_remote_history();
        let stuck_downloads: Vec<(ChatId, MessageId)> = lock(&self.downloads).drain().collect();
        for (chat, id) in stuck_downloads {
            let chat = self.core.resolve_merged(&chat);
            let _ = self.core.checked(self.core.store.update_media(
                &chat,
                &id,
                &crate::domain::MediaStatus::NotDownloaded,
                None,
                None,
            ));
            if let Some(msg) = self.core.get_message(&chat, &id)
                && let Some(media) = msg.kind.media().cloned()
            {
                self.core.emit(BackendEvent::MediaUpdated {
                    chat,
                    message_id: id,
                    media,
                });
            }
        }
        lock(&self.avatar_checked).clear();
        lock(&self.avatar_in_flight).clear();
        lock(&self.group_info_in_flight).clear();
        lock(&self.status_downloads).clear();
        drop(outbox);
        if !drain
            || tokio::time::timeout(OUTBOX_DRAIN_TIMEOUT, &mut outbox_task)
                .await
                .is_err()
        {
            outbox_task.abort();
        }
        self.fail_inflight_sends();
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, handle.shutdown())
            .await
            .is_err()
        {
            tracing::warn!("WhatsApp client did not shut down in time");
        }
        drop(client);
        let _ = stop.send(drain);
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, &mut pump)
            .await
            .is_err()
        {
            tracing::warn!("event pump did not finish saving queued events in time");
            pump.abort();
        }
    }

    async fn logged_out(&mut self) {
        self.end_session(false).await;
        remove_session_files(&self.session_db);
        self.core.wipe();
        self.open_chat = None;
        self.core.emit(BackendEvent::LoggedOut);
        self.core.emit(BackendEvent::Auth(AuthPrompt::None));
        self.core
            .emit(BackendEvent::ConnectionChanged(ConnectionState::Unlinked));
    }

    async fn logout(&mut self) {
        let removed = match &self.session {
            Some(session) => tokio::time::timeout(Duration::from_secs(20), session.client.logout())
                .await
                .is_ok_and(|report| {
                    matches!(
                        report.deregistration,
                        whatsapp_rust::DeregistrationOutcome::Confirmed
                    )
                }),
            None => false,
        };
        self.logged_out().await;
        if !removed {
            self.core.error(
                None,
                "Logged out here. Also remove this device under Linked devices on your phone.",
            );
        }
    }

    async fn signal(&mut self, signal: Signal) {
        match signal {
            Signal::Connected => {
                if let Some(session) = &mut self.session {
                    session.disconnected = false;
                }
                let Some(client) = self.client() else {
                    return;
                };
                self.tasks
                    .spawn(actions::set_online(client.clone(), self.online));
                self.tasks.spawn(actions::flush_pending_reads(
                    self.core.clone(),
                    client.clone(),
                ));
                if let Some(chat) = self.open_chat.clone() {
                    self.tasks
                        .spawn(actions::subscribe_presence(client.clone(), chat.clone()));
                    self.queue_avatar(chat, true, false);
                }
                self.queue_missing_avatars(ChatFilter::All);
                actions::load_statuses(&self.core);
                self.tasks.spawn(actions::load_labels(
                    self.core.clone(),
                    Some(client.clone()),
                ));
                self.tasks
                    .spawn(actions::sync_groups(self.core.clone(), client.clone()));
                self.tasks.spawn(actions::load_communities(
                    self.core.clone(),
                    Some(client.clone()),
                ));
                if let Some(session) = &mut self.session
                    && !session.replayed_staged_notifications
                {
                    session.replayed_staged_notifications = true;
                    let started_at = session.started_at;
                    let core = self.core.clone();
                    let client = client.clone();
                    self.tasks.spawn(async move {
                        let staged = tokio::task::spawn_blocking(move || {
                            core.store
                                .list_pending_staged_history_notifications(started_at)
                        })
                        .await;
                        let staged = match staged {
                            Ok(Ok(staged)) => staged,
                            Ok(Err(error)) => {
                                tracing::warn!(
                                    %error,
                                    "could not load staged history sync notifications"
                                );
                                return;
                            }
                            Err(error) => {
                                tracing::warn!(
                                    %error,
                                    "could not load staged history sync notifications"
                                );
                                return;
                            }
                        };
                        for item in staged {
                            let key =
                                HistorySyncKey::new(item.key.chat, item.key.sender, item.key.id);
                            if let Err(error) = client
                                .replay_history_sync_notification(&key, &item.notification)
                                .await
                            {
                                tracing::warn!(
                                    %error,
                                    "could not replay staged history sync notification"
                                );
                            }
                        }
                    });
                }
            }
            Signal::Disconnected => {
                if let Some(session) = &mut self.session {
                    session.disconnected = true;
                }
            }
            Signal::LoggedOut => self.logged_out().await,
            Signal::Ended => {
                if let Some(session) = &mut self.session {
                    session.ended = true;
                }
                self.end_session(false).await;
            }
            Signal::AutoDownload(chat, id) => self.download(chat, id, true),
            Signal::RefreshAvatar { chat, removed } => {
                if removed {
                    let mut checked = lock(&self.avatar_checked);
                    checked.remove(&(chat.clone(), false));
                    checked.remove(&(chat.clone(), true));
                    drop(checked);
                    self.core.set_avatar(&chat, None);
                } else {
                    self.queue_avatar(chat, false, true);
                }
            }
            Signal::RefreshAvatars => self.queue_missing_avatars(ChatFilter::All),
            Signal::FetchAvatars(chats) => {
                for chat in self.core.emit_cached_avatars(chats) {
                    self.queue_avatar(chat, false, false);
                }
            }
            Signal::FetchGroupInfo(chat) => self.queue_group_info(chat),
            Signal::JoinedGroup { chat, at } => {
                if let Some(client) = self.client() {
                    self.tasks.spawn(actions::joined_group(
                        self.core.clone(),
                        client.clone(),
                        chat,
                        at,
                    ));
                }
            }
            Signal::OnDemandHistorySynced { session_id, chats } => {
                let chats: Vec<(ChatId, usize)> = chats
                    .into_iter()
                    .map(|(chat, added)| (self.core.resolve_merged(&chat), added))
                    .collect();
                let matched = {
                    let mut map = lock(&self.remote_history_in_flight);
                    let keys: Vec<ChatId> = map
                        .iter()
                        .filter(|(chat, request)| {
                            request.session_id.as_deref() == Some(session_id.as_str())
                                || chats.iter().any(|(c, _)| c == *chat)
                        })
                        .map(|(chat, _)| chat.clone())
                        .collect();
                    let mut matched = Vec::new();
                    for chat in keys {
                        if let Some(request) = map.remove(&chat) {
                            matched.push((chat, request));
                        }
                    }
                    matched
                };
                let mut handled = HashSet::new();
                for (chat_id, added) in chats {
                    handled.insert(chat_id.clone());
                    if added > 0
                        && let Some((_, request)) =
                            matched.iter().find(|(chat, _)| chat == &chat_id)
                    {
                        actions::load_messages(
                            &self.core,
                            chat_id.clone(),
                            Some(request.before.clone()),
                            request.limit.max(added),
                        );
                    }
                    self.core.emit(BackendEvent::RemoteHistoryFetched {
                        chat: chat_id,
                        added,
                    });
                }
                for (chat, _) in matched {
                    if !handled.contains(&chat) {
                        self.core
                            .emit(BackendEvent::RemoteHistoryFetched { chat, added: 0 });
                    }
                }
            }
            Signal::Syncing { .. } => {}
        }
    }

    async fn request_pairing_code(&mut self, phone: String) {
        let phone: String = phone.chars().filter(char::is_ascii_digit).collect();
        if phone.len() < 7 {
            self.core.emit(BackendEvent::Auth(AuthPrompt::Error(
                "Enter the phone number with its country code".into(),
            )));
            return;
        }
        if self.pairing_in_flight.swap(true, Ordering::SeqCst) {
            return;
        }
        self.connect().await;
        let Some(client) = self.client() else {
            self.pairing_in_flight.store(false, Ordering::SeqCst);
            return;
        };
        let core = self.core.clone();
        let in_flight = self.pairing_in_flight.clone();
        core.link_by_code(true);
        self.tasks.spawn(async move {
            let result = async {
                client
                    .wait_for_socket_ready(Duration::from_secs(30))
                    .await
                    .map_err(|e| e.to_string())?;
                let options = PairCodeOptions {
                    phone_number: phone,
                    ..PairCodeOptions::default()
                };
                client
                    .pair_with_code(options)
                    .await
                    .map_err(|e| e.to_string())
            };
            match result.await {
                Ok(code) => core.emit(BackendEvent::Auth(AuthPrompt::PairingCode { code })),
                Err(error) => {
                    if !error.to_ascii_lowercase().contains("already") {
                        core.link_by_code(false);
                        core.emit(BackendEvent::Auth(AuthPrompt::Error(format!(
                            "Could not get a pairing code: {error}"
                        ))));
                    }
                }
            }
            in_flight.store(false, Ordering::SeqCst);
        });
    }

    async fn command(&mut self, command: UiCommand) {
        let core = self.core.clone();
        let client = self.client();
        match command {
            UiCommand::Connect => self.connect().await,
            UiCommand::RequestPairingCode { phone } => self.request_pairing_code(phone).await,
            UiCommand::CancelPairingCode => {
                self.pairing_in_flight.store(false, Ordering::SeqCst);
                if let Some(client) = client {
                    client.cancel_pair_code().await;
                }
                core.link_by_code(false);
            }
            UiCommand::Logout => self.logout().await,
            UiCommand::Shutdown => {}

            UiCommand::LoadChats { filter } => {
                let queued_filter = filter.clone();
                self.spawn_blocking_read(move || core.load_chats(filter));
                self.queue_missing_avatars(queued_filter);
            }
            UiCommand::OpenChat { chat } => {
                let chat = core.resolve_merged(&chat);
                self.open_chat = Some(chat.clone());
                actions::load_comment_counts(&core, chat.clone());
                if let Some(summary) = core.get_chat(&chat) {
                    core.emit_chat(summary);
                }
                let cached_group = chat
                    .as_str()
                    .ends_with("@g.us")
                    .then(|| core.get_group(&chat))
                    .flatten();
                let has_group = cached_group.is_some();
                if let Some(group) = cached_group {
                    core.emit(BackendEvent::GroupInfoLoaded(group));
                }
                if let Some(client) = client {
                    self.tasks
                        .spawn(actions::subscribe_presence(client.clone(), chat.clone()));
                    if chat.as_str().ends_with("@g.us") && !has_group {
                        let core_for_group = core.clone();
                        let chat_for_group = chat.clone();
                        self.tasks.spawn(actions::group_info(
                            core_for_group,
                            Some(client),
                            chat_for_group,
                        ));
                    }
                }
                self.queue_avatar(chat, true, false);
            }
            UiCommand::LoadMessages {
                chat,
                before,
                limit,
            } => self.spawn_blocking_read(move || {
                actions::load_messages(&core, chat, before, limit);
            }),
            UiCommand::LoadMessagesAround {
                chat,
                message_id,
                limit,
            } => self.spawn_blocking_read(move || {
                actions::load_around(&core, chat, message_id, limit);
            }),
            UiCommand::LoadMessageInfo { chat, message_id } => {
                self.spawn_blocking_read(move || {
                    actions::load_message_info(&core, chat, message_id);
                });
            }
            UiCommand::FetchRemoteHistory {
                chat,
                oldest_id,
                oldest_from_me,
                oldest_timestamp,
                count,
            } => {
                self.fetch_remote_history(chat, oldest_id, oldest_from_me, oldest_timestamp, count)
            }
            UiCommand::Search {
                request_id,
                query,
                chat,
                filter,
                limit,
            } => {
                self.latest_search_request
                    .store(request_id, Ordering::SeqCst);
                let latest = self.latest_search_request.clone();
                self.spawn_blocking_read(move || {
                    if latest.load(Ordering::SeqCst) != request_id {
                        return;
                    }
                    actions::search(&core, request_id, &query, chat.as_ref(), filter, limit);
                });
            }
            UiCommand::JumpToDate { chat, timestamp } => {
                self.spawn_blocking_read(move || {
                    actions::jump_to_date(&core, chat, timestamp);
                });
            }
            UiCommand::LoadChatGallery { chat, limit } => {
                self.spawn_blocking_read(move || {
                    actions::load_gallery(&core, chat, limit);
                });
            }
            UiCommand::LoadCommonGroups { user } => {
                self.spawn_blocking_read(move || {
                    actions::load_common_groups(&core, user);
                });
            }
            UiCommand::LoadBlocklist => {
                self.tasks
                    .spawn(actions::load_blocklist(core, client));
            }
            UiCommand::SetBlocked { user, blocked } => {
                self.tasks
                    .spawn(actions::set_blocked(core, client, user, blocked));
            }
            UiCommand::ReportSpam {
                chat,
                message_id,
                block_after,
            } => {
                self.tasks.spawn(actions::report_spam(
                    core,
                    client,
                    chat,
                    message_id,
                    block_after,
                ));
            }
            UiCommand::FetchSecurityCode { user } => {
                self.tasks
                    .spawn(actions::fetch_security_code(core, client, user));
            }
            UiCommand::LoadContacts => {
                self.spawn_blocking_read(move || actions::load_contacts(&core));
            }
            UiCommand::StartChatByPhone { phone } => {
                self.tasks
                    .spawn(actions::start_chat_by_phone(core, client, phone));
            }
            UiCommand::SaveContact {
                user,
                full_name,
                first_name,
            } => {
                self.tasks.spawn(actions::save_contact(
                    core, client, user, full_name, first_name,
                ));
            }
            UiCommand::RemoveContact { user } => {
                self.tasks.spawn(actions::remove_contact(core, client, user));
            }
            UiCommand::LoadStarredMessages { chat, limit } => {
                self.spawn_blocking_read(move || {
                    actions::load_starred(&core, chat, limit);
                });
            }
            UiCommand::LoadStickers => {
                self.spawn_blocking_read(move || actions::load_stickers(&core));
            }
            UiCommand::ImportSticker { path } => {
                self.spawn_blocking_read(move || actions::import_sticker(&core, &path));
            }
            UiCommand::SetFavoriteSticker {
                chat,
                message_id,
                favorite,
            } => self.enqueue(actions::set_sticker_favorite(
                core,
                client,
                chat,
                message_id,
                favorite,
            )),
            UiCommand::LoadStatuses => {
                let read_core = core.clone();
                self.spawn_blocking_read(move || actions::load_statuses(&read_core));
            }
            UiCommand::MarkStatusViewed { id, author } => {
                self.tasks
                    .spawn(actions::mark_status_viewed(core, client, id, author));
            }
            UiCommand::DownloadStatusMedia { id } => {
                if lock(&self.status_downloads).insert(id.clone()) {
                    let downloads = self.status_downloads.clone();
                    self.tasks.spawn(async move {
                        actions::download_status_media(core, client, id.clone()).await;
                        lock(&downloads).remove(&id);
                    });
                }
            }
            UiCommand::SetStatusMuted { user, muted } => {
                self.tasks
                    .spawn(actions::set_status_muted(core, client, user, muted));
            }
            UiCommand::ReactToStatus { id, author, emoji } => {
                self.tasks
                    .spawn(actions::react_to_status(core, client, id, author, emoji));
            }
            UiCommand::ReplyToStatus { id, author, text } => {
                self.tasks
                    .spawn(actions::reply_to_status(core, client, id, author, text));
            }
            UiCommand::PostTextStatus {
                text,
                background_argb,
                font,
            } => {
                self.tasks.spawn(actions::post_text_status(
                    core,
                    client,
                    text,
                    background_argb,
                    font,
                ));
            }
            UiCommand::PostMediaStatus { path, caption } => {
                self.tasks
                    .spawn(actions::post_media_status(core, client, path, caption));
            }
            UiCommand::DeleteOwnStatus { id } => {
                self.tasks
                    .spawn(actions::delete_own_status(core, client, id));
            }

            UiCommand::SendText {
                chat,
                text,
                reply_to,
                reply_chat,
                mentions,
            } => {
                self.prepare_then_send(outgoing::text_with_preview(
                    core, chat, text, reply_to, reply_chat, mentions,
                ));
            }
            UiCommand::SendMedia {
                chat,
                path,
                kind,
                caption,
                reply_to,
                reply_chat,
                view_once,
                hd,
                gif_playback,
            } => self.prepare_then_send(outgoing::attachment(
                core,
                client,
                outgoing::Attachment {
                    chat,
                    path,
                    kind,
                    caption,
                    reply_to,
                    reply_chat,
                    voice: None,
                    view_once,
                    hd,
                    gif_playback,
                },
            )),
            UiCommand::SendVoiceNote {
                chat,
                path,
                duration_secs,
                waveform,
                reply_to,
                reply_chat,
            } => self.prepare_then_send(outgoing::attachment(
                core,
                client,
                outgoing::Attachment {
                    chat,
                    path,
                    kind: OutgoingMediaKind::Audio,
                    caption: None,
                    reply_to,
                    reply_chat,
                    voice: Some((duration_secs, waveform)),
                    view_once: false,
                    hd: false,
                    gif_playback: false,
                },
            )),
            UiCommand::RetrySend { chat, message_id } => {
                self.prepare_then_send(outgoing::retry(core, client, chat, message_id));
            }
            UiCommand::CreatePoll {
                chat,
                question,
                options,
                selectable_count,
                correct_option,
            } => {
                self.tasks.spawn(actions::create_poll(
                    core,
                    client,
                    chat,
                    question,
                    options,
                    selectable_count,
                    correct_option,
                ));
            }
            UiCommand::VotePoll {
                chat,
                message_id,
                selected_options,
            } => {
                self.tasks.spawn(actions::vote_poll(
                    core,
                    client,
                    chat,
                    message_id,
                    selected_options,
                ));
            }
            UiCommand::CreateEvent {
                chat,
                name,
                description,
                start_time,
                end_time,
                location_name,
                join_link,
            } => {
                self.tasks.spawn(actions::create_event(
                    core,
                    client,
                    chat,
                    name,
                    description,
                    start_time,
                    end_time,
                    location_name,
                    join_link,
                ));
            }
            UiCommand::RespondEvent {
                chat,
                message_id,
                status,
            } => {
                self.tasks.spawn(actions::respond_event(
                    core, client, chat, message_id, status,
                ));
            }
            UiCommand::SendContactCard {
                chat,
                display_name,
                phone,
            } => {
                let delivery = outgoing::contact_card(&core, &chat, display_name, phone);
                self.send(delivery);
            }
            UiCommand::JoinGroupInvite {
                chat,
                message_id,
                group_jid,
                invite_code,
                expiration,
            } => {
                self.tasks.spawn(actions::join_group_invite(
                    core,
                    client,
                    chat,
                    message_id,
                    group_jid,
                    invite_code,
                    expiration,
                ));
            }
            UiCommand::React {
                chat,
                message_id,
                emoji,
            } => self.enqueue(actions::react(core, client, chat, message_id, emoji)),
            UiCommand::EditMessage {
                chat,
                message_id,
                text,
            } => self.enqueue(actions::edit(core, client, chat, message_id, text)),
            UiCommand::DeleteMessage {
                chat,
                message_id,
                for_everyone,
            } => self.enqueue(actions::delete_message(
                core,
                client,
                chat,
                message_id,
                for_everyone,
            )),
            UiCommand::ForwardMessages {
                from,
                message_ids,
                to,
            } => {
                for delivery in outgoing::forward(&core, &from, &message_ids, &to) {
                    self.send(Some(delivery));
                }
            }
            UiCommand::SetStarred {
                chat,
                message_id,
                starred,
            } => self.enqueue(actions::set_starred(
                core, client, chat, message_id, starred,
            )),
            UiCommand::PinMessage {
                chat,
                message_id,
                duration_secs,
            } => self.enqueue(actions::pin_message(
                core,
                client,
                chat,
                message_id,
                duration_secs,
            )),
            UiCommand::UnpinMessage { chat, message_id } => {
                self.enqueue(actions::unpin_message(core, client, chat, message_id));
            }
            UiCommand::SetDisappearingTimer { chat, duration_secs } => {
                self.enqueue(actions::set_disappearing_timer(
                    core,
                    client,
                    chat,
                    duration_secs,
                ));
            }
            UiCommand::KeepMessage {
                chat,
                message_id,
                keep,
            } => self.enqueue(actions::keep_message(
                core, client, chat, message_id, keep,
            )),
            UiCommand::MarkViewOnceOpened { chat, message_id } => {
                self.enqueue(actions::mark_view_once_opened(core, chat, message_id));
            }

            UiCommand::MarkRead { chat } => {
                self.enqueue(actions::mark_read(core, client, chat));
            }
            UiCommand::MarkAudioPlayed { chat, message_id } => {
                self.enqueue(actions::mark_audio_played(core, client, chat, message_id));
            }
            UiCommand::MarkUnread { chat } => {
                self.enqueue(actions::mark_unread(core, client, chat));
            }
            UiCommand::SetPinned { chat, pinned } => {
                self.enqueue(actions::set_flags(
                    core,
                    client,
                    chat,
                    ChatFlags::pinned(pinned),
                ));
            }
            UiCommand::SetMuted { chat, until } => {
                self.enqueue(actions::set_flags(
                    core,
                    client,
                    chat,
                    ChatFlags::muted(until),
                ));
            }
            UiCommand::SetArchived { chat, archived } => {
                self.enqueue(actions::set_flags(
                    core,
                    client,
                    chat,
                    ChatFlags::archived(archived),
                ));
            }
            UiCommand::SetFavorite { chat, favorite } => {
                self.enqueue(actions::set_favorite(core, client, chat, favorite));
            }
            UiCommand::SetChatLocked { chat, locked } => {
                self.enqueue(actions::set_chat_locked(core, client, chat, locked));
            }
            UiCommand::LoadLabels => {
                self.tasks
                    .spawn(actions::load_labels(core, client));
            }
            UiCommand::SaveLabel { id, name, color } => {
                self.tasks
                    .spawn(actions::save_label(core, client, id, name, color));
            }
            UiCommand::DeleteLabel { id } => {
                self.tasks
                    .spawn(actions::delete_label(core, client, id));
            }
            UiCommand::SetChatLabel {
                chat,
                label_id,
                labeled,
            } => {
                self.tasks.spawn(actions::set_chat_label(
                    core, client, chat, label_id, labeled,
                ));
            }
            UiCommand::DeleteChat { chat } => {
                self.enqueue(actions::delete_chat(core, client, chat));
            }
            UiCommand::ClearChat {
                chat,
                delete_starred,
            } => {
                self.enqueue(actions::clear_chat(core, client, chat, delete_starred));
            }

            UiCommand::SetTyping { chat, state } => {
                if let Some(client) = client {
                    self.tasks.spawn(actions::set_typing(client, chat, state));
                }
            }
            UiCommand::SetOnline(online) => {
                self.online = online;
                if let Some(client) = client {
                    self.tasks.spawn(actions::set_online(client, online));
                }
            }

            UiCommand::DownloadMedia { chat, message_id } => self.download(chat, message_id, false),
            UiCommand::RetryPlaceholder { chat, message_id } => {
                self.enqueue(actions::retry_placeholder(core, client, chat, message_id));
            }
            UiCommand::FetchGroupInfo { chat } => {
                self.queue_avatar(chat.clone(), true, false);
                let signals = self.signals.clone();
                let generation = self.generation;
                self.tasks.spawn(async move {
                    let members = |core: &Core| {
                        core.get_group(&chat).map(|group| {
                            group
                                .participants
                                .into_iter()
                                .map(|p| ChatId::new(p.id.0))
                                .collect::<Vec<_>>()
                        })
                    };
                    if let Some(members) = members(&core) {
                        let _ = signals.send((generation, Signal::FetchAvatars(members)));
                    }
                    actions::group_info(core.clone(), client.clone(), chat.clone()).await;
                    if let Some(members) = members(&core) {
                        let _ = signals.send((generation, Signal::FetchAvatars(members)));
                    }
                    let Some(client) = client else {
                        return;
                    };
                    if actions::resolve_group_lids(core.clone(), client, chat.clone()).await
                        && let Some(members) = members(&core)
                    {
                        let _ = signals.send((generation, Signal::FetchAvatars(members)));
                    }
                });
            }
            UiCommand::CreateGroup {
                subject,
                participants,
                avatar_path,
            } => {
                self.tasks.spawn(actions::create_group(
                    core,
                    client,
                    subject,
                    participants,
                    avatar_path,
                ));
            }
            UiCommand::SetGroupSubject { chat, subject } => {
                self.tasks
                    .spawn(actions::set_subject(core, client, chat, subject));
            }
            UiCommand::SetGroupDescription { chat, description } => {
                self.tasks
                    .spawn(actions::set_description(core, client, chat, description));
            }
            UiCommand::SetGroupAvatar { chat, path } => {
                self.tasks
                    .spawn(actions::set_group_avatar(core, client, chat, path));
            }
            UiCommand::UpdateGroupParticipants {
                chat,
                action,
                users,
            } => {
                self.tasks.spawn(actions::update_group_participants(
                    core, client, chat, action, users,
                ));
            }
            UiCommand::LeaveGroup { chat } => {
                self.tasks
                    .spawn(actions::leave_group(core, client, chat));
            }
            UiCommand::FetchGroupInviteLink { chat, reset } => {
                self.tasks
                    .spawn(actions::fetch_group_invite_link(core, client, chat, reset));
            }
            UiCommand::JoinGroupByLink { code_or_url } => {
                self.tasks
                    .spawn(actions::join_group_by_link(core, client, code_or_url));
            }
            UiCommand::SetGroupSettings {
                chat,
                announce,
                locked,
                approval,
                member_add_all,
            } => {
                self.tasks.spawn(actions::set_group_settings(
                    core,
                    client,
                    chat,
                    announce,
                    locked,
                    approval,
                    member_add_all,
                ));
            }
            UiCommand::FetchGroupJoinRequests { chat } => {
                self.tasks
                    .spawn(actions::fetch_group_join_requests(core, client, chat));
            }
            UiCommand::HandleGroupJoinRequest { chat, user, approve } => {
                self.tasks.spawn(actions::handle_group_join_request(
                    core, client, chat, user, approve,
                ));
            }
            UiCommand::LoadCommunities => {
                self.tasks
                    .spawn(actions::load_communities(core, client));
            }
            UiCommand::LoadCommunitySubgroups { community } => {
                self.tasks.spawn(actions::load_community_subgroups(
                    core, client, community,
                ));
            }
            UiCommand::CreateCommunity {
                name,
                description,
                create_general_chat,
            } => {
                self.tasks.spawn(actions::create_community(
                    core,
                    client,
                    name,
                    description,
                    create_general_chat,
                ));
            }
            UiCommand::DeactivateCommunity { community } => {
                self.tasks
                    .spawn(actions::deactivate_community(core, client, community));
            }
            UiCommand::CreateCommunitySubgroup {
                community,
                name,
                participants,
            } => {
                self.tasks.spawn(actions::create_community_subgroup(
                    core,
                    client,
                    community,
                    name,
                    participants,
                ));
            }
            UiCommand::LinkCommunitySubgroup { community, subgroup } => {
                self.tasks.spawn(actions::link_community_subgroup(
                    core, client, community, subgroup,
                ));
            }
            UiCommand::UnlinkCommunitySubgroup { community, subgroup } => {
                self.tasks.spawn(actions::unlink_community_subgroup(
                    core, client, community, subgroup,
                ));
            }
            UiCommand::JoinCommunitySubgroup { community, subgroup } => {
                self.tasks.spawn(actions::join_community_subgroup(
                    core, client, community, subgroup,
                ));
            }
            UiCommand::LoadMessageComments {
                chat,
                parent_message_id,
            } => {
                self.spawn_blocking_read(move || {
                    actions::load_message_comments(&core, chat, parent_message_id);
                });
            }
            UiCommand::SendMessageComment {
                chat,
                parent_message_id,
                text,
            } => self.enqueue(actions::send_message_comment(
                core,
                client,
                chat,
                parent_message_id,
                text,
            )),
            UiCommand::FetchFullAvatar { chat } => self.queue_avatar(chat, true, true),
            UiCommand::FetchContactInfo { user } => {
                self.queue_avatar(ChatId::new(user.0.clone()), true, false);
                self.tasks.spawn(actions::contact_info(core, client, user));
            }
            UiCommand::LoadOwnProfile => {
                self.tasks
                    .spawn(actions::load_own_profile(core, client));
            }
            UiCommand::SetOwnPushName { name } => {
                self.tasks
                    .spawn(actions::set_own_push_name(core, client, name));
            }
            UiCommand::SetOwnTextStatus {
                text,
                emoji,
                duration_secs,
            } => {
                self.tasks.spawn(actions::set_own_text_status(
                    core,
                    client,
                    text,
                    emoji,
                    duration_secs,
                ));
            }
            UiCommand::ClearOwnTextStatus => {
                self.tasks
                    .spawn(actions::clear_own_text_status(core, client));
            }
            UiCommand::SetOwnProfilePicture { path } => {
                self.tasks
                    .spawn(actions::set_own_profile_picture(core, client, path));
            }
            UiCommand::RemoveOwnProfilePicture => {
                self.tasks
                    .spawn(actions::remove_own_profile_picture(core, client));
            }

            UiCommand::LoadSettings => {
                core.emit(BackendEvent::SettingsLoaded(core.settings()));
            }
            UiCommand::UpdateSettings(settings) => {
                let previous = core.settings();
                let disabled = settings.disable_link_previews;
                let link_changed = previous.disable_link_previews != disabled;
                let keep_changed = previous.keep_chats_archived != settings.keep_chats_archived;
                let keep_archived = settings.keep_chats_archived;
                core.set_settings(settings);
                if link_changed && let Some(client) = client.clone() {
                    self.tasks
                        .spawn(actions::sync_link_previews(client, disabled));
                }
                if keep_changed && let Some(client) = client {
                    self.tasks.spawn(actions::set_keep_chats_archived(
                        core.clone(),
                        Some(client),
                        keep_archived,
                    ));
                }
            }
            UiCommand::LoadPrivacySettings => {
                self.tasks
                    .spawn(actions::load_privacy_settings(core, client));
            }
            UiCommand::SetPrivacySetting { kind, scope } => {
                self.tasks.spawn(actions::set_privacy_setting(
                    core, client, kind, scope,
                ));
            }
            UiCommand::SetDefaultDisappearingTimer { secs } => {
                self.tasks.spawn(actions::set_default_disappearing_timer(
                    core, client, secs,
                ));
            }
            UiCommand::SetKeepChatsArchived(keep_archived) => {
                self.tasks.spawn(actions::set_keep_chats_archived(
                    core,
                    client,
                    keep_archived,
                ));
            }
            UiCommand::LoadChannels => {
                self.tasks.spawn(actions::load_channels(core, client));
            }
            UiCommand::LoadChannelPosts {
                channel,
                before_server_id,
            } => {
                self.tasks.spawn(actions::load_channel_posts(
                    core,
                    client,
                    channel,
                    before_server_id,
                ));
            }
            UiCommand::SubscribeChannelLive { channel } => {
                self.tasks
                    .spawn(actions::subscribe_channel_live(core, client, channel));
            }
            UiCommand::JoinChannelByInvite { invite } => {
                self.tasks
                    .spawn(actions::join_channel_by_invite(core, client, invite));
            }
            UiCommand::LeaveChannel { channel } => {
                self.tasks
                    .spawn(actions::leave_channel(core, client, channel));
            }
            UiCommand::SetChannelMuted { channel, muted } => {
                self.tasks
                    .spawn(actions::set_channel_muted(core, client, channel, muted));
            }
            UiCommand::ReactToChannelPost {
                channel,
                server_id,
                emoji,
            } => {
                self.tasks.spawn(actions::react_to_channel_post(
                    core, client, channel, server_id, emoji,
                ));
            }
            UiCommand::VoteChannelPoll {
                channel,
                server_id,
                option_names,
            } => {
                self.tasks.spawn(actions::vote_channel_poll(
                    core,
                    client,
                    channel,
                    server_id,
                    option_names,
                ));
            }
            UiCommand::CreateChannel { name, description } => {
                self.tasks
                    .spawn(actions::create_channel(core, client, name, description));
            }
            UiCommand::UpdateChannel {
                channel,
                name,
                description,
            } => {
                self.tasks.spawn(actions::update_channel(
                    core,
                    client,
                    channel,
                    name,
                    description,
                ));
            }
            UiCommand::DeleteChannel { channel } => {
                self.tasks
                    .spawn(actions::delete_channel(core, client, channel));
            }
            UiCommand::SendChannelText { channel, text } => {
                self.tasks
                    .spawn(actions::send_channel_text(core, client, channel, text));
            }
            UiCommand::SendChannelPoll {
                channel,
                question,
                options,
                max_selections,
            } => {
                self.tasks.spawn(actions::send_channel_poll(
                    core,
                    client,
                    channel,
                    question,
                    options,
                    max_selections,
                ));
            }
            UiCommand::RevokeChannelPost {
                channel,
                server_id,
            } => {
                self.tasks
                    .spawn(actions::revoke_channel_post(core, client, channel, server_id));
            }
            UiCommand::LoadCallLogs => {
                self.spawn_blocking_read(move || actions::load_call_logs(&core));
            }
            UiCommand::DeclineIncomingCall { call_id } => {
                self.tasks
                    .spawn(actions::decline_incoming_call(core, client, call_id));
            }
            UiCommand::SilenceIncomingCall { call_id } => {
                actions::silence_incoming_call(&core, call_id);
            }
            UiCommand::DeleteCallLog { call_id } => {
                self.spawn_blocking_read(move || actions::delete_call_log(&core, call_id));
            }
            UiCommand::ClearCallLogs => {
                self.spawn_blocking_read(move || actions::clear_call_logs(&core));
            }
            UiCommand::StartVoiceCall { chat } => {
                self.voip.start_voice_call(&core, client, chat);
            }
            UiCommand::AcceptCall { call_id } => {
                self.voip.accept_call(&core, client, call_id);
            }
            UiCommand::HangUpCall => self.voip.hang_up(&core),
            UiCommand::SetCallMuted(muted) => self.voip.set_call_muted(&core, muted),
            UiCommand::SetCallSpeakerMuted(muted) => {
                self.voip.set_call_speaker_muted(&core, muted);
            }
            UiCommand::CreateCallLink { is_video } => {
                self.voip.create_call_link(&core, client, is_video);
            }
            UiCommand::JoinCallLink { url_or_token } => {
                self.voip.join_call_link(&core, client, url_or_token);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_props_advertise_full_sync_and_on_demand_history() {
        let props = device_props();
        assert_eq!(props.platform_type, Some(PlatformType::UWP));
        assert_eq!(props.require_full_sync, Some(true));
        let config = props.history_sync_config.expect("history sync config");
        assert_eq!(config.full_sync_days_limit, Some(365));
        assert_eq!(config.on_demand_ready, Some(true));
        assert_eq!(config.complete_on_demand_ready, Some(true));
    }
}
