use super::*;

pub(super) type Job = Pin<Box<dyn Future<Output = ()> + Send>>;

pub(super) type Downloads = Arc<Mutex<HashSet<(ChatId, MessageId)>>>;

impl Worker {
    pub(super) fn enqueue(&mut self, job: impl Future<Output = ()> + Send + 'static) {
        match &self.session {
            Some(session) => {
                let _ = session.outbox.send(Box::pin(job));
            }
            None => {
                self.tasks.spawn(job);
            }
        }
    }

    pub(super) fn spawn_blocking_read(&mut self, read: impl FnOnce() + Send + 'static) {
        self.tasks.spawn(async move {
            let _ = tokio::task::spawn_blocking(read).await;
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
                let Some(chats) = core.checked(core.store.list_chats(filter)) else {
                    return Vec::new();
                };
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
