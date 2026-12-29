use super::convert::{self, Content};
use super::core::{ChatFlags, Core, LinkingEvent, PendingAction, now, set_last};
use super::jid;
use crate::bridge::BackendEvent;
use crate::domain::{
    AuthPrompt, CallDirection, CallOutcome, CallRecord, ChatId, ChatLabel, ChatSummary,
    CommentItem, ConnectionState, EventRsvp, EventRsvpStatus, GroupParticipant, IncomingCallAlert,
    Mention, MessageId, MessageItem, MessageKind, PollOption, PollVote,
    PresenceState, QuotedMessage, Reaction, ReceiptState, StatusItem, UserId,
};
use crate::storage::{HistoryExistingUpdate, PendingMutation, PendingMutationKind};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use whatsapp_rust::Jid;
use whatsapp_rust::prelude::{MessageBuilderExt, MessageExt, wa};
use whatsapp_rust::types::call::{
    CallAction, CallEndedElsewhere, ElsewhereOutcome, IncomingCall, MissedCall,
};
use whatsapp_rust::types::events::{
    CallLogHistory, CallLogSync, Event, GroupUpdate, InboundMessage, Receipt, UnavailableType,
    UndecryptableMessage,
};
use whatsapp_rust::types::message::{EditAttribute, MessageInfo};
use whatsapp_rust::types::presence::{ChatActivity, PresenceStatus, ReceiptType};
use whatsapp_rust::wacore::event::decrypt_event_response_with_secret;
use whatsapp_rust::wacore::poll::{
    PollVoteCiphertext, compute_option_hash, decrypt_poll_vote_with_secret,
};
use whatsapp_rust::wacore::stanza::groups::GroupNotificationAction;
use whatsapp_rust::wacore_binary::JidExt;
use whatsapp_rust::waproto::protobuf::Message as _;

use super::actions;
use super::core;
use super::outgoing;

#[derive(Debug, PartialEq, Eq)]
pub enum Signal {
    Paired,
    AccountSwitched,
    AccountSwitchConfirmRequired {
        pn: Option<String>,
        lid: Option<String>,
        prompt: crate::domain::AccountSwitchPrompt,
    },
    AppStateResyncFinished {
        ok: bool,
    },
    AppStateStorageFailed,
    Connected,
    Disconnected,
    ServerLoggedOut {
        reason: String,
        remove_session: bool,
    },
    Ended,
    OfflineSyncCompleted,
    Syncing {
        done: bool,
        has_chats: bool,
    },
    OnDemandHistorySynced {
        session_id: String,
        chats: Vec<(ChatId, usize)>,
    },
    AutoDownload(ChatId, MessageId),
    RefreshAvatar {
        chat: ChatId,
        removed: bool,
    },
    RefreshAvatars,
    FetchAvatars(Vec<ChatId>),
    FetchFullAvatar(ChatId),
    FetchGroupInfo(ChatId),
    JoinedGroup {
        chat: ChatId,
        at: i64,
    },
    PairingCodeRefresh {
        force_manual: bool,
    },
}

fn state(core: &Core, state: ConnectionState) {
    core.emit(BackendEvent::ConnectionChanged(state));
}

fn auth(core: &Core, prompt: AuthPrompt) {
    core.emit(BackendEvent::Auth(prompt));
}

fn ended(core: &Core, reason: impl Into<String>) -> Vec<Signal> {
    state(
        core,
        ConnectionState::Disconnected {
            reason: reason.into(),
        },
    );
    vec![Signal::Ended]
}

pub fn handle(core: &Core, event: &Event) -> Vec<Signal> {
    if let Some(signals) = handle_connection_event(core, event) {
        return signals;
    }
    match event {
        Event::Messages(batch) => {
            let live = matches!(
                batch.origin,
                whatsapp_rust::types::events::BatchOrigin::Live
            );
            if batch.hook_committed {
                return if live {
                    announce_committed(core, &batch.messages)
                } else {
                    drain_committed(core, &batch.messages);
                    Vec::new()
                };
            }
            return batch
                .iter()
                .filter_map(|inbound| message(core, inbound, live))
                .collect();
        }
        Event::HistorySync(sync) => {
            let progress = sync
                .progress()
                .filter(|&p| p > 0 && p < 100)
                .map(|p| (p as f32) / 100.0);
            state(core, ConnectionState::Syncing { progress });
            let epoch = core.wipe_epoch();
            let (result, had_failure) = core.scope_storage_failures(|| {
                history_stream(
                    core,
                    sync.compressed_bytes(),
                    sync.decompressed_size() as u64,
                )
            });
            let fenced = core.is_fenced(epoch);
            let synced = match result {
                Ok(synced) => {
                    if !fenced && !had_failure {
                        let hash = crate::storage::sha256_hex(sync.compressed_bytes());
                        let _ = core.checked(core.store.mark_staged_history_ingested_by_hash(&hash));
                    } else if !fenced {
                        tracing::warn!(
                            sync_type = sync.sync_type(),
                            chunk_order = ?sync.chunk_order(),
                            "left staged history chunk pending after storage failure"
                        );
                    }
                    synced
                }
                Err(error) => {
                    tracing::error!(
                        sync_type = sync.sync_type(),
                        chunk_order = ?sync.chunk_order(),
                        %error,
                        "dropped an unreadable chat history chunk"
                    );
                    if !fenced {
                        let hash = crate::storage::sha256_hex(sync.compressed_bytes());
                        let _ = core.checked(core.store.mark_staged_history_ingested_by_hash(&hash));
                        core.error(None, "Could not read part of the chat history");
                    }
                    Vec::new()
                }
            };
            let mut signals = vec![Signal::Syncing {
                done: sync.progress().is_some_and(|p| p >= 100),
                has_chats: !synced.is_empty(),
            }];
            if let Some(session_id) = sync.peer_data_request_session_id() {
                signals.push(Signal::OnDemandHistorySynced {
                    session_id: session_id.to_owned(),
                    chats: synced,
                });
            }
            return signals;
        }
        Event::UndecryptableMessage(event) => undecryptable(core, event),
        Event::OfflineSyncCompleted(_) => {
            return vec![Signal::OfflineSyncCompleted];
        }
        Event::PictureUpdate(update) => {
            return vec![Signal::RefreshAvatar {
                chat: chat_id(core, &update.jid),
                removed: update.removed,
            }];
        }
        Event::Receipt(update) => return receipt(core, update).into_iter().collect(),
        Event::GroupUpdate(update) => return group_update(core, update).into_iter().collect(),
        Event::ServerAck(ack) => server_ack(core, ack),
        Event::ChatPresence(update) => chat_presence(core, update),
        Event::Presence(update) => user_presence(core, update),
        Event::NewsletterLiveUpdate(update) => return newsletter_live_update(core, update),
        Event::CallLogSync(update) => return call_log_sync(core, update),
        Event::CallLogHistory(history) => return call_log_history(core, history),
        Event::IncomingCall(incoming) => return incoming_call_event(core, incoming),
        Event::MissedCall(missed) => return missed_call_event(core, missed),
        Event::CallEndedElsewhere(ended) => return call_ended_elsewhere_event(core, ended),
        Event::ScheduledMessagePosted(posted) => {
            actions::scheduled_posted(
                core,
                posted.reveal_key_id.as_str(),
                posted.was_posted(),
            );
        }
        Event::ScheduledMessageRevealed(revealed) => {
            return scheduled_revealed(core, revealed).into_iter().collect();
        }
        _ => return handle_app_state_event(core, event),
    }
    Vec::new()
}

mod app_state;
mod call_events;
mod calls;
mod channel_posts;
mod chats;
mod committed;
mod connection;
mod history;
mod history_addons;
mod history_summary;
mod messages;
mod mutations;
mod polls;
mod quotes;
mod receipts;
mod timestamps;

pub use self::app_state::*;
pub use self::call_events::*;
pub use self::calls::*;
pub use self::channel_posts::*;
pub use self::chats::*;
pub use self::committed::*;
pub use self::connection::*;
use self::history_addons::*;
pub use self::history::*;
pub use self::history_summary::*;
pub use self::messages::*;
pub use self::mutations::*;
pub use self::polls::*;
pub use self::quotes::*;
pub use self::receipts::*;
pub use self::timestamps::*;

#[cfg(test)]
mod tests;
