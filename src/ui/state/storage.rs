use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageDialogPhase {
    Closed,
    Overview,
    Chat { chat: ChatId },
}

impl StorageDialogPhase {
    pub fn is_open(&self) -> bool {
        !matches!(self, Self::Closed)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageConfirmPhase {
    Closed,
    DeleteSingle {
        count: u32,
        size: u64,
    },
    DeleteFirst {
        count: u32,
        size: u64,
        irreplaceable: u32,
    },
    DeleteSecond {
        count: u32,
        size: u64,
        irreplaceable: u32,
    },
    ClearSingle {
        chat: ChatId,
        count: u32,
        size: u64,
    },
    ClearFirst {
        chat: ChatId,
        count: u32,
        size: u64,
        irreplaceable: u32,
    },
    ClearSecond {
        chat: ChatId,
        count: u32,
        size: u64,
        irreplaceable: u32,
    },
}

impl StorageConfirmPhase {
    pub fn is_open(&self) -> bool {
        !matches!(self, Self::Closed)
    }
}

pub struct StorageState {
    pub phase: StorageDialogPhase,
    pub overview_load: LoadState,
    pub overview: Option<StorageOverview>,
    pub chat_load: LoadState,
    pub chat_files: Option<StorageChatFiles>,
    pub chat_cache: HashMap<ChatId, StorageChatFiles>,
    pub selected: HashSet<(ChatId, PathBuf)>,
    pub confirm: StorageConfirmPhase,
}

impl Default for StorageState {
    fn default() -> Self {
        Self {
            phase: StorageDialogPhase::Closed,
            overview_load: LoadState::Idle,
            overview: None,
            chat_load: LoadState::Idle,
            chat_files: None,
            chat_cache: HashMap::new(),
            selected: HashSet::new(),
            confirm: StorageConfirmPhase::Closed,
        }
    }
}

impl StorageState {
    pub fn is_open(&self) -> bool {
        self.phase.is_open()
    }

    pub fn is_confirming(&self) -> bool {
        self.confirm.is_open()
    }

    pub fn current_files(&self) -> Vec<StorageFileEntry> {
        match &self.phase {
            StorageDialogPhase::Chat { chat } => self
                .chat_files
                .as_ref()
                .filter(|files| &files.chat_id == chat)
                .map(|files| files.files.clone())
                .unwrap_or_default(),
            StorageDialogPhase::Overview => self
                .overview
                .as_ref()
                .map(|overview| overview.large_files.clone())
                .unwrap_or_default(),
            StorageDialogPhase::Closed => Vec::new(),
        }
    }

    pub fn selected_entries(&self) -> Vec<StorageFileEntry> {
        self.current_files()
            .into_iter()
            .filter(|entry| {
                self.selected
                    .contains(&(entry.chat_id.clone(), entry.path.clone()))
            })
            .collect()
    }

    pub fn selected_summary(&self) -> (u32, u64, u32) {
        let mut count = 0u32;
        let mut size = 0u64;
        let mut irreplaceable = 0u32;
        for entry in self.selected_entries() {
            count = count.saturating_add(1);
            size = size.saturating_add(entry.size_bytes);
            if entry.irreplaceable {
                irreplaceable = irreplaceable.saturating_add(1);
            }
        }
        (count, size, irreplaceable)
    }

    pub fn cached_chat_files(&self, chat: &ChatId) -> Option<&StorageChatFiles> {
        self.chat_cache.get(chat)
    }

    fn confirm_delete_effect(&mut self, entries: Vec<StorageFileEntry>) -> Effect {
        if entries.is_empty() {
            self.confirm = StorageConfirmPhase::Closed;
            return Effect::none();
        }
        let count = entries.len().min(u32::MAX as usize) as u32;
        let size = entries.iter().map(|e| e.size_bytes).sum();
        let irreplaceable = entries.iter().filter(|e| e.irreplaceable).count() as u32;
        if irreplaceable > 0 {
            self.confirm = StorageConfirmPhase::DeleteFirst {
                count,
                size,
                irreplaceable,
            };
        } else {
            self.confirm = StorageConfirmPhase::DeleteSingle { count, size };
        }
        Effect::changed(true)
    }

    fn dispatch_delete_effect(&mut self) -> Effect {
        let entries = self.selected_entries();
        if entries.is_empty() {
            self.confirm = StorageConfirmPhase::Closed;
            return Effect::changed(true);
        }
        let items: Vec<StorageMediaRef> = entries
            .into_iter()
            .map(|entry| StorageMediaRef {
                chat_id: entry.chat_id,
                path: entry.path,
            })
            .collect();
        self.confirm = StorageConfirmPhase::Closed;
        self.selected.clear();
        Effect::changed(true).command(UiCommand::DeleteStorageMedia { items })
    }

    fn dispatch_clear_effect(&mut self, chat: ChatId) -> Effect {
        self.confirm = StorageConfirmPhase::Closed;
        Effect::changed(true).command(UiCommand::ClearChatMedia { chat })
    }
}

pub enum StorageEvent {
    Open,
    Close,
    OpenChat { chat: ChatId },
    Back,
    OverviewLoaded(StorageOverview),
    ChatLoaded(StorageChatFiles),
    ToggleSelect { chat: ChatId, path: PathBuf },
    ClearSelection,
    RequestDelete,
    RequestClear { chat: ChatId },
    ConfirmNext,
    CancelConfirm,
    ConfirmDelete,
    Deleted {
        chat: Option<ChatId>,
        deleted: u32,
        freed_bytes: u64,
        skipped: u32,
    },
}

impl StorageState {
    pub fn step(&mut self, event: StorageEvent) -> Effect {
        match event {
            StorageEvent::Open => {
                self.phase = StorageDialogPhase::Overview;
                self.overview_load = LoadState::Loading;
                self.selected.clear();
                self.confirm = StorageConfirmPhase::Closed;
                Effect::changed(true).command(UiCommand::LoadStorageOverview)
            }
            StorageEvent::Close => {
                let changed = self.phase.is_open()
                    || !self.selected.is_empty()
                    || self.confirm.is_open();
                self.phase = StorageDialogPhase::Closed;
                self.chat_files = None;
                self.chat_load = LoadState::Idle;
                self.selected.clear();
                self.confirm = StorageConfirmPhase::Closed;
                Effect::changed(changed)
            }
            StorageEvent::OpenChat { chat } => {
                self.phase = StorageDialogPhase::Chat { chat: chat.clone() };
                self.chat_load = LoadState::Loading;
                self.chat_files = self.chat_cache.get(&chat).cloned();
                self.selected.clear();
                self.confirm = StorageConfirmPhase::Closed;
                Effect::changed(true).command(UiCommand::LoadStorageChat { chat })
            }
            StorageEvent::Back => {
                if matches!(self.phase, StorageDialogPhase::Overview) {
                    return Effect::none();
                }
                self.phase = StorageDialogPhase::Overview;
                self.chat_files = None;
                self.chat_load = LoadState::Idle;
                self.selected.clear();
                self.confirm = StorageConfirmPhase::Closed;
                Effect::changed(true).command(UiCommand::LoadStorageOverview)
            }
            StorageEvent::OverviewLoaded(overview) => {
                let changed = self.overview.as_ref() != Some(&overview)
                    || self.overview_load.is_loading();
                self.overview = Some(overview);
                self.overview_load = LoadState::Loaded;
                Effect::changed(changed)
            }
            StorageEvent::ChatLoaded(files) => {
                let previous = self.chat_cache.insert(files.chat_id.clone(), files.clone());
                let changed = previous.as_ref() != Some(&files);
                if let StorageDialogPhase::Chat { chat } = &self.phase
                    && chat == &files.chat_id
                {
                    self.chat_files = Some(files);
                    self.chat_load = LoadState::Loaded;
                    return Effect::changed(true);
                }
                Effect::changed(changed)
            }
            StorageEvent::ToggleSelect { chat, path } => {
                if !self
                    .current_files()
                    .iter()
                    .any(|file| file.chat_id == chat && file.path == path)
                {
                    return Effect::none();
                }
                let key = (chat, path);
                if !self.selected.remove(&key) {
                    self.selected.insert(key);
                }
                Effect::changed(true)
            }
            StorageEvent::ClearSelection => {
                let changed = !self.selected.is_empty();
                self.selected.clear();
                Effect::changed(changed)
            }
            StorageEvent::RequestDelete => {
                let entries = self.selected_entries();
                self.confirm_delete_effect(entries)
            }
            StorageEvent::RequestClear { chat } => {
                let Some(files) = self.chat_cache.get(&chat) else {
                    return Effect::none()
                        .command(UiCommand::LoadStorageChat { chat });
                };
                if files.files.is_empty() {
                    return Effect::changed(true).toast(
                        "There's no downloaded media in this chat",
                        false,
                    );
                }
                let count = files.files.len().min(u32::MAX as usize) as u32;
                let size = files.files.iter().map(|file| file.size_bytes).sum();
                let irreplaceable =
                    files.files.iter().filter(|file| file.irreplaceable).count() as u32;
                self.confirm = if irreplaceable > 0 {
                    StorageConfirmPhase::ClearFirst {
                        chat,
                        count,
                        size,
                        irreplaceable,
                    }
                } else {
                    StorageConfirmPhase::ClearSingle { chat, count, size }
                };
                Effect::changed(true)
            }
            StorageEvent::ConfirmNext => match &self.confirm {
                StorageConfirmPhase::DeleteFirst {
                    count,
                    size,
                    irreplaceable,
                } => {
                    let (count, size, irreplaceable) = (*count, *size, *irreplaceable);
                    self.confirm = StorageConfirmPhase::DeleteSecond {
                        count,
                        size,
                        irreplaceable,
                    };
                    Effect::changed(true)
                }
                StorageConfirmPhase::ClearFirst {
                    chat,
                    count,
                    size,
                    irreplaceable,
                } => {
                    let (chat, count, size, irreplaceable) =
                        (chat.clone(), *count, *size, *irreplaceable);
                    self.confirm = StorageConfirmPhase::ClearSecond {
                        chat,
                        count,
                        size,
                        irreplaceable,
                    };
                    Effect::changed(true)
                }
                _ => Effect::none(),
            },
            StorageEvent::CancelConfirm => {
                let changed = self.confirm.is_open();
                self.confirm = StorageConfirmPhase::Closed;
                Effect::changed(changed)
            }
            StorageEvent::ConfirmDelete => match self.confirm.clone() {
                StorageConfirmPhase::DeleteSingle { .. }
                | StorageConfirmPhase::DeleteSecond { .. } => self.dispatch_delete_effect(),
                StorageConfirmPhase::ClearSingle { chat, .. }
                | StorageConfirmPhase::ClearSecond { chat, .. } => self.dispatch_clear_effect(chat),
                _ => Effect::none(),
            },
            StorageEvent::Deleted {
                chat,
                deleted,
                freed_bytes,
                skipped,
            } => {
                let mut effect = Effect::changed(true);
                let mut message = if deleted == 1 {
                    "Deleted 1 media file".to_owned()
                } else {
                    format!("Deleted {deleted} media files")
                };
                if freed_bytes > 0 {
                    message.push_str(&format!(
                        " · {} freed",
                        crate::ui::format::format_file_size(freed_bytes)
                    ));
                }
                if skipped > 0 {
                    message.push_str(&format!(" · {skipped} skipped"));
                }
                effect = effect.toast(message, false);
                if self.phase.is_open() {
                    effect = effect.command(UiCommand::LoadStorageOverview);
                    match &self.phase {
                        StorageDialogPhase::Chat { chat: open } => {
                            if chat.as_ref() == Some(open) || chat.is_none() {
                                effect =
                                    effect.command(UiCommand::LoadStorageChat { chat: open.clone() });
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(chat) = chat {
                    if !matches!(&self.phase, StorageDialogPhase::Chat { chat: open } if open == &chat) {
                        effect = effect.command(UiCommand::LoadStorageChat { chat });
                    }
                }
                effect
            }
        }
    }
}

impl AppUiState {
    pub fn storage_step(&mut self, event: StorageEvent) -> bool {
        let effect = self.storage.step(event);
        self.apply_effect(effect)
    }

    pub fn open_storage(&mut self) {
        self.storage_step(StorageEvent::Open);
    }

    pub fn close_storage(&mut self) {
        self.storage_step(StorageEvent::Close);
    }

    pub fn open_storage_chat(&mut self, chat: ChatId) {
        self.storage_step(StorageEvent::OpenChat { chat });
    }

    pub fn storage_back(&mut self) {
        self.storage_step(StorageEvent::Back);
    }

    pub fn toggle_storage_selection(&mut self, chat: &ChatId, path: &Path) {
        self.storage_step(StorageEvent::ToggleSelect {
            chat: chat.clone(),
            path: path.to_path_buf(),
        });
    }

    pub fn storage_clear_selection(&mut self) {
        self.storage_step(StorageEvent::ClearSelection);
    }

    pub fn request_storage_delete(&mut self) {
        self.storage_step(StorageEvent::RequestDelete);
    }

    pub fn storage_confirm_next(&mut self) {
        self.storage_step(StorageEvent::ConfirmNext);
    }

    pub fn storage_cancel_confirm(&mut self) {
        self.storage_step(StorageEvent::CancelConfirm);
    }

    pub fn storage_confirm_delete(&mut self) {
        self.storage_step(StorageEvent::ConfirmDelete);
    }

    pub fn request_clear_chat_media(&mut self, chat: ChatId) {
        self.storage_step(StorageEvent::RequestClear { chat });
    }
}
