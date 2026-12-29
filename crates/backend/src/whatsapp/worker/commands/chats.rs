use super::*;

impl Worker {
    #[allow(unused_variables)]
    pub(super) async fn command_chats(
        &mut self,
        command: UiCommand,
        core: Arc<Core>,
        client: Option<Arc<Client>>,
    ) {
        match command {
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
                if let Some(client) = client.clone() {
                    self.tasks
                        .spawn(actions::subscribe_presence(client, chat.clone()));
                }
                let signals = self.signals.clone();
                let generation = self.generation;
                let task_core = core.clone();
                self.tasks.spawn(async move {
                    let read_chat = chat.clone();
                    let read_core = task_core.clone();
                    let Ok(Some((epoch, summary, group, has_full_avatar))) =
                        tokio::task::spawn_blocking(move || {
                            let (epoch, _db_guard) = read_core.begin_blocking_db_work()?;
                            if read_core.is_fenced(epoch) {
                                return None;
                            }
                            actions::load_comment_counts(&read_core, read_chat.clone());
                            let summary = read_core.get_chat(&read_chat);
                            let group = read_chat
                                .as_str()
                                .ends_with("@g.us")
                                .then(|| read_core.get_group(&read_chat))
                                .flatten();
                            let has_full_avatar = summary
                                .as_ref()
                                .and_then(|summary| summary.avatar_path.as_deref())
                                .is_some_and(|path| {
                                    path.is_file() && full_avatar_path(path).is_file()
                                });
                            (!read_core.is_fenced(epoch))
                                .then_some((epoch, summary, group, has_full_avatar))
                        })
                        .await
                    else {
                        return;
                    };
                    if task_core.is_fenced(epoch) {
                        return;
                    }
                    if let Some(summary) = summary {
                        task_core.emit_chat(summary);
                    }
                    let has_group = group.is_some();
                    if let Some(group) = group {
                        task_core.emit(BackendEvent::GroupInfoLoaded(group));
                    }
                    if let Some(client) = client {
                        if !has_full_avatar {
                            let _ =
                                signals.send((generation, Signal::FetchFullAvatar(chat.clone())));
                        }
                        if chat.as_str().ends_with("@g.us") && !has_group {
                            actions::group_info(task_core, Some(client), chat).await;
                        }
                    }
                });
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
                oldest_seq,
                count,
            } => self.fetch_remote_history(
                chat,
                oldest_id,
                oldest_from_me,
                oldest_timestamp,
                oldest_seq,
                count,
            ),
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
            UiCommand::LoadGlobalMedia {
                filter,
                sort,
                before,
                limit,
            } => {
                self.spawn_blocking_read(move || {
                    actions::load_global_media(&core, filter, sort, before, limit);
                });
            }
            UiCommand::LoadStorageOverview => {
                self.spawn_blocking_read(move || actions::load_storage_overview(&core));
            }
            UiCommand::LoadStorageChat { chat } => {
                self.spawn_blocking_read(move || actions::load_storage_chat(&core, chat));
            }
            UiCommand::DeleteStorageMedia { items } => {
                self.spawn_blocking_read(move || actions::delete_storage_media(&core, items));
            }
            UiCommand::ClearChatMedia { chat } => {
                self.spawn_blocking_read(move || actions::clear_chat_media(&core, chat));
            }
            UiCommand::LoadCommonGroups { user } => {
                self.spawn_blocking_read(move || {
                    actions::load_common_groups(&core, user);
                });
            }
            UiCommand::LoadBlocklist => {
                self.tasks.spawn(actions::load_blocklist(core, client));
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
                self.tasks
                    .spawn(actions::remove_contact(core, client, user));
            }
            UiCommand::FindByUsername { username, key } => {
                self.tasks
                    .spawn(actions::find_by_username(core, client, username, key));
            }
            UiCommand::LoadStarredMessages { chat, limit } => {
                self.spawn_blocking_read(move || {
                    actions::load_starred(&core, chat, limit);
                });
            }
            UiCommand::LoadLabeledMessages { label_id, limit } => {
                self.spawn_blocking_read(move || {
                    actions::load_labeled(&core, label_id, limit);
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
                core, client, chat, message_id, favorite,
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
                audience,
            } => {
                self.tasks.spawn(actions::post_text_status(
                    core,
                    client,
                    text,
                    background_argb,
                    font,
                    audience,
                ));
            }
            UiCommand::PostMediaStatus {
                path,
                caption,
                audience,
            } => {
                self.tasks.spawn(actions::post_media_status(
                    core, client, path, caption, audience,
                ));
            }
            UiCommand::DeleteOwnStatus { id } => {
                self.tasks
                    .spawn(actions::delete_own_status(core, client, id));
            }
            UiCommand::ClearArchivedStatuses => {
                actions::clear_archived_statuses(&core);
            }
            UiCommand::LoadStatusViewers { status_id } => {
                self.spawn_blocking_read(move || actions::load_status_viewers(&core, status_id));
            }
            UiCommand::LoadStatusAudience => {
                self.tasks
                    .spawn(actions::load_status_audience(core, client));
            }
            other => self.command_messages(other, core, client).await,
        }
    }
}
