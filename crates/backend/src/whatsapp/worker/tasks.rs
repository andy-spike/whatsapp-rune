use super::*;

pub(super) type Job = Pin<Box<dyn Future<Output = ()> + Send>>;

pub(super) type SessionDelivery<C = Arc<Client>> = (C, mpsc::UnboundedSender<Job>);

pub(super) type ActiveSession<C = Arc<Client>> = Arc<Mutex<Option<SessionDelivery<C>>>>;

pub(super) type Downloads = Arc<Mutex<HashSet<(ChatId, MessageId)>>>;

pub(super) async fn dispatch_to_active_session<C, F, Fut>(
    active_session: ActiveSession<C>,
    prepare: impl Future<Output = Option<outgoing::Delivery>> + Send + 'static,
    make_job: F,
) where
    C: Clone + Send + 'static,
    F: FnOnce(Option<C>, outgoing::Delivery) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let Some(delivery) = prepare.await else {
        return;
    };
    let (client, outbox) = match lock(&active_session).clone() {
        Some((client, outbox)) => (Some(client), Some(outbox)),
        None => (None, None),
    };
    let job = make_job(client, delivery);
    match outbox {
        Some(outbox) => {
            if let Err(rejected) = outbox.send(Box::pin(job)) {
                rejected.0.await;
            }
        }
        None => job.await,
    }
}

pub(super) fn spawn_offline_outbox(bg_tasks: &mut JoinSet<()>) -> mpsc::UnboundedSender<Job> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Job>();
    bg_tasks.spawn(async move {
        while let Some(job) = rx.recv().await {
            job.await;
        }
    });
    tx
}

impl Worker {
    pub(super) fn enqueue(&mut self, job: impl Future<Output = ()> + Send + 'static) {
        match &self.session {
            Some(session) => {
                let _ = session.outbox.send(Box::pin(job));
            }
            None => {
                let _ = self.offline_outbox.send(Box::pin(job));
            }
        }
    }

    pub(super) fn enqueue_local(&mut self, job: impl Future<Output = ()> + Send + 'static) {
        let _ = self.offline_outbox.send(Box::pin(job));
    }

    pub(super) fn spawn_blocking_read(&mut self, read: impl FnOnce() + Send + 'static) {
        let core = self.core.clone();
        self.tasks.spawn(async move {
            let _ = tokio::task::spawn_blocking(move || {
                let Some((_epoch, _db_guard)) = core.begin_blocking_db_work() else {
                    return;
                };
                read();
            })
            .await;
        });
    }

    pub(super) fn spawn_blocking_read_unquarantined(
        &mut self,
        read: impl FnOnce() + Send + 'static,
    ) {
        let core = self.core.clone();
        let epoch = core.wipe_epoch();
        self.tasks.spawn(async move {
            let _ = tokio::task::spawn_blocking(move || {
                if core.wipe_epoch() != epoch {
                    return;
                }
                read();
            })
            .await;
        });
    }

    pub(super) fn send(&mut self, delivery: Option<outgoing::Delivery>) {
        if let Some(delivery) = delivery {
            let job = outgoing::deliver(self.core.clone(), self.client(), delivery);
            self.enqueue(job);
        }
    }

    pub(super) fn prepare_then_send(
        &mut self,
        prepare: impl Future<Output = Option<outgoing::Delivery>> + Send + 'static,
    ) {
        let core = self.core.clone();
        let active_session = self.active_session.clone();
        self.tasks.spawn(dispatch_to_active_session(
            active_session,
            prepare,
            move |client, delivery| outgoing::deliver(core, client, delivery),
        ));
    }

    pub(super) fn download(&mut self, chat: ChatId, message_id: MessageId, auto: bool) {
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

    pub(super) fn queue_avatar(&mut self, chat: ChatId, full: bool, force: bool) {
        let Some(client) = self.client() else {
            return;
        };
        let key = (chat.clone(), full);
        if !force {
            let already = lock(&self.avatar_checked).contains(&key)
                || lock(&self.avatar_in_flight).contains(&key);
            if already {
                return;
            }
            let has_file = self.core.current_avatar(&chat).is_some_and(|p| {
                if full {
                    full_avatar_path(&p).is_file()
                } else {
                    p.is_file()
                }
            });
            if has_file || !lock(&self.avatar_checked).insert(key.clone()) {
                return;
            }
        } else {
            lock(&self.avatar_checked).insert(key.clone());
        }
        self.spawn_avatar_fetch(client, chat, full);
    }

    pub(super) fn queue_avatar_missing(&mut self, chat: ChatId, full: bool) {
        let Some(client) = self.client() else {
            return;
        };
        let key = (chat.clone(), full);
        if lock(&self.avatar_checked).contains(&key) || lock(&self.avatar_in_flight).contains(&key)
        {
            return;
        }
        if !lock(&self.avatar_checked).insert(key.clone()) {
            return;
        }
        self.spawn_avatar_fetch(client, chat, full);
    }

    fn spawn_avatar_fetch(&mut self, client: Arc<Client>, chat: ChatId, full: bool) {
        let key = (chat.clone(), full);
        if !lock(&self.avatar_in_flight).insert(key.clone()) {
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

    pub(super) fn queue_group_info(&mut self, chat: ChatId) {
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

    pub(super) fn queue_missing_avatars(&mut self, filter: ChatFilter) {
        if self.client().is_none() {
            return;
        }
        if !matches!(
            filter,
            ChatFilter::All | ChatFilter::Archived | ChatFilter::Locked
        ) {
            return;
        }
        let core = self.core.clone();
        let checked = self.avatar_checked.clone();
        let in_flight = self.avatar_in_flight.clone();
        let signals = self.signals.clone();
        let generation = self.generation;
        self.tasks.spawn(async move {
            let missing = tokio::task::spawn_blocking(move || {
                let Some((epoch, _db_guard)) = core.begin_blocking_db_work() else {
                    return Vec::new();
                };
                if core.is_fenced(epoch) {
                    return Vec::new();
                }
                let Some(chats) = core.checked(core.store.list_chats(filter)) else {
                    return Vec::new();
                };
                if core.is_fenced(epoch) {
                    return Vec::new();
                }
                let mut missing = Vec::new();
                for chat in chats {
                    if missing.len() >= AVATAR_BATCH_LIMIT {
                        break;
                    }
                    let has_file = chat.avatar_path.as_ref().is_some_and(|p| p.is_file());
                    let already = lock(&checked).contains(&(chat.id.clone(), false))
                        || lock(&in_flight).contains(&(chat.id.clone(), false));
                    if has_file || already {
                        continue;
                    }
                    missing.push(chat.id);
                }
                missing
            })
            .await
            .unwrap_or_default();
            if !missing.is_empty() {
                let _ = signals.send((generation, Signal::FetchAvatars(missing)));
            }
        });
    }
}
