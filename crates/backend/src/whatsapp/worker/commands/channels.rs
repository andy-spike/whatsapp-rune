use super::*;

impl Worker {
    #[allow(unused_variables)]
    pub(super) async fn command_channels(
        &mut self,
        command: UiCommand,
        core: Arc<Core>,
        client: Option<Arc<Client>>,
    ) {
        match command {
            UiCommand::FetchFullAvatar { chat } => self.queue_avatar(chat, true, true),
            UiCommand::FetchContactInfo { user } => {
                self.queue_avatar(ChatId::new(user.0.clone()), true, false);
                self.tasks.spawn(actions::contact_info(core, client, user));
            }
            UiCommand::LoadOwnProfile => {
                self.tasks.spawn(actions::load_own_profile(core, client));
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
            UiCommand::ReloadSettings => {
                let read_core = core.clone();
                self.spawn_blocking_read(move || {
                    if let Err(error) = read_core.reload_settings() {
                        read_core.emit(BackendEvent::SettingsLoadFailed {
                            message: errors::friendly_action_error(
                                "Couldn't load your settings. Try again.",
                                &error,
                            ),
                        });
                    }
                });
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
                self.tasks
                    .spawn(actions::set_privacy_setting(core, client, kind, scope));
            }
            UiCommand::SetPrivacyExceptions { kind, users } => {
                self.tasks
                    .spawn(actions::set_privacy_exceptions(core, client, kind, users));
            }
            UiCommand::LoadPrivacyExceptions { kind } => {
                self.tasks
                    .spawn(actions::load_privacy_exceptions(core, client, kind));
            }
            UiCommand::LoadAccountNotices => {
                self.tasks
                    .spawn(actions::load_account_notices(core, client));
            }
            UiCommand::SetDefaultDisappearingTimer { secs } => {
                self.tasks
                    .spawn(actions::set_default_disappearing_timer(core, client, secs));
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
            UiCommand::PreviewChannelInvite { invite } => {
                self.tasks
                    .spawn(actions::preview_channel_invite(core, client, invite));
            }
            UiCommand::JoinChannelByInvite { invite } => {
                self.tasks
                    .spawn(actions::join_channel_by_invite(core, client, invite));
            }
            UiCommand::SetChannelAvatar { channel, path } => {
                self.tasks
                    .spawn(actions::set_channel_avatar(core, client, channel, path));
            }
            UiCommand::LoadChannelFollowers { channel } => {
                self.tasks
                    .spawn(actions::load_channel_followers(core, client, channel));
            }
            UiCommand::LoadChannelAdminInfo { channel } => {
                self.tasks
                    .spawn(actions::load_channel_admin_info(core, client, channel));
            }
            UiCommand::SetChannelFollowerMuted { channel, muted } => {
                self.tasks.spawn(actions::set_channel_follower_muted(
                    core, client, channel, muted,
                ));
            }
            UiCommand::DemoteChannelAdmin { channel, user } => {
                self.tasks
                    .spawn(actions::demote_channel_admin(core, client, channel, user));
            }
            UiCommand::TransferChannelOwnership { channel, user } => {
                self.tasks.spawn(actions::transfer_channel_ownership(
                    core, client, channel, user,
                ));
            }
            UiCommand::EditChannelPost {
                channel,
                server_id,
                text,
            } => {
                self.tasks.spawn(actions::edit_channel_post(
                    core, client, channel, server_id, text,
                ));
            }
            UiCommand::SendChannelMedia {
                channel,
                path,
                caption,
            } => {
                self.tasks.spawn(actions::send_channel_media(
                    core, client, channel, path, caption,
                ));
            }
            UiCommand::LeaveChannel { channel } => {
                self.tasks
                    .spawn(actions::leave_channel(core, client, channel));
            }
            UiCommand::SetChannelMuted { channel, muted } => {
                self.tasks
                    .spawn(actions::set_channel_muted(core, client, channel, muted));
            }
            UiCommand::SetChannelNotify { channel, notify } => {
                let mut settings = core.settings();
                settings.set_channel_notification(channel.as_str(), notify);
                if notify {
                    settings.notification_channels = true;
                }
                core.set_settings(settings);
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
            UiCommand::RevokeChannelPost { channel, server_id } => {
                self.tasks.spawn(actions::revoke_channel_post(
                    core, client, channel, server_id,
                ));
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
            UiCommand::StartVideoCall { chat } => {
                self.voip.start_video_call(&core, client, chat);
            }
            UiCommand::AcceptCall {
                call_id,
                with_video,
            } => {
                self.voip.accept_call(&core, client, call_id, with_video);
            }
            UiCommand::AcceptCallVideo => self.voip.accept_call_video(&core),
            UiCommand::StartCallVideo => self.voip.start_call_video(&core),
            UiCommand::StopCallVideo => self.voip.stop_call_video(&core),
            UiCommand::StartCallScreenShare => self.voip.start_call_screen_share(&core),
            UiCommand::StopCallScreenShare => self.voip.stop_call_screen_share(&core),
            UiCommand::StopAllCallVideo => self.voip.stop_all_local_video(&core),
            UiCommand::LoadCallCameras => self.voip.load_call_cameras(&core),
            UiCommand::HangUpCall => self.voip.hang_up(&core),
            UiCommand::SetCallMuted(muted) => self.voip.set_call_muted(&core, muted),
            UiCommand::SetCallSpeakerMuted(muted) => {
                self.voip.set_call_speaker_muted(&core, muted);
            }
            UiCommand::SetCallHandRaised(raised) => {
                self.voip.set_call_hand_raised(&core, raised);
            }
            UiCommand::SendCallReaction { emoji } => {
                self.voip.send_call_reaction(&core, emoji);
            }
            UiCommand::CreateCallLink { is_video } => {
                self.voip.create_call_link(&core, client, is_video);
            }
            UiCommand::PreviewCallLink { url_or_token } => {
                self.voip.preview_call_link(&core, client, url_or_token);
            }
            UiCommand::JoinCallLink {
                url_or_token,
                waiting_room,
            } => {
                self.voip
                    .join_call_link(&core, client, url_or_token, waiting_room);
            }
            UiCommand::SetCallApprovalRequired(enabled) => {
                self.voip.set_call_approval_required(&core, enabled);
            }
            UiCommand::AdmitWaitingUser { user } => {
                self.voip.admit_waiting_user(&core, user);
            }
            UiCommand::DenyWaitingUser { user } => {
                self.voip.deny_waiting_user(&core, user);
            }
            _ => {}
        }
    }
}
