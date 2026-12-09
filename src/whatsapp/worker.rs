//! The worker loop: owns the client session and dispatches commands.
//!
//! Three kinds of task keep the loop responsive: the **pump** applies protocol events in
//! order, the **outbox** performs sends and server actions in order, and slow transfers and
//! lookups run on their own.

use std::collections::HashSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio::task::{JoinHandle, JoinSet};
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::prelude::{Bot, Client, SqliteStore};
use whatsapp_rust::types::events::{Event, EventHandler};
use whatsapp_rust::wacore_binary::JidExt;

use super::WorkerConfig;
use super::core::{ChatFlags, Core, lock};
use super::ingest::{self, Signal};
use super::{actions, outgoing};
use crate::bridge::{BackendEvent, OutgoingMediaKind, UiCommand, WorkerBridge};
use crate::domain::{AuthPrompt, ChatFilter, ChatId, ConnectionState, MessageId};
use crate::storage::ChatStore;

/// History sync is over when no chunk arrived for this long.
const SYNC_IDLE: Duration = Duration::from_secs(20);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
/// Cap parallel profile picture lookups so we don't trip WhatsApp rate limits.
const AVATAR_CONCURRENCY: usize = 4;
const AVATAR_BATCH_LIMIT: usize = 80;

/// The library calls this inline, so pushing into an unbounded channel keeps events ordered.
struct Forward(mpsc::UnboundedSender<Arc<Event>>);

impl EventHandler for Forward {
    fn handle_event(&self, event: Arc<Event>) {
        // Fails only while the session is being torn down.
        let _ = self.0.send(event);
    }
}

type Job = Pin<Box<dyn Future<Output = ()> + Send>>;

struct Session {
    client: Arc<Client>,
    handle: whatsapp_rust::bot::BotHandle,
    stop: oneshot::Sender<()>,
    pump: JoinHandle<()>,
    outbox: mpsc::UnboundedSender<Job>,
    outbox_task: JoinHandle<()>,
    /// The library stopped reconnecting.
    ended: bool,
}

type Downloads = Arc<Mutex<HashSet<(ChatId, MessageId)>>>;

struct Worker {
    core: Arc<Core>,
    session_db: PathBuf,
    session: Option<Session>,
    signals: mpsc::UnboundedSender<(u64, Signal)>,
    /// Counts sessions, so signals from a replaced one are ignored.
    generation: u64,
    /// Transfers and lookups; dropped with the session.
    tasks: JoinSet<()>,
    downloads: Downloads,
    avatar_checked: HashSet<ChatId>,
    avatar_permits: Arc<Semaphore>,
    online: bool,
    open_chat: Option<ChatId>,
}

pub async fn run_worker(config: WorkerConfig, store: Arc<dyn ChatStore>, mut bridge: WorkerBridge) {
    let core = Arc::new(Core::new(store, bridge.sink(), config.media_cache_dir));
    core.emit(BackendEvent::SettingsLoaded(core.settings()));
    core.load_chats(ChatFilter::All);

    let (signals, mut signal_rx) = mpsc::unbounded_channel();
    let mut worker = Worker {
        core,
        session_db: config.session_db_path,
        session: None,
        signals,
        generation: 0,
        tasks: JoinSet::new(),
        downloads: Downloads::default(),
        avatar_checked: HashSet::new(),
        avatar_permits: Arc::new(Semaphore::new(AVATAR_CONCURRENCY)),
        online: false,
        open_chat: None,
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
    mut stop: oneshot::Receiver<()>,
    generation: u64,
    signals: mpsc::UnboundedSender<(u64, Signal)>,
) {
    let mut syncing = false;
    loop {
        let event = tokio::select! {
            biased;
            _ = &mut stop => break,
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
        let results = if matches!(&*event, Event::HistorySync(_)) {
            // Inflating and storing a chunk is CPU and disk heavy.
            let core = core.clone();
            tokio::task::spawn_blocking(move || ingest::handle(&core, &event))
                .await
                .unwrap_or_else(|error| {
                    tracing::error!(%error, "history sync ingestion failed");
                    Vec::new()
                })
        } else {
            ingest::handle(&core, &event)
        };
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

/// Ingestion is synchronous, so look up what it will need from the session store first.
async fn learn_identities(core: &Core, client: &Client, event: &Event) {
    if core.own().pn.is_none() {
        core.set_own(client.pn().as_ref(), client.lid().as_ref());
    }
    for address in event_addresses(event) {
        if !address.is_lid() || address.is_group() || core.knows_lid(&address.to_non_ad_string()) {
            continue;
        }
        if let Ok(Some(entry)) = client.get_lid_pn_entry(address).await
            && let Some(pn) = super::jid::parse(&format!("{}@s.whatsapp.net", entry.phone_number))
        {
            core.learn(address, &pn);
        }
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
        Event::PinUpdate(u) => addresses.push(&u.jid),
        Event::MuteUpdate(u) => addresses.push(&u.jid),
        Event::ArchiveUpdate(u) => addresses.push(&u.jid),
        Event::MarkChatAsReadUpdate(u) => addresses.push(&u.jid),
        Event::DeleteChatUpdate(u) => addresses.push(&u.jid),
        Event::ClearChatUpdate(u) => addresses.push(&u.jid),
        Event::StarUpdate(u) => addresses.push(&u.chat_jid),
        Event::DeleteMessageForMeUpdate(u) => addresses.push(&u.chat_jid),
        _ => {}
    }
    addresses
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
        .with_event_handler(Forward(event_tx))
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
        ended: false,
    })
}

impl Worker {
    fn client(&self) -> Option<Arc<Client>> {
        self.session
            .as_ref()
            .filter(|s| !s.ended)
            .map(|s| s.client.clone())
    }

    /// Runs after every job queued before it. Without a session it runs at once and reports
    /// that it is offline.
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

    fn send(&mut self, delivery: Option<outgoing::Delivery>) {
        if let Some(delivery) = delivery {
            let job = outgoing::deliver(self.core.clone(), self.client(), delivery);
            self.enqueue(job);
        }
    }

    /// For sends that upload first: the upload runs alongside, the send joins the outbox.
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
                    let _ = outbox.send(Box::pin(job));
                }
                None => job.await,
            }
        });
    }

    fn download(&mut self, chat: ChatId, message_id: MessageId) {
        let key = (chat.clone(), message_id.clone());
        if !lock(&self.downloads).insert(key.clone()) {
            return;
        }
        let downloads = self.downloads.clone();
        let job = actions::download(self.core.clone(), self.client(), chat, message_id);
        self.tasks.spawn(async move {
            job.await;
            lock(&downloads).remove(&key);
        });
    }

    fn queue_avatar(&mut self, chat: ChatId, full: bool, force: bool) {
        let Some(client) = self.client() else {
            return;
        };
        if !force {
            let has_file = self
                .core
                .get_chat(&chat)
                .and_then(|c| c.avatar_path)
                .is_some_and(|p| p.is_file());
            if has_file || !self.avatar_checked.insert(chat.clone()) {
                return;
            }
        } else {
            self.avatar_checked.insert(chat.clone());
        }
        let core = self.core.clone();
        let permits = self.avatar_permits.clone();
        self.tasks.spawn(async move {
            let Ok(_permit) = permits.acquire_owned().await else {
                return;
            };
            actions::fetch_avatar(core, client, chat, full).await;
        });
    }

    fn queue_missing_avatars(&mut self, filter: ChatFilter) {
        if self.client().is_none() {
            return;
        }
        let Some(chats) = self.core.checked(self.core.store.list_chats(filter)) else {
            return;
        };
        for chat in chats.into_iter().take(AVATAR_BATCH_LIMIT) {
            self.queue_avatar(chat.id, false, false);
        }
    }

    async fn connect(&mut self) {
        if self.session.as_ref().is_some_and(|s| !s.ended) {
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

    /// `drain` lets queued sends finish first (shutdown); otherwise they are dropped.
    async fn end_session(&mut self, drain: bool) {
        let Some(session) = self.session.take() else {
            self.tasks.shutdown().await;
            return;
        };
        let Session {
            client,
            handle,
            stop,
            pump,
            outbox,
            mut outbox_task,
            ..
        } = session;
        // Transfers hold outbox senders, so they go first or the queue never closes.
        self.tasks.shutdown().await;
        lock(&self.downloads).clear();
        self.avatar_checked.clear();
        drop(outbox);
        if !drain
            || tokio::time::timeout(Duration::from_secs(5), &mut outbox_task)
                .await
                .is_err()
        {
            outbox_task.abort();
        }
        // The pump finishes its current event, so nothing writes after this returns.
        let _ = stop.send(());
        let _ = pump.await;
        drop(client);
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, handle.shutdown())
            .await
            .is_err()
        {
            tracing::warn!("WhatsApp client did not shut down in time");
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
                let Some(client) = self.client() else {
                    return;
                };
                self.tasks
                    .spawn(actions::set_online(client.clone(), self.online));
                if let Some(chat) = self.open_chat.clone() {
                    self.tasks.spawn(actions::subscribe_presence(client, chat.clone()));
                    self.queue_avatar(chat, true, false);
                }
                self.queue_missing_avatars(ChatFilter::All);
            }
            Signal::LoggedOut => self.logged_out().await,
            Signal::Ended => {
                if let Some(session) = &mut self.session {
                    session.ended = true;
                }
            }
            Signal::AutoDownload(chat, id) => self.download(chat, id),
            Signal::RefreshAvatar { chat, removed } => {
                if removed {
                    self.avatar_checked.remove(&chat);
                    self.core.set_avatar(&chat, None);
                } else {
                    self.queue_avatar(chat, false, true);
                }
            }
            Signal::RefreshAvatars => self.queue_missing_avatars(ChatFilter::All),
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
        self.connect().await;
        let Some(client) = self.client() else {
            return;
        };
        let core = self.core.clone();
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
                    core.link_by_code(false);
                    core.emit(BackendEvent::Auth(AuthPrompt::Error(format!(
                        "Could not get a pairing code: {error}"
                    ))));
                }
            }
        });
    }

    async fn command(&mut self, command: UiCommand) {
        let core = self.core.clone();
        let client = self.client();
        match command {
            UiCommand::Connect => self.connect().await,
            UiCommand::RequestPairingCode { phone } => self.request_pairing_code(phone).await,
            UiCommand::CancelPairingCode => {
                if let Some(client) = client {
                    client.cancel_pair_code().await;
                }
                core.link_by_code(false);
            }
            UiCommand::Logout => self.logout().await,
            // Handled by the loop.
            UiCommand::Shutdown => {}

            UiCommand::LoadChats { filter } => {
                core.load_chats(filter);
                self.queue_missing_avatars(filter);
            }
            UiCommand::OpenChat { chat } => {
                self.open_chat = Some(chat.clone());
                if let Some(client) = client {
                    self.tasks
                        .spawn(actions::subscribe_presence(client, chat.clone()));
                }
                self.queue_avatar(chat, true, false);
            }
            UiCommand::LoadMessages {
                chat,
                before,
                limit,
            } => actions::load_messages(&core, chat, before, limit),
            UiCommand::LoadMessagesAround {
                chat,
                message_id,
                limit,
            } => actions::load_around(&core, chat, message_id, limit),
            UiCommand::Search {
                request_id,
                query,
                chat,
                limit,
            } => actions::search(&core, request_id, &query, chat.as_ref(), limit),

            UiCommand::SendText {
                chat,
                text,
                reply_to,
            } => {
                let delivery = outgoing::text(&core, &chat, text, reply_to.as_ref());
                self.send(delivery);
            }
            UiCommand::SendMedia {
                chat,
                path,
                kind,
                caption,
                reply_to,
            } => self.prepare_then_send(outgoing::attachment(
                core,
                client,
                outgoing::Attachment {
                    chat,
                    path,
                    kind,
                    caption,
                    reply_to,
                    voice: None,
                },
            )),
            UiCommand::SendVoiceNote {
                chat,
                path,
                duration_secs,
                waveform,
                reply_to,
            } => self.prepare_then_send(outgoing::attachment(
                core,
                client,
                outgoing::Attachment {
                    chat,
                    path,
                    kind: OutgoingMediaKind::Audio,
                    caption: None,
                    reply_to,
                    voice: Some((duration_secs, waveform)),
                },
            )),
            UiCommand::RetrySend { chat, message_id } => {
                self.prepare_then_send(outgoing::retry(core, client, chat, message_id));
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

            UiCommand::MarkRead { chat } => {
                self.enqueue(actions::mark_read(core, client, chat));
            }
            UiCommand::MarkUnread { chat } => {
                self.enqueue(actions::mark_unread(core, client, chat));
            }
            UiCommand::SetPinned { chat, pinned } => {
                self.enqueue(actions::set_flags(core, client, chat, ChatFlags::pinned(pinned)));
            }
            UiCommand::SetMuted { chat, until } => {
                self.enqueue(actions::set_flags(core, client, chat, ChatFlags::muted(until)));
            }
            UiCommand::SetArchived { chat, archived } => {
                self.enqueue(actions::set_flags(
                    core,
                    client,
                    chat,
                    ChatFlags::archived(archived),
                ));
            }
            UiCommand::DeleteChat { chat } => {
                self.enqueue(actions::delete_chat(core, client, chat));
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

            UiCommand::DownloadMedia { chat, message_id } => self.download(chat, message_id),
            UiCommand::FetchGroupInfo { chat } => {
                self.queue_avatar(chat.clone(), true, false);
                self.tasks.spawn(actions::group_info(core, client, chat));
            }
            UiCommand::FetchContactInfo { user } => {
                self.queue_avatar(ChatId::new(user.0.clone()), true, false);
                self.tasks.spawn(actions::contact_info(core, client, user));
            }

            UiCommand::LoadSettings => {
                core.emit(BackendEvent::SettingsLoaded(core.settings()));
            }
            UiCommand::UpdateSettings(settings) => core.set_settings(settings),
        }
    }
}
