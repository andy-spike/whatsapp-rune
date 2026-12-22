use super::*;
use super::core::sanitize_ui_error;

impl AppUiState {
    pub fn apply_event(&mut self, event: BackendEvent) -> bool {
        let pending_changed = self.resolve_pending_action(&event);
        let event = match super::media_ops::route_media_event(self, event) {
            Ok(event) => event,
            Err(changed) => return changed || pending_changed,
        };
        let event = match events_admin::handle_admin_event(self, event) {
            events_admin::AdminEventOutcome::Handled(changed) => {
                return changed || pending_changed;
            }
            events_admin::AdminEventOutcome::Unhandled(event) => event,
        };
        let event = match events_admin::handle_composer_event(self, event) {
            events_admin::ComposerEventOutcome::Handled(changed) => {
                return changed || pending_changed;
            }
            events_admin::ComposerEventOutcome::Unhandled(event) => event,
        };
        let changed = match event {
            BackendEvent::ConnectionChanged(state) => {
                if matches!(state, ConnectionState::Connected) {
                    self.media.auto_retried_media.clear();
                }
                let disconnected = matches!(
                    state,
                    ConnectionState::Disconnected { .. } | ConnectionState::Unlinked
                );
                let cleared_remote = disconnected && !self.chat.fetching_remote_history.is_empty();
                if disconnected {
                    self.chat.fetching_remote_history.clear();
                }
                let changed = self.session_step(SessionEvent::ConnectionChanged(state));
                let cleared_incoming = if disconnected {
                    self.calls_step(CallEvent::ClearIncoming)
                } else {
                    false
                };
                changed || cleared_remote || cleared_incoming
            }
            BackendEvent::Auth(prompt) => self.session_step(SessionEvent::AuthUpdated(prompt)),
            BackendEvent::OwnUserLoaded(user) => {
                self.session_step(SessionEvent::OwnUserLoaded(user))
            }
            BackendEvent::OwnProfileLoaded(profile) => self.apply_own_profile(profile),
            BackendEvent::LoggedOut => {
                self.media.auto_retried_media.clear();
                let changed = self.session_step(SessionEvent::LoggedOut);
                let cleared_incoming = self.calls_step(CallEvent::ClearIncoming);
                let has_password = self.settings.app_lock_hash.is_some();
                let locked = self.app_lock_step(AppLockEvent::LoggedOut { has_password });
                if has_password && self.app_lock.state == AppLockState::Locked {
                    self.app_lock.error = Some("Couldn't erase local data. Try again.".to_owned());
                }
                changed || cleared_incoming || locked
            }
            BackendEvent::ChatsLoaded { filter, chats } => {
                if filter == ChatFilter::All || self.chat_list.chats.is_empty() {
                    let archived_keep: Vec<ChatSummary> = {
                        let incoming_ids: HashSet<&ChatId> =
                            chats.iter().map(|c| &c.id).collect();
                        self.chat_list
                            .chats
                            .iter()
                            .filter(|c| {
                                (c.archived || c.locked) && !incoming_ids.contains(&c.id)
                            })
                            .cloned()
                            .collect()
                    };
                    self.chat_list.chats = chats;
                    self.chat_list.chats.extend(archived_keep);
                } else {
                    for chat in chats {
                        upsert_chat_vec(&mut self.chat_list.chats, chat);
                    }
                }
                self.sort_chats();
                self.bump_chats_version();
                self.prefetch_top_chats();
                true
            }
            BackendEvent::ChatMerged { from, into } => {
                self.on_chat_merged(from, into);
                true
            }
            BackendEvent::ChatUpserted(chat) => self.on_chat_upserted(chat),
            BackendEvent::ChatRemoved(chat_id) => self.on_chat_removed(chat_id),
            BackendEvent::ChatStarted(chat_id) => {
                if self.media_view.is_open() {
                    self.close_global_media();
                }
                self.chat_list.nav_section = NavSection::Chats;
                self.close_new_chat();
                self.groups.create_group_dialog.close();
                self.groups.join_group_dialog.close();
                self.groups.add_participants_dialog.close();
                self.groups.participant_menu.close();
                self.groups.confirm_leave_group.close();
                self.groups.member_label_dialog.close();
                self.communities.create_community_dialog.close();
                self.communities.create_subgroup_dialog.close();
                self.communities.link_subgroup_dialog.close();
                self.communities.confirm_deactivate_community.close();
                self.communities.members_dialog.close();
                self.communities.confirm_remove_member.close();
                self.channels.channel_join_dialog.close();
                self.select_chat(chat_id);
                true
            }
            BackendEvent::MessagesLoaded {
                chat,
                before,
                messages,
                has_more,
            } => self.on_messages_loaded(chat, before.is_some(), messages, has_more),
            BackendEvent::MessagesAroundLoaded {
                chat,
                anchor,
                messages,
            } => self.on_messages_around_loaded(chat, anchor, messages),
            BackendEvent::RemoteHistoryFetched { chat, added } => {
                self.chat.fetching_remote_history.remove(&chat);
                if added == 0 {
                    self.chat.remote_history_exhausted.insert(chat.clone());
                }
                self.chat.active_chat.id() == Some(&chat)
            }
            BackendEvent::MessageInfoLoaded {
                chat,
                message_id,
                receipts,
            } => {
                let Some(info) = self
                    .dialogs
                    .message_info
                    .as_mut()
                    .filter(|info| info.chat == chat && info.message_id == message_id)
                else {
                    return false;
                };
                let changed = !info.is_loaded() || info.receipts != receipts;
                info.receipts = receipts;
                info.phase = MessageInfoPhase::Loaded;
                changed
            }
            BackendEvent::MessageUpserted(msg) => self.on_message_upserted(msg),
            BackendEvent::MessageRemoved { chat, message_id } => {
                let visible = self.chat.active_chat.id() == Some(&chat);
                if self.audio.is_playing_target(&chat, &message_id) {
                    self.stop_audio_playback();
                }
                if self.media.video_playback.is_active_for(&chat, &message_id)
                    || self.media.video_lightbox.is_for(&chat, &message_id)
                {
                    self.close_video_lightbox();
                }
                self.media
                    .inline_gif_cache
                    .remove_message(&chat, &message_id);
                self.media
                    .inline_gif_attempted
                    .retain(|(c, m, _)| !(c == &chat && m == &message_id));
                self.invalidate_message_targets(&chat, Some(&message_id));
                self.chat.selection.step(SelectionEvent::MessageRemoved {
                    chat: chat.clone(),
                    message_id: message_id.clone(),
                });
                if self
                    .dialogs
                    .message_info
                    .as_ref()
                    .is_some_and(|info| info.chat == chat && info.message_id == message_id)
                {
                    self.dialogs.message_info.close();
                }
                let mut removed = false;
                if let Some(list) = self.chat.messages.get_mut(&chat) {
                    let before = list.len();
                    list.retain(|m| m.id != message_id);
                    removed = list.len() != before;
                }
                if removed {
                    self.bump_messages_version(&chat);
                }
                let starred_changed = self.starred_step(StarredEvent::MessageRemoved {
                    chat: chat.clone(),
                    message_id: message_id.clone(),
                });
                let mut gallery_changed =
                    self.media.gallery_cache.get_mut(&chat).is_some_and(|list| {
                        let before = list.len();
                        list.retain(|m| m.id != message_id);
                        list.len() != before
                    });
                let fx = self.media.gallery.step(GalleryEvent::MessageRemoved {
                    chat: chat.clone(),
                    message_id: message_id.clone(),
                });
                gallery_changed |= self.apply_effect(fx);
                let media_view_changed = self.media_view_step(GlobalMediaEvent::MessageRemoved {
                    chat: chat.clone(),
                    message_id: message_id.clone(),
                });
                (visible && removed) || starred_changed || gallery_changed || media_view_changed
            }
            BackendEvent::ReceiptChanged {
                chat,
                message_ids,
                receipt,
            } => {
                let card_changed = self.card_receipt_changed(&chat, &message_ids, receipt);
                let mut any_changed = false;
                if let Some(list) = self.chat.messages.get_mut(&chat) {
                    for msg in list.iter_mut() {
                        if message_ids.contains(&msg.id) {
                            let next = msg.receipt.advance(receipt);
                            if next != msg.receipt {
                                msg.receipt = next;
                                any_changed = true;
                            }
                        }
                    }
                }
                card_changed || (any_changed && self.chat.active_chat.id() == Some(&chat))
            }
            BackendEvent::MediaUpdated {
                chat,
                message_id,
                media,
            } => {
                let status = media.status.clone();
                let mut updated = false;
                if let Some(msg) = self.message_mut(&chat, &message_id)
                    && let Some(slot) = msg.kind.media_mut()
                    && *slot != media
                {
                    *slot = media.clone();
                    updated = true;
                }
                if updated {
                    self.media
                        .inline_gif_cache
                        .remove_message(&chat, &message_id);
                    self.media
                        .inline_gif_attempted
                        .retain(|(c, m, _)| !(c == &chat && m == &message_id));
                }
                if status == MediaStatus::Ready && self.chat.active_chat.id() == Some(&chat) {
                    let _ = self.schedule_gif_prefetch();
                }
                let target = (chat.clone(), message_id.clone());
                if status == MediaStatus::Ready
                    && self
                        .media
                        .pending_view_once_open
                        .matches(&chat, &message_id)
                {
                    self.media.pending_view_once_open.clear();
                    self.open_view_once_now(&chat, &message_id);
                    updated = true;
                }
                if matches!(status, MediaStatus::Failed(_) | MediaStatus::Unavailable)
                    && self
                        .media
                        .pending_view_once_open
                        .matches(&chat, &message_id)
                {
                    self.media.pending_view_once_open.clear();
                }
                if self.audio.pending.matches(&chat, &message_id) {
                    match status {
                        MediaStatus::Ready => {
                            self.audio_step(AudioEvent::ClearPendingPlayback);
                            self.start_playback(target);
                            updated = true;
                        }
                        MediaStatus::Failed(_) | MediaStatus::Unavailable => {
                            self.audio_step(AudioEvent::ClearPendingPlayback);
                        }
                        _ => {}
                    }
                }
                let mut gallery_changed = false;
                let cache_matches = self.media.gallery_cache.get_mut(&chat).is_some_and(|list| {
                    if let Some(message) = list.iter_mut().find(|m| m.id == message_id)
                        && let Some(slot) = message.kind.media_mut()
                        && *slot != media
                    {
                        *slot = media.clone();
                        true
                    } else {
                        false
                    }
                });
                gallery_changed |= cache_matches;
                let fx = self.media.gallery.step(GalleryEvent::MediaUpdated {
                    chat: chat.clone(),
                    message_id: message_id.clone(),
                    media: media.clone(),
                });
                gallery_changed |= self.apply_effect(fx);
                let media_view_changed = self.media_view_step(GlobalMediaEvent::MediaUpdated {
                    chat: chat.clone(),
                    message_id: message_id.clone(),
                    media,
                });
                (updated && self.chat.active_chat.id() == Some(&chat))
                    || gallery_changed
                    || media_view_changed
            }
            BackendEvent::SearchResults { request_id, hits } => {
                self.on_search_results(request_id, hits)
            }
            BackendEvent::ChatGalleryLoaded { chat, messages } => {
                let mut changed = self
                    .media
                    .gallery_cache
                    .insert(chat.clone(), messages.clone())
                    .as_ref()
                    != Some(&messages);
                let fx = self
                    .media
                    .gallery
                    .step(GalleryEvent::Loaded { chat, messages });
                changed |= self.apply_effect(fx);
                changed
            }

            BackendEvent::CommonGroupsLoaded { user, groups } => {
                let changed = self.contacts.common_groups.get(&user) != Some(&groups);
                self.contacts.common_groups.insert(user, groups);
                changed
            }
            BackendEvent::BlocklistLoaded(users) => {
                let next: HashSet<UserId> = users.into_iter().collect();
                let changed = self.contacts.blocklist != next;
                self.contacts.blocklist = next;
                self.contacts.blocklist_load = LoadState::Loaded;
                changed
            }
            BackendEvent::SecurityCodeLoaded {
                user,
                digits,
                qr_data,
            } => {
                let Some(state) = self.contacts.security_code.as_mut() else {
                    return false;
                };
                if state.user != user {
                    return false;
                }
                state.digits = digits;
                state.qr_data = qr_data;
                state.phase = SecurityCodePhase::Loaded;
                true
            }
            BackendEvent::StarredMessagesLoaded { chat, messages } => {
                self.starred_step(StarredEvent::Loaded { chat, messages })
            }
            BackendEvent::StickersLoaded(stickers) => {
                self.composer.stickers_load = LoadState::Loaded;
                let changed = self.composer.stickers != stickers;
                self.composer.stickers = stickers;
                changed
            }
            BackendEvent::ArchivedStatusesLoaded(archived) => {
                self.apply_archived_statuses(archived)
            }
            BackendEvent::StatusesLoaded(groups) => {
                let changed = self.status.statuses != groups;
                self.status.statuses = groups;
                self.status.load = LoadState::Loaded;
                let mut viewer_changed = false;
                if let Some(author) = self
                    .status
                    .status_viewer
                    .state()
                    .map(|viewer| viewer.author.clone())
                {
                    let items = self
                        .status
                        .statuses
                        .iter()
                        .find(|group| group.author == author)
                        .map(|group| group.items.len());
                    match items {
                        Some(len) if len > 0 => {
                            let clamped =
                                self.status.status_viewer.state_mut().is_some_and(|viewer| {
                                    if viewer.item_index >= len {
                                        viewer.item_index = len - 1;
                                        true
                                    } else {
                                        false
                                    }
                                });
                            if clamped {
                                self.reset_status_viewer_timing();
                                viewer_changed = true;
                            }
                        }
                        _ => {
                            self.status.status_viewer.close();
                            self.reset_status_viewer_timing();
                            viewer_changed = true;
                        }
                    }
                }
                if self.status.status_viewer.is_open() {
                    viewer_changed |= self.ensure_status_media_download();
                }
                changed || viewer_changed
            }
            BackendEvent::LabelsLoaded(labels) => {
                let changed = self.labels.items != labels;
                self.labels.items = labels;
                self.labels.load = LoadState::Loaded;
                let mut filter_reset = false;
                if let ChatFilter::Label(id) = &self.chat_list.filter
                    && !self.labels.items.iter().any(|label| &label.id == id)
                {
                    let removed = id.clone();
                    self.starred_step(StarredEvent::LabelDeleted { label_id: removed });
                    self.chat_list.filter = ChatFilter::All;
                    self.label_messages_step(LabelMessagesEvent::Clear);
                    filter_reset = true;
                }
                changed || filter_reset
            }
            BackendEvent::ContactsLoaded(contacts) => {
                for contact in &contacts {
                    self.contacts
                        .items
                        .insert(contact.id.clone(), contact.clone());
                }
                let mut sorted = contacts;
                sort_contacts(&mut sorted);
                self.contacts.contact_directory = sorted;
                true
            }
            BackendEvent::PresenceChanged {
                chat,
                user: _,
                name,
                state,
            } => self.on_presence_changed(chat, name, state),
            BackendEvent::ContactInfoLoaded(info) => {
                let active_contact = self.chat.info_drawer.is_open()
                    && self
                        .chat
                        .active_chat
                        .id()
                        .is_some_and(|c| c.as_str() == info.id.as_str());
                let visible = self.chat.info_drawer.is_open()
                    || self.contacts.new_chat_phase.is_open()
                    || self
                        .chat
                        .active_chat
                        .id()
                        .is_some_and(|c| c.as_str() == info.id.as_str());
                let changed = self.contacts.items.get(&info.id) != Some(&info);
                let contact_id = info.id.clone();
                self.contacts.items.insert(contact_id.clone(), info.clone());
                let mut directory_changed = false;
                if let Some(existing) = self
                    .contacts
                    .contact_directory
                    .iter_mut()
                    .find(|contact| contact.id == contact_id)
                {
                    if existing != &info {
                        *existing = info;
                        sort_contacts(&mut self.contacts.contact_directory);
                        directory_changed = true;
                    }
                } else {
                    self.contacts.contact_directory.push(info);
                    sort_contacts(&mut self.contacts.contact_directory);
                    directory_changed = true;
                }
                if active_contact {
                    self.request_contact_side_data(&contact_id);
                }
                (changed || directory_changed) && visible
            }
            BackendEvent::GroupInfoLoaded(info) => {
                let visible = self.chat.active_chat.id() == Some(&info.id);
                if let Some(link) = info.invite_link.clone() {
                    self.groups.group_invite_links.insert(info.id.clone(), link);
                }
                let changed = self.groups.group_info.get(&info.id) != Some(&info);
                let group_id = info.id.clone();
                self.groups.group_info.insert(group_id.clone(), info);
                if self.chat.info_drawer.is_open() && self.chat.active_chat.id() == Some(&group_id)
                {
                    self.request_gallery_preview(&group_id);
                }
                changed && visible
            }
            BackendEvent::GroupInviteLinkLoaded { chat, link } => {
                let changed =
                    self.groups.group_invite_links.get(&chat) != Some(&link)
                        || self.groups.group_info.get(&chat).is_some_and(|group| {
                            group.invite_link.as_deref() != Some(link.as_str())
                        });
                self.groups
                    .group_invite_links
                    .insert(chat.clone(), link.clone());
                if let Some(group) = self.groups.group_info.get_mut(&chat) {
                    group.invite_link = Some(link);
                }
                changed && self.chat.active_chat.id() == Some(&chat)
            }
            BackendEvent::GroupJoinRequestsLoaded { chat, requests } => {
                let changed = self.groups.group_join_requests.get(&chat) != Some(&requests);
                self.groups.group_join_requests_loaded.insert(chat.clone());
                self.groups
                    .group_join_requests
                    .insert(chat.clone(), requests);
                changed && self.chat.active_chat.id() == Some(&chat)
            }
            BackendEvent::CommunitiesLoaded(communities) => {
                let changed = self.communities.items != communities;
                self.communities.items = communities;
                self.communities.load = LoadState::Loaded;
                if let Some(selected) = self.communities.selected_community.selected().cloned()
                    && !self
                        .communities
                        .items
                        .iter()
                        .any(|community| community.id == selected)
                {
                    self.communities.selected_community.clear();
                    self.communities.community_subgroups.remove(&selected);
                }
                changed
            }
            BackendEvent::CommunitySubgroupsLoaded {
                community,
                subgroups,
            } => {
                let changed =
                    self.communities.community_subgroups.get(&community) != Some(&subgroups);
                self.communities
                    .community_subgroups
                    .insert(community.clone(), subgroups.clone());
                let mut summary_changed = false;
                if let Some(community_summary) = self
                    .communities
                    .items
                    .iter_mut()
                    .find(|summary| summary.id == community)
                    && community_summary.subgroups != subgroups
                {
                    community_summary.subgroups = subgroups;
                    summary_changed = true;
                }
                changed || summary_changed
            }
            BackendEvent::MessageCommentsLoaded {
                chat,
                parent_message_id,
                comments,
            } => {
                let count = comments.len();
                let key = (chat.clone(), parent_message_id.clone());
                let previous_count = self
                    .communities
                    .comment_counts
                    .get(&key)
                    .copied()
                    .unwrap_or(0);
                if count == 0 {
                    self.communities.comment_counts.remove(&key);
                } else {
                    self.communities.comment_counts.insert(key, count);
                }
                let mut changed = previous_count != count;
                if let Some(dialog) = self.communities.comments_dialog.state_mut()
                    && dialog.chat == chat
                    && dialog.parent_message_id == parent_message_id
                {
                    changed |= dialog.comments != comments || dialog.is_loading();
                    dialog.comments = comments;
                    dialog.phase = CommentsPhase::Loaded;
                }
                if changed && self.chat.active_chat.id() == Some(&chat) {
                    self.bump_messages_version(&chat);
                }
                changed
            }
            BackendEvent::CommentCountsUpdated { chat, counts } => {
                let next: HashMap<(ChatId, MessageId), usize> = counts
                    .into_iter()
                    .filter(|(_, count)| *count > 0)
                    .map(|(id, count)| ((chat.clone(), id), count))
                    .collect();
                let before: HashMap<(ChatId, MessageId), usize> = self
                    .communities
                    .comment_counts
                    .iter()
                    .filter(|((c, _), _)| c == &chat)
                    .map(|(key, count)| (key.clone(), *count))
                    .collect();
                self.communities
                    .comment_counts
                    .retain(|(c, _), _| c != &chat);
                self.communities.comment_counts.extend(next.clone());
                let changed = before != next;
                if changed && self.chat.active_chat.id() == Some(&chat) {
                    self.bump_messages_version(&chat);
                }
                changed
            }
            BackendEvent::QuickRepliesLoaded(replies) => {
                self.quick_replies_step(QuickReplyEvent::Loaded(replies))
            }
            BackendEvent::BusinessProfileLoaded { user, profile } => {
                self.interactive_step(InteractiveEvent::BusinessProfileLoaded { user, profile })
            }
            BackendEvent::OrderDetailsLoaded {
                chat,
                message_id,
                result,
            } => self.interactive_step(InteractiveEvent::OrderLoaded {
                chat,
                message_id,
                result,
            }),
            BackendEvent::SettingsLoaded(settings) => {
                let has_password = settings.app_lock_hash.is_some();
                let mut changed = false;
                if self.settings != settings {
                    self.settings = settings;
                    changed = true;
                }
                changed |= self.app_lock_step(AppLockEvent::SettingsLoaded { has_password });
                changed
            }
            BackendEvent::SettingsLoadFailed { message } => {
                self.app_lock_step(AppLockEvent::SettingsLoadFailed { message })
            }
            BackendEvent::PrivacySettingsLoaded(settings) => {
                self.settings_step(SettingsEvent::PrivacyLoaded(settings))
            }
            BackendEvent::ChannelsLoaded(channels) => {
                let was_loaded = self.channels.load.is_loaded();
                let was_loading = self.channels.load.is_loading();
                let changed = self.channels.items != channels || !was_loaded || was_loading;
                self.channels.items = channels;
                self.channels.load = LoadState::Loaded;
                let allowed: HashSet<ChatId> = self
                    .channels
                    .items
                    .iter()
                    .map(|channel| channel.id.clone())
                    .collect();
                let removed_selected = self
                    .channels
                    .selected_channel
                    .selected()
                    .is_some_and(|id| !allowed.contains(id));
                if removed_selected {
                    self.channels.selected_channel.clear();
                    self.channels.channel_draft = TextEdit::default();
                }
                self.channels
                    .channel_posts
                    .retain(|id, _| allowed.contains(id));
                self.channels
                    .channel_feeds
                    .retain(|id, _| allowed.contains(id));
                changed || removed_selected
            }
            BackendEvent::ChannelPostsLoaded {
                channel,
                posts,
                append_older,
            } => {
                let batch_len = posts.len();
                let was_loading = self
                    .channels
                    .channel_feeds
                    .get(&channel)
                    .copied()
                    .unwrap_or_default()
                    .was_loading();
                let mut next = if append_older {
                    self.channels
                        .channel_posts
                        .get(&channel)
                        .cloned()
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                for post in posts {
                    if let Some(existing) = next
                        .iter_mut()
                        .find(|existing| existing.server_id == post.server_id)
                    {
                        *existing = post;
                    } else {
                        next.push(post);
                    }
                }
                next.sort_by_key(|post| (post.timestamp, post.server_id));
                let changed = self.channels.channel_posts.get(&channel) != Some(&next);
                self.channels.channel_posts.insert(channel.clone(), next);
                self.channels.channel_feeds.insert(
                    channel,
                    ChannelFeedPhase::finish(batch_len >= CHANNEL_PAGE_SIZE),
                );
                changed || was_loading
            }
            BackendEvent::ChannelLiveUpdated { channel, posts } => {
                let mut changed = false;
                {
                    let entry = self.channels.channel_posts.entry(channel).or_default();
                    for post in posts {
                        if let Some(existing) = entry
                            .iter_mut()
                            .find(|existing| existing.server_id == post.server_id)
                        {
                            if post.message_id.is_empty() && post.timestamp == 0 {
                                if existing.reactions != post.reactions {
                                    existing.reactions = post.reactions.clone();
                                    changed = true;
                                }
                            } else if existing != &post {
                                *existing = post;
                                changed = true;
                            }
                        } else if !(post.message_id.is_empty() && post.timestamp == 0) {
                            entry.push(post);
                            changed = true;
                        }
                    }
                    if changed {
                        entry.sort_by_key(|post| (post.timestamp, post.server_id));
                    }
                }
                changed
            }
            BackendEvent::CallLogsLoaded(calls) => self.calls_step(CallEvent::RecordsLoaded {
                calls,
                in_calls_section: self.chat_list.nav_section == NavSection::Calls,
            }),
            BackendEvent::IncomingCallRinging(alert) => {
                self.calls_step(CallEvent::IncomingRinging(alert))
            }
            BackendEvent::IncomingCallEnded { call_id, reason } => {
                self.calls_step(CallEvent::IncomingEnded {
                    call_id,
                    reason,
                    in_calls_section: self.chat_list.nav_section == NavSection::Calls,
                })
            }
            BackendEvent::ActiveCallUpdated(call) => {
                self.calls_step(CallEvent::ActiveUpdated(call))
            }
            BackendEvent::CallReaction {
                call_id,
                participant,
                name,
                emoji,
            } => self.calls_step(CallEvent::Reaction {
                call_id,
                participant,
                name,
                emoji,
            }),
            BackendEvent::CallCamerasLoaded(cameras) => {
                self.calls_step(CallEvent::CamerasLoaded(cameras))
            }
            BackendEvent::CallLinkCreated { url, is_video } => {
                self.calls_step(CallEvent::CallLinkCreated { url, is_video })
            }
            BackendEvent::CallLinkPreviewFinished { preview } => {
                self.calls_step(CallEvent::CallLinkPreviewFinished { preview })
            }
            BackendEvent::Notify(_) => false,
            BackendEvent::Toast { message, is_error } => {
                if message == "No messages on or after that date" {
                    let _ = self.chat.pending_jump.step(PendingJumpEvent::ClearDateJump);
                }
                let message = if is_error {
                    sanitize_ui_error(message)
                } else {
                    message
                };
                self.push_toast(message, is_error);
                true
            }
            BackendEvent::Error { chat, message } => {
                self.fail_unacknowledged_card_answers(chat.as_ref());
                self.push_toast(sanitize_ui_error(message), true);
                true
            }
            _ => false,
        };
        changed || pending_changed
    }
}
