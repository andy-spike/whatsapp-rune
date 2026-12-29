pub mod comments;
mod extras;
pub mod sqlite;
mod types;
pub use comments::CommentCatalog;
pub use extras::ChatStoreExtras;
pub use sqlite::{SqliteChatStore, backup};
pub use types::*;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::domain::{
    AppSettings, CallRecord, ChatDraft, ChatFilter, ChatId, ChatLabel, ChatNotify, ChatPin,
    ChatSummary, ChatTheme, ChatThemeEntry, ContactInfo, DatabaseBackupInfo, DatabaseBackupKind,
    DraftEntry, GroupInfo, MediaStatus, MediaViewCursor, MediaViewFilter, MediaViewPage,
    MediaViewSort, MessageCursor, MessageId, MessageItem, MessageReceiptEntry, QuickReply,
    Reaction, ReceiptState, ScheduledMessageItem, ScheduledState, SearchHit, SearchMediaFilter,
    StatusItem, StatusViewerEntry, UserId,
};

pub trait ChatStore: ChatStoreExtras + Send + Sync {
    fn upsert_chat(&self, chat: &ChatSummary) -> Result<()>;
    fn list_chats(&self, filter: ChatFilter) -> Result<Vec<ChatSummary>>;
    fn get_chat(&self, chat: &ChatId) -> Result<Option<ChatSummary>>;
    fn delete_chat(&self, chat: &ChatId) -> Result<bool>;
    fn merge_chat_atomic(
        &self,
        from: &ChatId,
        into: &ChatId,
    ) -> Result<Option<(ChatSummary, bool)>>;
    fn clear_messages_before(
        &self,
        chat: &ChatId,
        up_to_ts: i64,
        delete_starred: bool,
    ) -> Result<usize>;
    fn set_pinned(&self, chat: &ChatId, pinned: bool) -> Result<bool>;
    fn set_muted_until(&self, chat: &ChatId, until: Option<i64>) -> Result<bool>;
    fn set_archived(&self, chat: &ChatId, archived: bool) -> Result<bool>;
    fn set_chat_favorite(&self, chat: &ChatId, favorite: bool) -> Result<bool>;
    fn replace_favorite_chats(&self, chats: &[ChatId]) -> Result<()>;
    fn list_favorite_chat_ids(&self) -> Result<Vec<ChatId>> { Ok(Vec::new()) }
    fn save_deferred_chat_flags(&self, chat: &ChatId, flags: &StoredChatFlags) -> Result<()> { let _ = (chat, flags); Ok(()) }
    fn take_deferred_chat_flags(&self, chat: &ChatId) -> Result<Option<StoredChatFlags>> { let _ = chat; Ok(None) }
    fn delete_deferred_chat_flags(&self, chat: &ChatId) -> Result<()> { let _ = chat; Ok(()) }
    fn get_deferred_chat_flags(&self, chat: &ChatId) -> Result<Option<StoredChatFlags>> { let _ = chat; Ok(None) }
    fn upsert_chat_clearing_deferred(&self, chat: &ChatSummary) -> Result<()> { self.upsert_chat(chat) }
    fn set_marked_unread(&self, chat: &ChatId, marked: bool) -> Result<bool> { let _ = (chat, marked); Ok(false) }
    fn is_marked_unread(&self, chat: &ChatId) -> Result<bool> { let _ = chat; Ok(false) }
    fn remap_user_in_group_messages(&self, from_lid: &UserId, into_pn: &UserId) -> Result<()> { let _ = (from_lid, into_pn); Ok(()) }
    fn get_app_state_needs_resync(&self) -> Result<bool> { Ok(false) }
    fn set_app_state_needs_resync(&self, needs: bool) -> Result<()> { let _ = needs; Ok(()) }
    fn set_contact_disappearing_default(&self, user: &UserId, duration: u32, setting_timestamp: i64) -> Result<bool> { let _ = (user, duration, setting_timestamp); Ok(false) }
    fn get_contact_disappearing_default(&self, user: &UserId) -> Result<Option<(u32, i64)>> { let _ = user; Ok(None) }
    fn save_incoming_scheduled_envelope(&self, env: &IncomingScheduledEnvelope) -> Result<()> { let _ = env; Ok(()) }
    fn get_incoming_scheduled_envelope(&self, reveal_key_id: &str) -> Result<Option<IncomingScheduledEnvelope>> { let _ = reveal_key_id; Ok(None) }
    fn get_incoming_scheduled_envelope_for_chat(&self, chat: &ChatId, reveal_key_id: &str) -> Result<Option<IncomingScheduledEnvelope>> { let _ = (chat, reveal_key_id); Ok(None) }
    fn list_incoming_scheduled_envelopes_by_key(&self, reveal_key_id: &str) -> Result<Vec<IncomingScheduledEnvelope>> { let _ = reveal_key_id; Ok(Vec::new()) }
    fn delete_incoming_scheduled_envelope(&self, reveal_key_id: &str) -> Result<bool> { let _ = reveal_key_id; Ok(false) }
    fn delete_incoming_scheduled_envelope_for_chat(&self, chat: &ChatId, reveal_key_id: &str) -> Result<bool> { let _ = (chat, reveal_key_id); Ok(false) }
    fn take_incoming_scheduled_envelope(&self, reveal_key_id: &str) -> Result<Option<IncomingScheduledEnvelope>> { let _ = reveal_key_id; Ok(None) }
    fn save_pending_scheduled_reveal(&self, reveal: &PendingScheduledReveal) -> Result<()> { let _ = reveal; Ok(()) }
    fn get_pending_scheduled_reveal(&self, reveal_key_id: &str) -> Result<Option<PendingScheduledReveal>> { let _ = reveal_key_id; Ok(None) }
    fn get_pending_scheduled_reveal_for_chat(&self, chat: &ChatId, reveal_key_id: &str) -> Result<Option<PendingScheduledReveal>> { let _ = (chat, reveal_key_id); Ok(None) }
    fn delete_pending_scheduled_reveal(&self, reveal_key_id: &str) -> Result<bool> { let _ = reveal_key_id; Ok(false) }
    fn delete_pending_scheduled_reveal_for_chat(&self, chat: Option<&ChatId>, reveal_key_id: &str) -> Result<bool> { let _ = (chat, reveal_key_id); Ok(false) }
    fn take_pending_scheduled_reveal(&self, reveal_key_id: &str) -> Result<Option<PendingScheduledReveal>> { let _ = reveal_key_id; Ok(None) }
    fn get_scheduled_by_reveal(&self, reveal_key_id: &str) -> Result<Option<ScheduledMessageItem>> { let _ = reveal_key_id; Ok(None) }
    fn add_pending_read_receipt(&self, chat: &ChatId, sender_jid: Option<&str>, message_ids: &[String], created_at: i64) -> Result<()> { let _ = (chat, sender_jid, message_ids, created_at); Ok(()) }
    fn add_pending_read_receipt_with_range(&self, chat: &ChatId, sender_jid: Option<&str>, message_ids: &[String], message_range: Option<&OfflineMessageRange>, created_at: i64) -> Result<i64> {
        let _ = message_range;
        self.add_pending_read_receipt(chat, sender_jid, message_ids, created_at)?;
        Ok(0)
    }
    fn list_pending_read_receipts(&self) -> Result<Vec<PendingReadReceiptRow>> { Ok(Vec::new()) }
    fn delete_pending_read_receipt(&self, id: i64) -> Result<()> { let _ = id; Ok(()) }
    fn delete_pending_read_receipts_for_chat(&self, chat: &ChatId) -> Result<()> { let _ = chat; Ok(()) }
    fn add_pending_unread_mark(&self, chat: &ChatId, created_at: i64) -> Result<()> { let _ = (chat, created_at); Ok(()) }
    fn list_pending_unread_marks(&self) -> Result<Vec<ChatId>> { Ok(Vec::new()) }
    fn delete_pending_unread_mark(&self, chat: &ChatId) -> Result<()> { let _ = chat; Ok(()) }
    fn enqueue_offline_action(&self, chat: &ChatId, kind: &OfflineActionKind, created_at: i64) -> Result<i64> { let _ = (chat, kind, created_at); Ok(0) }
    fn enqueue_offline_action_with_range(&self, chat: &ChatId, kind: &OfflineActionKind, message_range: Option<&OfflineMessageRange>, created_at: i64) -> Result<i64> {
        let _ = message_range;
        self.enqueue_offline_action(chat, kind, created_at)
    }
    fn list_offline_actions(&self) -> Result<Vec<OfflineQueueItem>> { Ok(Vec::new()) }
    fn delete_offline_action(&self, id: i64) -> Result<bool> { let _ = id; Ok(false) }
    fn record_offline_action_attempt(&self, id: i64, error: &str) -> Result<u32> { let _ = (id, error); Ok(0) }
    fn delete_offline_send_for_message(&self, chat: &ChatId, message_id: &MessageId) -> Result<usize> { let _ = (chat, message_id); Ok(0) }
    fn has_queued_offline_send(&self, chat: &ChatId, message_id: &MessageId) -> Result<bool> { let _ = (chat, message_id); Ok(false) }
    fn queued_offline_send_state(&self, chat: &ChatId, message_id: &MessageId) -> Result<Option<bool>> { let _ = (chat, message_id); Ok(None) }
    fn check_integrity(&self) -> Result<()> { Ok(()) }
    fn create_backup(&self, kind: DatabaseBackupKind, now: i64) -> Result<Option<DatabaseBackupInfo>> { let _ = (kind, now); Ok(None) }
    fn create_routine_backup_if_due(&self, now: i64) -> Result<Option<DatabaseBackupInfo>> { let _ = now; Ok(None) }
    fn list_backups(&self) -> Result<Vec<DatabaseBackupInfo>> { Ok(Vec::new()) }
    fn upsert_community_comment(&self, comment: &crate::domain::CommentItem) -> Result<bool> { let _ = comment; Ok(false) }
    fn update_community_comment_text(&self, chat: &ChatId, id: &MessageId, text: &str) -> Result<Option<MessageId>> { let _ = (chat, id, text); Ok(None) }
    fn get_community_comment(&self, chat: &ChatId, id: &MessageId) -> Result<Option<crate::domain::CommentItem>> { let _ = (chat, id); Ok(None) }
    fn delete_community_comment(&self, chat: &ChatId, id: &MessageId, deleted_at: i64) -> Result<Option<MessageId>> { let _ = (chat, id, deleted_at); Ok(None) }
    fn list_community_comments(&self, chat: &ChatId, parent_message_id: &MessageId) -> Result<Vec<crate::domain::CommentItem>> { let _ = (chat, parent_message_id); Ok(Vec::new()) }
    fn count_community_comments(&self, chat: &ChatId) -> Result<Vec<(MessageId, usize)>> { let _ = chat; Ok(Vec::new()) }
    fn delete_community_comments_for_chat(&self, chat: &ChatId) -> Result<usize> { let _ = chat; Ok(0) }
    fn set_chat_locked(&self, chat: &ChatId, locked: bool) -> Result<bool>;
    fn list_labels(&self) -> Result<Vec<ChatLabel>>;
    fn upsert_label(&self, label: &ChatLabel) -> Result<()>;
    fn delete_label(&self, label_id: &str) -> Result<()>;
    fn set_chat_label(&self, chat: &ChatId, label_id: &str, labeled: bool) -> Result<()>;
    fn set_message_label(
        &self,
        chat: &ChatId,
        id: &MessageId,
        label_id: &str,
        labeled: bool,
    ) -> Result<bool> {
        let _ = (chat, id, label_id, labeled);
        Ok(false)
    }
    fn replace_labels_snapshot(
        &self,
        labels: &[ChatLabel],
        memberships: &[(ChatId, String)],
    ) -> Result<()>;
    fn list_quick_replies(&self) -> Result<Vec<QuickReply>>;
    fn upsert_quick_reply(&self, reply: &QuickReply) -> Result<()>;
    fn delete_quick_reply(&self, id: &str) -> Result<()>;
    fn set_unread_count(&self, chat: &ChatId, count: u32) -> Result<bool>;
    fn set_chat_ephemeral(&self, chat: &ChatId, secs: u32) -> Result<bool>;
    fn save_scheduled_message(&self, item: &ScheduledMessageItem) -> Result<()> {
        let _ = item;
        Ok(())
    }
    fn delete_scheduled_message(&self, id: &MessageId) -> Result<bool> {
        let _ = id;
        Ok(false)
    }
    fn update_scheduled_state(&self, id: &MessageId, state: ScheduledState) -> Result<bool> {
        let _ = (id, state);
        Ok(false)
    }
    fn mark_publishing_scheduled_unconfirmed(&self) -> Result<usize> {
        Ok(0)
    }
    fn delete_scheduled_by_reveal(&self, reveal_key_id: &str) -> Result<bool> {
        let _ = reveal_key_id;
        Ok(false)
    }
    fn get_scheduled_message(&self, id: &MessageId) -> Result<Option<ScheduledMessageItem>> {
        Ok(self
            .list_scheduled_messages(None)?
            .into_iter()
            .find(|item| &item.id == id))
    }
    fn list_scheduled_messages(
        &self,
        chat: Option<&ChatId>,
    ) -> Result<Vec<ScheduledMessageItem>> {
        let _ = chat;
        Ok(Vec::new())
    }
    fn set_chat_theme(&self, chat: &ChatId, theme: &ChatTheme) -> Result<bool> {
        let _ = (chat, theme);
        Ok(false)
    }
    fn clear_chat_theme(&self, chat: &ChatId, timestamp_ms: i64) -> Result<bool> {
        let _ = (chat, timestamp_ms);
        Ok(false)
    }
    fn get_chat_theme(&self, chat: &ChatId) -> Result<Option<ChatTheme>> {
        Ok(self
            .list_chat_themes()?
            .into_iter()
            .find(|entry| &entry.chat_id == chat)
            .map(|entry| entry.theme))
    }
    fn list_chat_themes(&self) -> Result<Vec<ChatThemeEntry>> {
        Ok(Vec::new())
    }
    fn save_draft(&self, chat: &ChatId, draft: &ChatDraft) -> Result<()> {
        let _ = (chat, draft);
        Ok(())
    }
    fn delete_draft(&self, chat: &ChatId) -> Result<bool> {
        let _ = chat;
        Ok(false)
    }
    fn get_draft(&self, chat: &ChatId) -> Result<Option<ChatDraft>> {
        Ok(self.list_drafts()?.into_iter().find(|entry| &entry.chat_id == chat).map(|entry| entry.draft))
    }
    fn list_drafts(&self) -> Result<Vec<DraftEntry>> {
        Ok(Vec::new())
    }
    fn set_chat_pinned_message(
        &self,
        chat: &ChatId,
        id: Option<&MessageId>,
        until: Option<i64>,
    ) -> Result<bool>;
    fn set_chat_pinned_messages(&self, chat: &ChatId, pins: &[ChatPin]) -> Result<bool>;
    fn set_chat_notify_for(&self, chat: &ChatId, notify_for: ChatNotify) -> Result<bool>;

    fn upsert_message(&self, message: &MessageItem) -> Result<()>;
    fn upsert_messages(&self, messages: &[MessageItem]) -> Result<()>;
    fn upsert_messages_with_raw(
        &self,
        messages: &[MessageItem],
        raw: &[(MessageId, Vec<u8>)],
    ) -> Result<()> {
        self.upsert_messages(messages)?;
        if let Some(chat) = messages.first().map(|m| m.chat_id.clone()) {
            for (id, bytes) in raw {
                self.set_raw_message(&chat, id, bytes)?;
            }
        }
        Ok(())
    }
    fn save_message_with_chat(
        &self,
        message: &MessageItem,
        raw: Option<&[u8]>,
        chat: &ChatSummary,
    ) -> Result<()> {
        self.upsert_message(message)?;
        if let Some(raw) = raw {
            self.set_raw_message(&message.chat_id, &message.id, raw)?;
        }
        self.upsert_chat(chat)
    }
    fn replace_message(&self, message: &MessageItem) -> Result<()> {
        self.upsert_message(message)
    }
    fn list_messages(
        &self,
        chat: &ChatId,
        before: Option<&MessageCursor>,
        limit: usize,
    ) -> Result<Vec<MessageItem>>;
    fn list_messages_around(
        &self,
        chat: &ChatId,
        id: &MessageId,
        limit: usize,
    ) -> Result<Vec<MessageItem>>;
    fn get_message(&self, chat: &ChatId, id: &MessageId) -> Result<Option<MessageItem>>;
    fn has_nearby_call_message(
        &self,
        chat_id: &ChatId,
        timestamp: i64,
        is_video: bool,
        outgoing: bool,
    ) -> Result<bool>;
    fn get_messages_by_ids(
        &self,
        chat: &ChatId,
        ids: &[MessageId],
    ) -> Result<HashMap<MessageId, MessageItem>> {
        let mut out = HashMap::new();
        for id in ids {
            if let Some(message) = self.get_message(chat, id)? {
                out.insert(id.clone(), message);
            }
        }
        Ok(out)
    }
    fn commit_history_conversation(
        &self,
        chat: &ChatId,
        existing_updates: &[HistoryExistingUpdate],
        messages: &[MessageItem],
        raw: &[(MessageId, Vec<u8>)],
        wire_senders: &[(MessageId, String)],
    ) -> Result<Vec<MessageId>> {
        self.commit_history_conversation_with_secrets(chat, existing_updates, messages, raw, wire_senders, &[])
    }
    fn commit_history_conversation_with_secrets(
        &self,
        chat: &ChatId,
        existing_updates: &[HistoryExistingUpdate],
        messages: &[MessageItem],
        raw: &[(MessageId, Vec<u8>)],
        wire_senders: &[(MessageId, String)],
        secrets: &[(MessageId, Vec<u8>)],
    ) -> Result<Vec<MessageId>> {
        let mut changed = Vec::new();
        for update in existing_updates {
            let mut did_change = false;
            if let Some(timestamp) = update.timestamp {
                did_change |= self.set_message_timestamp(chat, &update.id, timestamp)?;
            }
            if update.mark_deleted {
                did_change |= self.mark_deleted(chat, &update.id)?;
            }
            if update.mark_starred {
                did_change |= self.set_starred(chat, &update.id, true)?;
            }
            if let Some(receipt) = update.receipt {
                did_change |= self.update_receipt(chat, &update.id, receipt)?;
            }
            if did_change {
                changed.push(update.id.clone());
            }
        }
        self.upsert_messages_with_raw(messages, raw)?;
        for (id, sender) in wire_senders {
            self.set_wire_sender(chat, id, sender)?;
        }
        for (id, secret) in secrets {
            self.set_message_secret(chat, id, secret)?;
        }
        Ok(changed)
    }
    fn delete_message(&self, chat: &ChatId, id: &MessageId) -> Result<bool>;
    fn is_message_deleted_tombstone(&self, chat: &ChatId, id: &MessageId) -> Result<bool> { let _ = (chat, id); Ok(false) }
    fn list_deleted_tombstones(&self, chat: &ChatId) -> Result<std::collections::HashSet<MessageId>> { let _ = chat; Ok(std::collections::HashSet::new()) }
    fn mark_deleted(&self, chat: &ChatId, id: &MessageId) -> Result<bool>;
    fn scrub_deleted_message(&self, chat: &ChatId, id: &MessageId) -> Result<bool> { let _ = (chat, id); Ok(false) }
    fn scrub_deleted_message_collecting_quotes(&self, chat: &ChatId, id: &MessageId) -> Result<(bool, Vec<(ChatId, MessageId)>)> { Ok((self.scrub_deleted_message(chat, id)?, Vec::new())) }
    fn scrub_all_deleted_messages(&self) -> Result<usize> { Ok(0) }
    fn update_body(&self, chat: &ChatId, id: &MessageId, body: &str) -> Result<bool>;
    fn update_body_at(
        &self,
        chat: &ChatId,
        id: &MessageId,
        body: &str,
        edited_at: i64,
    ) -> Result<bool> {
        let _ = edited_at;
        self.update_body(chat, id, body)
    }
    fn restore_message_body(
        &self,
        chat: &ChatId,
        id: &MessageId,
        body: &str,
        edited: bool,
        edited_at: i64,
    ) -> Result<bool> {
        let _ = (chat, id, body, edited, edited_at);
        Ok(false)
    }
    fn get_message_edited_at(&self, chat: &ChatId, id: &MessageId) -> Result<Option<i64>> {
        let _ = (chat, id);
        Ok(None)
    }
    fn set_message_edited_at(&self, chat: &ChatId, id: &MessageId, edited_at: i64) -> Result<bool> {
        let _ = (chat, id, edited_at);
        Ok(false)
    }
    fn update_message_kind(
        &self,
        chat: &ChatId,
        id: &MessageId,
        kind: &crate::domain::MessageKind,
    ) -> Result<bool>;
    fn set_message_timestamp(&self, chat: &ChatId, id: &MessageId, timestamp: i64) -> Result<bool>;
    fn update_receipt(&self, chat: &ChatId, id: &MessageId, receipt: ReceiptState) -> Result<bool>;
    fn record_message_receipt(
        &self,
        chat: &ChatId,
        id: &MessageId,
        user: &UserId,
        receipt: ReceiptState,
        played: bool,
        at: i64,
    ) -> Result<bool>;
    fn list_message_receipts(
        &self,
        chat: &ChatId,
        id: &MessageId,
    ) -> Result<Vec<MessageReceiptEntry>>;
    fn set_receipt_failed(&self, chat: &ChatId, id: &MessageId) -> Result<bool>;
    fn mark_incoming_read(&self, chat: &ChatId) -> Result<usize>;
    fn mark_incoming_read_up_to(&self, chat: &ChatId, up_to_ts: i64) -> Result<usize>;
    fn count_unread_incoming_after(&self, chat: &ChatId, after_ts: i64) -> Result<u32>;
    fn fail_all_pending_outgoing(&self) -> Result<usize>;
    fn save_pending_mutation(&self, mutation: &PendingMutation) -> Result<()> {
        let _ = mutation;
        Ok(())
    }
    fn list_pending_mutations(&self, chat: &ChatId, target_id: &MessageId) -> Result<Vec<(i64, PendingMutation)>> {
        let _ = (chat, target_id);
        Ok(Vec::new())
    }
    fn delete_pending_mutations_by_seq(&self, seqs: &[i64]) -> Result<usize> {
        let _ = seqs;
        Ok(0)
    }
    fn take_pending_mutations(
        &self,
        chat: &ChatId,
        target: &MessageId,
    ) -> Result<Vec<PendingMutation>> {
        let _ = (chat, target);
        Ok(Vec::new())
    }
    fn prune_pending_mutations_before(&self, cutoff_ts: i64) -> Result<usize> {
        let _ = cutoff_ts;
        Ok(0)
    }
    fn list_pending_mutation_targets_for_existing_messages(
        &self,
    ) -> Result<Vec<(ChatId, MessageId)>> {
        Ok(Vec::new())
    }
    fn set_reaction(&self, chat: &ChatId, id: &MessageId, reaction: &Reaction) -> Result<bool>;
    fn set_reaction_at(
        &self,
        chat: &ChatId,
        id: &MessageId,
        reaction: &Reaction,
        ts: i64,
    ) -> Result<bool> {
        let _ = ts;
        self.set_reaction(chat, id, reaction)
    }
    fn set_starred(&self, chat: &ChatId, id: &MessageId, starred: bool) -> Result<bool>;
    fn set_message_kept(&self, chat: &ChatId, id: &MessageId, kept: bool) -> Result<bool>;
    fn mark_view_once_opened(&self, chat: &ChatId, id: &MessageId) -> Result<bool>;
    fn scrub_view_once_media(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        let _ = (chat, id);
        Ok(false)
    }
    fn scrub_opened_view_once_messages(&self) -> Result<usize> { Ok(0) }
    fn set_raw_message(&self, chat: &ChatId, id: &MessageId, raw: &[u8]) -> Result<bool>;
    fn get_raw_message(&self, chat: &ChatId, id: &MessageId) -> Result<Option<Vec<u8>>>;
    fn set_message_secret(&self, chat: &ChatId, id: &MessageId, secret: &[u8]) -> Result<bool>;
    fn get_message_secret(&self, chat: &ChatId, id: &MessageId) -> Result<Option<Vec<u8>>>;
    fn upsert_lid_pn(&self, lid: &str, pn: &str) -> Result<()> {
        let _ = (lid, pn);
        Ok(())
    }
    fn upsert_lid_pn_batch(&self, pairs: &[(String, String)]) -> Result<()> {
        for (lid, pn) in pairs {
            self.upsert_lid_pn(lid, pn)?;
        }
        Ok(())
    }
    fn load_lid_pn_map(&self) -> Result<Vec<(String, String)>> {
        Ok(Vec::new())
    }
    fn list_unmerged_lid_pairs(&self) -> Result<Vec<(String, String)>> {
        self.load_lid_pn_map()
    }
    fn set_wire_sender(&self, chat: &ChatId, id: &MessageId, sender: &str) -> Result<bool> {
        let _ = (chat, id, sender);
        Ok(false)
    }
    fn get_wire_sender(&self, chat: &ChatId, id: &MessageId) -> Result<Option<String>> {
        let _ = (chat, id);
        Ok(None)
    }
    fn search_messages(
        &self,
        query: &str,
        chat: Option<&ChatId>,
        limit: usize,
    ) -> Result<Vec<SearchHit>>;
    fn search_messages_filtered(
        &self,
        query: &str,
        chat: Option<&ChatId>,
        filter: Option<SearchMediaFilter>,
        limit: usize,
    ) -> Result<Vec<SearchHit>>;
    fn list_starred_messages(
        &self,
        chat: Option<&ChatId>,
        limit: usize,
    ) -> Result<Vec<MessageItem>>;
    fn list_labeled_messages(&self, label_id: &str, limit: usize) -> Result<Vec<MessageItem>> {
        let _ = (label_id, limit);
        Ok(Vec::new())
    }
    fn list_chat_gallery(&self, chat: &ChatId, limit: usize) -> Result<Vec<MessageItem>>;
    fn list_global_media(
        &self,
        filter: MediaViewFilter,
        sort: MediaViewSort,
        before: Option<&MediaViewCursor>,
        limit: usize,
    ) -> Result<MediaViewPage> {
        let _ = (filter, sort, before, limit);
        Ok(MediaViewPage::default())
    }
    fn stream_export_messages(
        &self,
        chat: &ChatId,
        now: i64,
        visitor: &mut dyn FnMut(MessageItem) -> Result<bool>,
    ) -> Result<()> {
        let _ = (chat, now, visitor);
        Ok(())
    }
    fn count_export_messages(&self, chat: &ChatId, now: i64) -> Result<u64> {
        let _ = (chat, now);
        Ok(0)
    }
    fn count_export_excluded(&self, chat: &ChatId) -> Result<u64> {
        let _ = chat;
        Ok(0)
    }
    fn media_references(
        &self,
        chat: Option<&ChatId>,
        now: i64,
    ) -> Result<Vec<crate::domain::MediaReference>> {
        let _ = (chat, now);
        Ok(Vec::new())
    }
    fn clear_media_for_paths(
        &self,
        chat: &ChatId,
        paths: &[PathBuf],
        now: i64,
    ) -> Result<crate::domain::ClearedMedia> {
        let _ = (chat, paths, now);
        Ok(crate::domain::ClearedMedia::default())
    }
    fn find_message_on_or_after(&self, chat: &ChatId, timestamp: i64) -> Result<Option<MessageId>>;

    fn upsert_contact(&self, contact: &ContactInfo) -> Result<()>;
    fn upsert_contacts_batch(&self, contacts: &[ContactInfo]) -> Result<()> {
        for contact in contacts {
            self.upsert_contact(contact)?;
        }
        Ok(())
    }
    fn get_contact(&self, id: &UserId) -> Result<Option<ContactInfo>>;
    fn list_contacts(&self) -> Result<Vec<ContactInfo>>;
    fn upsert_group(&self, group: &GroupInfo) -> Result<()>;
    fn get_group(&self, id: &ChatId) -> Result<Option<GroupInfo>>;
    fn list_common_groups(&self, user: &UserId) -> Result<Vec<GroupInfo>>;

    fn upsert_status(&self, item: &StatusItem, raw_proto: Option<&[u8]>) -> Result<()> {
        let _ = (item, raw_proto);
        Ok(())
    }
    fn delete_status(&self, id: &MessageId) -> Result<bool> {
        let _ = id;
        Ok(false)
    }
    fn delete_status_for_author(&self, id: &MessageId, author: &UserId, outgoing: bool) -> Result<bool> {
        let _ = (id, author, outgoing);
        Ok(false)
    }
    fn list_active_statuses(&self, since_ts: i64) -> Result<Vec<StatusItem>> {
        let _ = since_ts;
        Ok(Vec::new())
    }
    fn list_statuses_unpruned(&self, since_ts: i64) -> Result<Vec<StatusItem>> { self.list_active_statuses(since_ts) }
    fn get_status(&self, id: &MessageId) -> Result<Option<StatusItem>> {
        let _ = id;
        Ok(None)
    }
    fn list_archived_own_statuses(&self, before_ts: i64) -> Result<Vec<StatusItem>> {
        let _ = before_ts;
        Ok(Vec::new())
    }
    fn delete_archived_own_statuses(&self, before_ts: i64) -> Result<usize> {
        let _ = before_ts;
        Ok(0)
    }
    fn mark_status_viewed(&self, id: &MessageId) -> Result<bool> {
        let _ = id;
        Ok(false)
    }
    fn record_status_viewer(
        &self,
        status_id: &MessageId,
        viewer: &UserId,
        at: i64,
    ) -> Result<bool> {
        let _ = (status_id, viewer, at);
        Ok(false)
    }
    fn set_status_reaction(
        &self,
        status_id: &MessageId,
        viewer: &UserId,
        emoji: &str,
        at: i64,
    ) -> Result<bool> {
        let _ = (status_id, viewer, emoji, at);
        Ok(false)
    }
    fn list_status_viewers(&self, status_id: &MessageId) -> Result<Vec<StatusViewerEntry>> {
        let _ = status_id;
        Ok(Vec::new())
    }
    fn set_status_muted(&self, user: &UserId, muted: bool) -> Result<()> {
        let _ = (user, muted);
        Ok(())
    }
    fn list_muted_status_users(&self) -> Result<Vec<UserId>> {
        Ok(Vec::new())
    }
    fn get_status_raw_proto(&self, id: &MessageId) -> Result<Option<Vec<u8>>> {
        let _ = id;
        Ok(None)
    }
    fn update_status_media(
        &self,
        id: &MessageId,
        status: MediaStatus,
        local_path: Option<&Path>,
    ) -> Result<bool> {
        let _ = (id, status, local_path);
        Ok(false)
    }

    fn update_media(
        &self,
        chat: &ChatId,
        id: &MessageId,
        status: &MediaStatus,
        local_path: Option<&Path>,
        thumbnail_path: Option<&Path>,
    ) -> Result<bool>;
    fn set_media_sha256(&self, chat: &ChatId, id: &MessageId, sha256: &[u8]) -> Result<bool>;
    fn set_media_sha256_batch(&self, entries: &[(ChatId, MessageId, Vec<u8>)]) -> Result<usize>;
    fn find_media_by_sha256(
        &self,
        sha256: &[u8],
        exclude_chat: &ChatId,
        exclude_id: &MessageId,
        limit: usize,
    ) -> Result<Vec<MediaShaSibling>>;
    fn list_unindexed_media_raw(&self, limit: usize) -> Result<Vec<(ChatId, MessageId, Vec<u8>)>>;
    fn list_unindexed_media_raw_after(
        &self,
        after_row_id: i64,
        limit: usize,
    ) -> Result<Vec<UnindexedMediaRawRow>>;
    fn clear_media_path(&self, path: &Path) -> Result<usize>;
    fn clear_media_path_returning(&self, path: &Path) -> Result<Vec<(ChatId, MessageId)>> {
        let _ = self.clear_media_path(path)?;
        Ok(Vec::new())
    }
    fn irreplaceable_media_paths(&self) -> Result<Vec<PathBuf>> {
        Ok(Vec::new())
    }
    fn expired_messages(&self, now: i64, limit: usize) -> Result<Vec<ExpiredMessage>> {
        let _ = (now, limit);
        Ok(Vec::new())
    }
    fn next_expiration(&self, now: i64) -> Result<Option<i64>> {
        let _ = now;
        Ok(None)
    }
    fn media_path_referenced(
        &self,
        chat: &ChatId,
        id: &MessageId,
        path: &Path,
    ) -> Result<bool> {
        let _ = (chat, id, path);
        Ok(false)
    }
    fn max_message_timestamp(&self) -> Result<i64> {
        Ok(0)
    }
    fn is_message_expired(&self, chat: &ChatId, id: &MessageId, now: i64) -> Result<bool> {
        let _ = (chat, id, now);
        Ok(false)
    }
    fn expired_chat_ids(&self, now: i64) -> Result<Vec<ChatId>> {
        let _ = now;
        Ok(Vec::new())
    }
    fn delete_expired_message(
        &self,
        chat: &ChatId,
        id: &MessageId,
        files: &[PendingDeleteFile],
        now: i64,
    ) -> Result<bool> {
        let _ = (files, now);
        self.delete_message(chat, id)
    }
    fn delete_expired_message_collecting_quotes(&self, chat: &ChatId, id: &MessageId, files: &[PendingDeleteFile], now: i64) -> Result<(bool, Vec<(ChatId, MessageId)>)> { Ok((self.delete_expired_message(chat, id, files, now)?, Vec::new())) }
    fn pending_file_deletes(&self) -> Result<Vec<PendingFileDelete>> {
        Ok(Vec::new())
    }
    fn remove_pending_file_delete(&self, path: &Path) -> Result<bool> {
        let _ = path;
        Ok(false)
    }
    fn media_path_referenced_any(&self, path: &Path) -> Result<bool> {
        let _ = path;
        Ok(false)
    }

    fn load_settings(&self) -> Result<AppSettings>;
    fn save_settings(&self, settings: &AppSettings) -> Result<()>;

    fn get_account_owner(&self) -> Result<Option<AccountOwner>> {
        Ok(None)
    }
    fn set_account_owner(&self, owner: &AccountOwner) -> Result<()> {
        let _ = owner;
        Ok(())
    }
    fn get_wipe_pending(&self) -> Result<bool> {
        Ok(false)
    }
    fn get_wipe_state(&self) -> Result<(bool, bool)> {
        Ok((self.get_wipe_pending()?, false))
    }
    fn begin_logout_wipe(&self) -> Result<()> { Ok(()) }
    fn get_wipe_flags(&self) -> Result<WipeFlags> {
        let (wipe_media, wipe_session) = self.get_wipe_state()?;
        Ok(WipeFlags { wipe_db: false, wipe_session, wipe_media })
    }
    fn clear_wipe_session(&self) -> Result<()> { Ok(()) }
    fn clear_wipe_media(&self) -> Result<()> { Ok(()) }
    fn set_wipe_pending(&self, pending: bool) -> Result<()> {
        let _ = pending;
        Ok(())
    }
    fn get_chat_history_cutoff(&self, chat: &ChatId) -> Result<Option<(i64, i64)>> {
        let _ = chat;
        Ok(None)
    }
    fn set_chat_cleared_before(&self, chat: &ChatId, ts: i64) -> Result<()> {
        let _ = (chat, ts);
        Ok(())
    }
    fn set_chat_deleted_at(&self, chat: &ChatId, ts: i64) -> Result<()> {
        let _ = (chat, ts);
        Ok(())
    }

    fn upsert_call_log(&self, record: &CallRecord) -> Result<()>;
    fn list_call_logs(&self, limit: usize) -> Result<Vec<CallRecord>>;
    fn get_call_log(&self, call_id: &str) -> Result<Option<CallRecord>> {
        Ok(self
            .list_call_logs(usize::MAX)?
            .into_iter()
            .find(|record| record.call_id == call_id))
    }
    fn expire_stale_ongoing_calls(&self, older_than_ts: i64) -> Result<usize> {
        let _ = older_than_ts;
        Ok(0)
    }
    fn delete_call_log(&self, call_id: &str) -> Result<bool>;
    fn clear_call_logs(&self) -> Result<()>;

    fn stage_history_notification(
        &self,
        key: &StagedHistoryKey,
        meta: &StagedHistoryMeta,
        notification: &[u8],
        created_at: i64,
    ) -> Result<()> {
        let _ = (key, meta, notification, created_at);
        Ok(())
    }
    fn stage_history_chunk(
        &self,
        key: &StagedHistoryKey,
        meta: &StagedHistoryMeta,
        compressed: &[u8],
        created_at: i64,
    ) -> Result<()> {
        let _ = (key, meta, compressed, created_at);
        Ok(())
    }
    fn mark_staged_history_ingested_by_hash(&self, compressed_hash: &str) -> Result<usize> {
        let _ = compressed_hash;
        Ok(0)
    }
    fn mark_staged_history_ingested_by_key(&self, key: &StagedHistoryKey) -> Result<bool> {
        let _ = key;
        Ok(false)
    }
    fn list_pending_staged_history_chunks(&self) -> Result<Vec<StagedHistoryChunk>> {
        Ok(Vec::new())
    }
    fn list_pending_staged_history_notifications(
        &self,
        created_before: i64,
    ) -> Result<Vec<StagedHistoryNotification>> {
        let _ = created_before;
        Ok(Vec::new())
    }

    fn set_clock_offset_secs(&self, offset: i64) {
        let _ = offset;
    }
    fn effective_now(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs() as i64)
    }

    fn clear_account_data(&self) -> Result<()>;
    fn clear_account_data_keeping_session(&self) -> Result<()> {
        self.clear_account_data()
    }
}
