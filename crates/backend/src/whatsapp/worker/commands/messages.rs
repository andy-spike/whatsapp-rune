use super::*;

impl Worker {
    #[allow(unused_variables)]
    pub(super) async fn command_messages(
        &mut self,
        command: UiCommand,
        core: Arc<Core>,
        client: Option<Arc<Client>>,
    ) {
        match command {
            UiCommand::SendText {
                chat,
                text,
                reply_to,
                reply_chat,
                mentions,
            } => {
                let should_preview = client.as_ref().is_some_and(|c| c.is_logged_in())
                    && !core.settings().disable_link_previews
                    && crate::whatsapp::convert::first_https_url(&text).is_some();
                if let Some(delivery) = outgoing::prepare_text(
                    &core,
                    &chat,
                    text,
                    reply_to.as_ref(),
                    reply_chat.as_ref(),
                    mentions,
                ) {
                    if should_preview {
                        let (tx, rx) = tokio::sync::oneshot::channel();
                        let preview_core = core.clone();
                        self.tasks.spawn(async move {
                            let _ = tx.send(outgoing::attach_link_preview(&preview_core, delivery).await);
                        });
                        let active_session = self.active_session.clone();
                        self.enqueue(async move {
                            let Ok(delivery) = rx.await else {
                                return;
                            };
                            let live_client = lock(&active_session)
                                .as_ref()
                                .map(|(c, _)| c.clone())
                                .or(client);
                            outgoing::deliver(core, live_client, delivery).await;
                        });
                    } else {
                        self.enqueue(async move {
                            outgoing::deliver(core, client, delivery).await;
                        });
                    }
                }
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
                video_note,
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
                    video_note,
                },
            )),
            UiCommand::ScheduleMessage {
                chat,
                text,
                send_at,
                reply_to,
                reply_chat,
                mentions,
            } => {
                self.tasks.spawn(actions::schedule_send(
                    core,
                    client,
                    chat,
                    text,
                    send_at,
                    reply_to,
                    reply_chat,
                    mentions,
                ));
            }
            UiCommand::CancelScheduledMessage { chat, id } => {
                self.tasks
                    .spawn(actions::cancel_scheduled(core, client, chat, id));
            }
            UiCommand::LoadScheduledMessages => {
                self.spawn_blocking_read(move || actions::emit_scheduled(&core, None));
            }
            UiCommand::SendAlbum {
                chat,
                items,
                reply_to,
                reply_chat,
            } => {
                let core = self.core.clone();
                let client = self.client();
                self.tasks.spawn(outgoing::album(
                    core,
                    client,
                    outgoing::AlbumRequest {
                        chat,
                        items,
                        reply_to,
                        reply_chat,
                    },
                ));
            }
            UiCommand::SendVoiceNote {
                chat,
                path,
                duration_secs,
                waveform,
                reply_to,
                reply_chat,
                view_once,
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
                    view_once,
                    hd: false,
                    gif_playback: false,
                    video_note: false,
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
                extra_guests_allowed,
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
                    extra_guests_allowed,
                ));
            }
            UiCommand::RespondEvent {
                chat,
                message_id,
                status,
                extra_guests,
            } => {
                self.tasks.spawn(actions::respond_event(
                    core,
                    client,
                    chat,
                    message_id,
                    status,
                    extra_guests,
                ));
            }
            UiCommand::RespondInteractive {
                chat,
                message_id,
                card_index,
                action_index,
                row_id,
            } => {
                self.send(outgoing::respond(
                    &core,
                    &chat,
                    &message_id,
                    card_index,
                    action_index,
                    row_id.as_deref(),
                ));
            }
            UiCommand::FetchBusinessProfile { user } => {
                self.tasks
                    .spawn(actions::fetch_business_profile(core, client, user));
            }
            UiCommand::LoadOrderDetails { chat, message_id } => {
                self.tasks
                    .spawn(actions::load_order_details(core, client, chat, message_id));
            }
            UiCommand::SaveQuickReply {
                id,
                shortcut,
                message,
            } => {
                self.tasks.spawn(actions::save_quick_reply(
                    core, client, id, shortcut, message,
                ));
            }
            UiCommand::DeleteQuickReply { id } => {
                self.tasks
                    .spawn(actions::delete_quick_reply(core, client, id));
            }
            UiCommand::SendContactCard {
                chat,
                display_name,
                phone,
            } => {
                let delivery = outgoing::contact_card(&core, &chat, display_name, phone);
                self.send(delivery);
            }
            UiCommand::SendLocation {
                chat,
                latitude,
                longitude,
                name,
                address,
                reply_to,
                reply_chat,
            } => {
                let delivery = outgoing::location(
                    &core,
                    outgoing::LocationRequest {
                        chat,
                        latitude,
                        longitude,
                        name,
                        address,
                        reply_to,
                        reply_chat,
                    },
                );
                self.send(delivery);
            }
            UiCommand::SaveDraft { chat, draft } => {
                self.save_draft(core, chat, draft);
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
                mentions,
            } => self.enqueue(actions::edit_with_mentions(
                core, client, chat, message_id, text, mentions,
            )),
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
            UiCommand::SetDisappearingTimer {
                chat,
                duration_secs,
            } => {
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
            } => self.enqueue(actions::keep_message(core, client, chat, message_id, keep)),
            UiCommand::MarkViewOnceOpened { chat, message_id } => {
                self.enqueue_local(actions::mark_view_once_opened(core, client, chat, message_id));
            }
            UiCommand::FinishViewOnceMedia { chat, message_id } => {
                self.enqueue_local(actions::finish_view_once_media(core, chat, message_id));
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
            UiCommand::SetChatNotify { chat, notify_for } => {
                let chat = core.resolve_merged(&chat);
                core.set_chat_notify_for(&chat, notify_for);
            }
            other => self.command_groups(other, core, client).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::test_worker;
    use super::*;
    use crate::whatsapp::test_support::*;

    #[tokio::test]
    async fn send_text_persists_pending_immediately_in_order() {
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (_app, bridge_worker) = bridge::channel(None);
        let cache_dir = std::env::temp_dir().join(format!("wr-h5-{}", std::process::id()));
        let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), cache_dir));
        let mut worker = test_worker(core.clone(), PathBuf::from("/nonexistent/h5.db"));
        let chat = ChatId::new(ANA);
        for text in ["https://example.invalid/slow", "second"] {
            worker
                .command_messages(
                    UiCommand::SendText {
                        chat: chat.clone(),
                        text: text.into(),
                        reply_to: None,
                        reply_chat: None,
                        mentions: Vec::new(),
                    },
                    core.clone(),
                    None,
                )
                .await;
        }
        let messages = store.list_messages(&chat, None, 10).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].receipt, ReceiptState::Pending);
        assert_eq!(messages[1].receipt, ReceiptState::Pending);
        assert_eq!(
            messages[0].kind,
            MessageKind::Text("https://example.invalid/slow".into())
        );
        assert_eq!(messages[1].kind, MessageKind::Text("second".into()));
        assert!(messages[0].seq < messages[1].seq);
        worker.tasks.shutdown().await;
    }
}
