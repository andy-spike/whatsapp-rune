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
            other => self.command_messages(other, core, client).await,
        }
    }
}
