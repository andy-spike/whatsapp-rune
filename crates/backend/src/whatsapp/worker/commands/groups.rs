use super::*;

impl Worker {
    #[allow(unused_variables)]
    pub(super) async fn command_groups(
        &mut self,
        command: UiCommand,
        core: Arc<Core>,
        client: Option<Arc<Client>>,
    ) {
        match command {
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
                self.tasks.spawn(actions::load_labels(core, client));
            }
            UiCommand::SaveLabel { id, name, color } => {
                self.tasks
                    .spawn(actions::save_label(core, client, id, name, color));
            }
            UiCommand::DeleteLabel { id } => {
                self.tasks.spawn(actions::delete_label(core, client, id));
            }
            UiCommand::SetChatTheme { chat, theme } => {
                self.tasks
                    .spawn(actions::set_chat_theme(core, client, chat, theme));
            }
            UiCommand::SetMessageLabel {
                chat,
                message_id,
                label_id,
                labeled,
            } => {
                self.tasks.spawn(actions::set_message_label(
                    core,
                    client,
                    chat,
                    message_id,
                    label_id,
                    labeled,
                ));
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
            UiCommand::ExportChat {
                export_id,
                chat,
                include_media,
                path,
            } => {
                let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
                lock(&self.export_cancels).insert(export_id, cancel.clone());
                let cancels = self.export_cancels.clone();
                let handle = tokio::spawn(async move {
                    let Some((epoch, _db_guard)) = core.begin_blocking_db_work() else {
                        lock(&cancels).remove(&export_id);
                        return;
                    };
                    if !core.is_fenced(epoch) {
                        actions::export_chat(core, export_id, chat, include_media, path, cancel)
                            .await;
                    }
                    lock(&cancels).remove(&export_id);
                });
                self.tasks.spawn(async move {
                    let _ = handle.await;
                });
            }
            UiCommand::CancelExport { export_id } => {
                if let Some(cancel) = lock(&self.export_cancels).get(&export_id) {
                    cancel.store(true, Ordering::Release);
                }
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
                self.tasks.spawn(actions::leave_group(core, client, chat));
            }
            UiCommand::FetchGroupInviteLink { chat, reset } => {
                self.tasks
                    .spawn(actions::fetch_group_invite_link(core, client, chat, reset));
            }
            UiCommand::PreviewGroupInvite { code_or_url } => {
                self.tasks
                    .spawn(actions::preview_group_invite(core, client, code_or_url));
            }
            UiCommand::JoinGroupByLink { code_or_url } => {
                self.tasks
                    .spawn(actions::join_group_by_link(core, client, code_or_url));
            }
            UiCommand::CancelJoinRequest { chat } => {
                self.tasks
                    .spawn(actions::cancel_join_request(core, client, chat));
            }
            UiCommand::SetGroupMemberLabel { chat, label } => {
                self.tasks
                    .spawn(actions::set_group_member_label(core, client, chat, label));
            }
            UiCommand::SetGroupMemberLinkMode { chat, all_members } => {
                self.tasks.spawn(actions::set_group_member_link_mode(
                    core,
                    client,
                    chat,
                    all_members,
                ));
            }
            UiCommand::SetGroupMemberShareHistoryMode {
                chat,
                all_members,
            } => {
                self.tasks.spawn(actions::set_group_member_share_history_mode(
                    core,
                    client,
                    chat,
                    all_members,
                ));
            }
            UiCommand::SetGroupLimitSharing { chat, enabled } => {
                self.tasks
                    .spawn(actions::set_group_limit_sharing(core, client, chat, enabled));
            }
            UiCommand::SetGroupAllowAdminReports { chat, allow } => {
                self.tasks.spawn(actions::set_group_allow_admin_reports(
                    core, client, chat, allow,
                ));
            }
            UiCommand::AddGroupParticipantsWithHistory { chat, users } => {
                self.tasks.spawn(actions::add_group_participants_with_history(
                    core, client, chat, users,
                ));
            }
            UiCommand::ReportMessageToAdmins { chat, message_id } => {
                self.tasks.spawn(actions::report_message_to_admins(
                    core, client, chat, message_id,
                ));
            }
            UiCommand::FetchReportedMessages { chat } => {
                self.tasks
                    .spawn(actions::fetch_reported_messages(core, client, chat));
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
            UiCommand::HandleGroupJoinRequest {
                chat,
                user,
                approve,
            } => {
                self.tasks.spawn(actions::handle_group_join_request(
                    core, client, chat, user, approve,
                ));
            }
            UiCommand::LoadCommunities => {
                self.tasks.spawn(actions::load_communities(core, client));
            }
            UiCommand::LoadCommunitySubgroups { community } => {
                self.tasks
                    .spawn(actions::load_community_subgroups(core, client, community));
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
                hidden,
            } => {
                self.tasks.spawn(actions::create_community_subgroup(
                    core,
                    client,
                    community,
                    name,
                    participants,
                    hidden,
                ));
            }
            UiCommand::LinkCommunitySubgroup {
                community,
                subgroup,
                hidden,
            } => {
                self.tasks.spawn(actions::link_community_subgroup(
                    core, client, community, subgroup, hidden,
                ));
            }
            UiCommand::LoadCommunityMembers { community } => {
                self.tasks
                    .spawn(actions::load_community_members(core, client, community));
            }
            UiCommand::RemoveCommunityMember { community, user } => {
                self.tasks.spawn(actions::remove_community_member(
                    core, client, community, user,
                ));
            }
            UiCommand::UnlinkCommunitySubgroup {
                community,
                subgroup,
            } => {
                self.tasks.spawn(actions::unlink_community_subgroup(
                    core, client, community, subgroup,
                ));
            }
            UiCommand::JoinCommunitySubgroup {
                community,
                subgroup,
            } => {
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
            other => self.command_channels(other, core, client).await,
        }
    }
}
