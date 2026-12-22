use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::domain::{
    AppSettings, CallRecord, ChatDraft, ChatFilter, ChatId, ChatLabel, ChatPin, ChatNotify,
    ChatSummary, ChatTheme, ChatThemeEntry, ContactInfo, DraftEntry, GroupInfo, MediaStatus,
    MessageCursor, MessageId, MessageItem, MessageKind, MessageReceiptEntry, QuickReply,
    Reaction, ReceiptState, ScheduledMessageItem, ScheduledState, SearchHit, SearchMediaFilter,
    StatusItem, StatusViewerEntry, UserId,
};
use crate::storage::{
    ChatStore, ExpiredMessage, HistoryExistingUpdate, MediaShaSibling, PendingDeleteFile,
    PendingFileDelete, PendingMutation, Result, StagedHistoryChunk, StagedHistoryKey,
    StagedHistoryMeta, StagedHistoryNotification,
};

use super::SqliteChatStore;

impl ChatStore for SqliteChatStore {
    fn upsert_chat(&self, chat: &ChatSummary) -> Result<()> {
        super::chats::upsert_chat(self, chat)
    }
    fn upsert_messages_with_raw(
        &self,
        messages: &[MessageItem],
        raw: &[(MessageId, Vec<u8>)],
    ) -> Result<()> {
        super::messages::upsert_messages_with_raw(self, messages, raw)
    }
    fn save_message_with_chat(
        &self,
        message: &MessageItem,
        raw: Option<&[u8]>,
        chat: &ChatSummary,
    ) -> Result<()> {
        super::messages::save_message_with_chat(self, message, raw, chat)
    }
    fn list_chats(&self, filter: ChatFilter) -> Result<Vec<ChatSummary>> {
        super::chats::list_chats(self, filter)
    }
    fn get_chat(&self, chat: &ChatId) -> Result<Option<ChatSummary>> {
        super::chats::get_chat(self, chat)
    }
    fn delete_chat(&self, chat: &ChatId) -> Result<bool> {
        super::chats::delete_chat(self, chat)
    }
    fn merge_chat_atomic(
        &self,
        from: &ChatId,
        into: &ChatId,
    ) -> Result<Option<(ChatSummary, bool)>> {
        super::chat_merge::merge_chat_atomic(self, from, into)
    }
    fn clear_messages_before(
        &self,
        chat: &ChatId,
        up_to_ts: i64,
        delete_starred: bool,
    ) -> Result<usize> {
        super::chats::clear_messages_before(self, chat, up_to_ts, delete_starred)
    }
    fn set_pinned(&self, chat: &ChatId, pinned: bool) -> Result<bool> {
        super::chats::set_pinned(self, chat, pinned)
    }
    fn set_muted_until(&self, chat: &ChatId, until: Option<i64>) -> Result<bool> {
        super::chats::set_muted_until(self, chat, until)
    }
    fn set_archived(&self, chat: &ChatId, archived: bool) -> Result<bool> {
        super::chats::set_archived(self, chat, archived)
    }
    fn set_chat_favorite(&self, chat: &ChatId, favorite: bool) -> Result<bool> {
        super::labels::set_chat_favorite(self, chat, favorite)
    }
    fn replace_favorite_chats(&self, chats: &[ChatId]) -> Result<()> {
        super::labels::replace_favorite_chats(self, chats)
    }
    fn set_chat_locked(&self, chat: &ChatId, locked: bool) -> Result<bool> {
        super::labels::set_chat_locked(self, chat, locked)
    }
    fn list_labels(&self) -> Result<Vec<ChatLabel>> {
        super::labels::list_labels(self)
    }
    fn upsert_label(&self, label: &ChatLabel) -> Result<()> {
        super::labels::upsert_label(self, label)
    }
    fn delete_label(&self, label_id: &str) -> Result<()> {
        super::labels::delete_label(self, label_id)
    }
    fn set_chat_label(&self, chat: &ChatId, label_id: &str, labeled: bool) -> Result<()> {
        super::labels::set_chat_label(self, chat, label_id, labeled)
    }
    fn set_message_label(
        &self,
        chat: &ChatId,
        id: &MessageId,
        label_id: &str,
        labeled: bool,
    ) -> Result<bool> {
        super::labels::set_message_label(self, chat, id, label_id, labeled)
    }
    fn replace_labels_snapshot(
        &self,
        labels: &[ChatLabel],
        memberships: &[(ChatId, String)],
    ) -> Result<()> {
        super::labels::replace_labels_snapshot(self, labels, memberships)
    }
    fn list_quick_replies(&self) -> Result<Vec<QuickReply>> {
        super::quick_replies::list_quick_replies(self)
    }
    fn upsert_quick_reply(&self, reply: &QuickReply) -> Result<()> {
        super::quick_replies::upsert_quick_reply(self, reply)
    }
    fn delete_quick_reply(&self, id: &str) -> Result<()> {
        super::quick_replies::delete_quick_reply(self, id)
    }
    fn set_unread_count(&self, chat: &ChatId, count: u32) -> Result<bool> {
        super::chats::set_unread_count(self, chat, count)
    }
    fn set_chat_ephemeral(&self, chat: &ChatId, secs: u32) -> Result<bool> {
        super::chats::set_chat_ephemeral(self, chat, secs)
    }
    fn save_scheduled_message(&self, item: &ScheduledMessageItem) -> Result<()> {
        super::scheduled::save_scheduled_message(self, item)
    }
    fn delete_scheduled_message(&self, id: &MessageId) -> Result<bool> {
        super::scheduled::delete_scheduled_message(self, id)
    }
    fn update_scheduled_state(&self, id: &MessageId, state: ScheduledState) -> Result<bool> {
        super::scheduled::update_scheduled_state(self, id, state)
    }
    fn mark_publishing_scheduled_unconfirmed(&self) -> Result<usize> {
        super::scheduled::mark_publishing_unconfirmed(self)
    }
    fn delete_scheduled_by_reveal(&self, reveal_key_id: &str) -> Result<bool> {
        super::scheduled::delete_scheduled_by_reveal(self, reveal_key_id)
    }
    fn get_scheduled_message(&self, id: &MessageId) -> Result<Option<ScheduledMessageItem>> {
        super::scheduled::get_scheduled_message(self, id)
    }
    fn list_scheduled_messages(
        &self,
        chat: Option<&ChatId>,
    ) -> Result<Vec<ScheduledMessageItem>> {
        super::scheduled::list_scheduled_messages(self, chat)
    }
    fn set_chat_theme(&self, chat: &ChatId, theme: &ChatTheme) -> Result<bool> {
        super::chat_themes::set_chat_theme(self, chat, theme)
    }
    fn clear_chat_theme(&self, chat: &ChatId, timestamp_ms: i64) -> Result<bool> {
        super::chat_themes::clear_chat_theme(self, chat, timestamp_ms)
    }
    fn get_chat_theme(&self, chat: &ChatId) -> Result<Option<ChatTheme>> {
        super::chat_themes::get_chat_theme(self, chat)
    }
    fn list_chat_themes(&self) -> Result<Vec<ChatThemeEntry>> {
        super::chat_themes::list_chat_themes(self)
    }
    fn save_draft(&self, chat: &ChatId, draft: &ChatDraft) -> Result<()> {
        super::drafts::save_draft(self, chat, draft)
    }
    fn delete_draft(&self, chat: &ChatId) -> Result<bool> {
        super::drafts::delete_draft(self, chat)
    }
    fn get_draft(&self, chat: &ChatId) -> Result<Option<ChatDraft>> {
        super::drafts::get_draft(self, chat)
    }
    fn list_drafts(&self) -> Result<Vec<DraftEntry>> {
        super::drafts::list_drafts(self)
    }
    fn set_chat_pinned_message(
        &self,
        chat: &ChatId,
        id: Option<&MessageId>,
        until: Option<i64>,
    ) -> Result<bool> {
        super::chats::set_chat_pinned_message(self, chat, id, until)
    }
    fn set_chat_pinned_messages(&self, chat: &ChatId, pins: &[ChatPin]) -> Result<bool> {
        super::chats::set_chat_pinned_messages(self, chat, pins)
    }
    fn set_chat_notify_for(&self, chat: &ChatId, notify_for: ChatNotify) -> Result<bool> {
        super::chats::set_chat_notify_for(self, chat, notify_for)
    }
    fn upsert_message(&self, message: &MessageItem) -> Result<()> {
        super::messages::upsert_message(self, message)
    }
    fn replace_message(&self, message: &MessageItem) -> Result<()> {
        super::messages::replace_message(self, message)
    }
    fn upsert_messages(&self, messages: &[MessageItem]) -> Result<()> {
        super::messages::upsert_messages(self, messages)
    }
    fn list_messages(
        &self,
        chat: &ChatId,
        before: Option<&MessageCursor>,
        limit: usize,
    ) -> Result<Vec<MessageItem>> {
        super::messages::list_messages(self, chat, before, limit)
    }
    fn list_messages_around(
        &self,
        chat: &ChatId,
        id: &MessageId,
        limit: usize,
    ) -> Result<Vec<MessageItem>> {
        super::messages::list_messages_around(self, chat, id, limit)
    }
    fn get_message(&self, chat: &ChatId, id: &MessageId) -> Result<Option<MessageItem>> {
        super::messages::get_message(self, chat, id)
    }
    fn has_nearby_call_message(
        &self,
        chat_id: &ChatId,
        timestamp: i64,
        is_video: bool,
        outgoing: bool,
    ) -> Result<bool> {
        super::calls::has_nearby_call_message(self, chat_id, timestamp, is_video, outgoing)
    }
    fn get_messages_by_ids(
        &self,
        chat: &ChatId,
        ids: &[MessageId],
    ) -> Result<HashMap<MessageId, MessageItem>> {
        super::messages::get_messages_by_ids(self, chat, ids)
    }
    fn commit_history_conversation(
        &self,
        chat: &ChatId,
        existing_updates: &[HistoryExistingUpdate],
        messages: &[MessageItem],
        raw: &[(MessageId, Vec<u8>)],
        wire_senders: &[(MessageId, String)],
    ) -> Result<Vec<MessageId>> {
        super::messages::commit_history_conversation(
            self,
            chat,
            existing_updates,
            messages,
            raw,
            wire_senders,
        )
    }
    fn delete_message(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        super::messages::delete_message(self, chat, id)
    }
    fn mark_deleted(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        super::messages::mark_deleted(self, chat, id)
    }
    fn update_body(&self, chat: &ChatId, id: &MessageId, body: &str) -> Result<bool> {
        super::messages::update_body(self, chat, id, body)
    }
    fn update_message_kind(
        &self,
        chat: &ChatId,
        id: &MessageId,
        kind: &MessageKind,
    ) -> Result<bool> {
        super::messages::update_message_kind(self, chat, id, kind)
    }
    fn set_message_timestamp(&self, chat: &ChatId, id: &MessageId, timestamp: i64) -> Result<bool> {
        super::messages::set_message_timestamp(self, chat, id, timestamp)
    }
    fn update_receipt(&self, chat: &ChatId, id: &MessageId, receipt: ReceiptState) -> Result<bool> {
        super::receipts::update_receipt(self, chat, id, receipt)
    }
    fn record_message_receipt(
        &self,
        chat: &ChatId,
        id: &MessageId,
        user: &UserId,
        receipt: ReceiptState,
        played: bool,
        at: i64,
    ) -> Result<bool> {
        super::receipts::record_message_receipt(self, chat, id, user, receipt, played, at)
    }
    fn list_message_receipts(
        &self,
        chat: &ChatId,
        id: &MessageId,
    ) -> Result<Vec<MessageReceiptEntry>> {
        super::receipts::list_message_receipts(self, chat, id)
    }
    fn set_receipt_failed(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        super::receipts::set_receipt_failed(self, chat, id)
    }
    fn mark_incoming_read(&self, chat: &ChatId) -> Result<usize> {
        super::receipts::mark_incoming_read(self, chat)
    }
    fn mark_incoming_read_up_to(&self, chat: &ChatId, up_to_ts: i64) -> Result<usize> {
        super::receipts::mark_incoming_read_up_to(self, chat, up_to_ts)
    }
    fn count_unread_incoming_after(&self, chat: &ChatId, after_ts: i64) -> Result<u32> {
        super::receipts::count_unread_incoming_after(self, chat, after_ts)
    }
    fn fail_all_pending_outgoing(&self) -> Result<usize> {
        super::receipts::fail_all_pending_outgoing(self)
    }
    fn save_pending_mutation(&self, mutation: &PendingMutation) -> Result<()> {
        super::mutations::save_pending_mutation(self, mutation)
    }
    fn take_pending_mutations(
        &self,
        chat: &ChatId,
        target: &MessageId,
    ) -> Result<Vec<PendingMutation>> {
        super::mutations::take_pending_mutations(self, chat, target)
    }
    fn prune_pending_mutations_before(&self, cutoff_ts: i64) -> Result<usize> {
        super::mutations::prune_pending_mutations_before(self, cutoff_ts)
    }
    fn set_reaction(&self, chat: &ChatId, id: &MessageId, reaction: &Reaction) -> Result<bool> {
        super::message_state::set_reaction(self, chat, id, reaction)
    }
    fn set_starred(&self, chat: &ChatId, id: &MessageId, starred: bool) -> Result<bool> {
        super::message_state::set_starred(self, chat, id, starred)
    }
    fn set_message_kept(&self, chat: &ChatId, id: &MessageId, kept: bool) -> Result<bool> {
        super::message_state::set_message_kept(self, chat, id, kept)
    }
    fn mark_view_once_opened(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        super::message_state::mark_view_once_opened(self, chat, id)
    }
    fn set_raw_message(&self, chat: &ChatId, id: &MessageId, raw: &[u8]) -> Result<bool> {
        super::message_state::set_raw_message(self, chat, id, raw)
    }
    fn get_raw_message(&self, chat: &ChatId, id: &MessageId) -> Result<Option<Vec<u8>>> {
        super::message_state::get_raw_message(self, chat, id)
    }
    fn set_message_secret(&self, chat: &ChatId, id: &MessageId, secret: &[u8]) -> Result<bool> {
        super::message_state::set_message_secret(self, chat, id, secret)
    }
    fn get_message_secret(&self, chat: &ChatId, id: &MessageId) -> Result<Option<Vec<u8>>> {
        super::message_state::get_message_secret(self, chat, id)
    }
    fn upsert_lid_pn(&self, lid: &str, pn: &str) -> Result<()> {
        super::message_state::upsert_lid_pn(self, lid, pn)
    }
    fn upsert_lid_pn_batch(&self, pairs: &[(String, String)]) -> Result<()> {
        super::message_state::upsert_lid_pn_batch(self, pairs)
    }
    fn load_lid_pn_map(&self) -> Result<Vec<(String, String)>> {
        super::message_state::load_lid_pn_map(self)
    }
    fn set_wire_sender(&self, chat: &ChatId, id: &MessageId, sender: &str) -> Result<bool> {
        super::message_state::set_wire_sender(self, chat, id, sender)
    }
    fn get_wire_sender(&self, chat: &ChatId, id: &MessageId) -> Result<Option<String>> {
        super::message_state::get_wire_sender(self, chat, id)
    }
    fn search_messages(
        &self,
        query: &str,
        chat: Option<&ChatId>,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        super::search::search_messages(self, query, chat, limit)
    }
    fn search_messages_filtered(
        &self,
        query: &str,
        chat: Option<&ChatId>,
        filter: Option<SearchMediaFilter>,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        super::search::search_messages_filtered(self, query, chat, filter, limit)
    }
    fn list_starred_messages(
        &self,
        chat: Option<&ChatId>,
        limit: usize,
    ) -> Result<Vec<MessageItem>> {
        super::search::list_starred_messages(self, chat, limit)
    }
    fn list_labeled_messages(&self, label_id: &str, limit: usize) -> Result<Vec<MessageItem>> {
        super::search::list_labeled_messages(self, label_id, limit)
    }
    fn upsert_contact(&self, contact: &ContactInfo) -> Result<()> {
        super::contacts::upsert_contact(self, contact)
    }
    fn upsert_contacts_batch(&self, contacts: &[ContactInfo]) -> Result<()> {
        super::contacts::upsert_contacts_batch(self, contacts)
    }
    fn get_contact(&self, id: &UserId) -> Result<Option<ContactInfo>> {
        super::contacts::get_contact(self, id)
    }
    fn list_contacts(&self) -> Result<Vec<ContactInfo>> {
        super::contacts::list_contacts(self)
    }
    fn upsert_group(&self, group: &GroupInfo) -> Result<()> {
        super::contacts::upsert_group(self, group)
    }
    fn get_group(&self, id: &ChatId) -> Result<Option<GroupInfo>> {
        super::contacts::get_group(self, id)
    }
    fn list_common_groups(&self, user: &UserId) -> Result<Vec<GroupInfo>> {
        super::contacts::list_common_groups(self, user)
    }
    fn list_chat_gallery(&self, chat: &ChatId, limit: usize) -> Result<Vec<MessageItem>> {
        super::message_state::list_chat_gallery(self, chat, limit)
    }
    fn list_global_media(
        &self,
        filter: crate::domain::MediaViewFilter,
        sort: crate::domain::MediaViewSort,
        before: Option<&crate::domain::MediaViewCursor>,
        limit: usize,
    ) -> Result<crate::domain::MediaViewPage> {
        super::media_view::list_global_media(self, filter, sort, before, limit)
    }
    fn stream_export_messages(
        &self,
        chat: &ChatId,
        now: i64,
        visitor: &mut dyn FnMut(MessageItem) -> Result<bool>,
    ) -> Result<()> {
        super::export::stream_export_messages(self, chat, now, visitor)
    }
    fn count_export_messages(&self, chat: &ChatId, now: i64) -> Result<u64> {
        super::export::count_export_messages(self, chat, now)
    }
    fn count_export_excluded(&self, chat: &ChatId) -> Result<u64> {
        super::export::count_export_excluded(self, chat)
    }
    fn media_references(
        &self,
        chat: Option<&ChatId>,
        now: i64,
    ) -> Result<Vec<crate::domain::MediaReference>> {
        super::storage::media_references(self, chat, now)
    }
    fn clear_media_for_paths(
        &self,
        chat: &ChatId,
        paths: &[PathBuf],
        now: i64,
    ) -> Result<crate::domain::ClearedMedia> {
        super::storage::clear_media_for_paths(self, chat, paths, now)
    }
    fn find_message_on_or_after(&self, chat: &ChatId, timestamp: i64) -> Result<Option<MessageId>> {
        super::message_state::find_message_on_or_after(self, chat, timestamp)
    }
    fn upsert_status(&self, item: &StatusItem, raw_proto: Option<&[u8]>) -> Result<()> {
        super::status::upsert_status(self, item, raw_proto)
    }
    fn delete_status(&self, id: &MessageId) -> Result<bool> {
        super::status::delete_status(self, id)
    }
    fn list_active_statuses(&self, since_ts: i64) -> Result<Vec<StatusItem>> {
        super::status::list_active_statuses(self, since_ts)
    }
    fn get_status(&self, id: &MessageId) -> Result<Option<StatusItem>> {
        super::status::get_status(self, id)
    }
    fn list_archived_own_statuses(&self, before_ts: i64) -> Result<Vec<StatusItem>> {
        super::status::list_archived_own_statuses(self, before_ts)
    }
    fn delete_archived_own_statuses(&self, before_ts: i64) -> Result<usize> {
        super::status::delete_archived_own_statuses(self, before_ts)
    }
    fn mark_status_viewed(&self, id: &MessageId) -> Result<bool> {
        super::status::mark_status_viewed(self, id)
    }
    fn record_status_viewer(
        &self,
        status_id: &MessageId,
        viewer: &UserId,
        at: i64,
    ) -> Result<bool> {
        super::status::record_status_viewer(self, status_id, viewer, at)
    }
    fn set_status_reaction(
        &self,
        status_id: &MessageId,
        viewer: &UserId,
        emoji: &str,
        at: i64,
    ) -> Result<bool> {
        super::status::set_status_reaction(self, status_id, viewer, emoji, at)
    }
    fn list_status_viewers(&self, status_id: &MessageId) -> Result<Vec<StatusViewerEntry>> {
        super::status::list_status_viewers(self, status_id)
    }
    fn set_status_muted(&self, user: &UserId, muted: bool) -> Result<()> {
        super::status::set_status_muted(self, user, muted)
    }
    fn list_muted_status_users(&self) -> Result<Vec<UserId>> {
        super::status::list_muted_status_users(self)
    }
    fn get_status_raw_proto(&self, id: &MessageId) -> Result<Option<Vec<u8>>> {
        super::status::get_status_raw_proto(self, id)
    }
    fn update_status_media(
        &self,
        id: &MessageId,
        status: MediaStatus,
        local_path: Option<&Path>,
    ) -> Result<bool> {
        super::status::update_status_media(self, id, status, local_path)
    }
    fn update_media(
        &self,
        chat: &ChatId,
        id: &MessageId,
        status: &MediaStatus,
        local_path: Option<&Path>,
        thumbnail_path: Option<&Path>,
    ) -> Result<bool> {
        super::media::update_media(self, chat, id, status, local_path, thumbnail_path)
    }
    fn set_media_sha256(&self, chat: &ChatId, id: &MessageId, sha256: &[u8]) -> Result<bool> {
        super::media::set_media_sha256(self, chat, id, sha256)
    }
    fn set_media_sha256_batch(&self, entries: &[(ChatId, MessageId, Vec<u8>)]) -> Result<usize> {
        super::media::set_media_sha256_batch(self, entries)
    }
    fn find_media_by_sha256(
        &self,
        sha256: &[u8],
        exclude_chat: &ChatId,
        exclude_id: &MessageId,
        limit: usize,
    ) -> Result<Vec<MediaShaSibling>> {
        super::media::find_media_by_sha256(self, sha256, exclude_chat, exclude_id, limit)
    }
    fn list_unindexed_media_raw(&self, limit: usize) -> Result<Vec<(ChatId, MessageId, Vec<u8>)>> {
        super::media::list_unindexed_media_raw(self, limit)
    }
    fn list_unindexed_media_raw_after(
        &self,
        after_row_id: i64,
        limit: usize,
    ) -> Result<Vec<crate::storage::UnindexedMediaRawRow>> {
        super::media::list_unindexed_media_raw_after(self, after_row_id, limit)
    }
    fn clear_media_path(&self, path: &Path) -> Result<usize> {
        super::media::clear_media_path(self, path)
    }
    fn irreplaceable_media_paths(&self) -> Result<Vec<PathBuf>> {
        super::media::irreplaceable_media_paths(self)
    }
    fn expired_messages(&self, now: i64, limit: usize) -> Result<Vec<ExpiredMessage>> {
        super::expiry::expired_messages(self, now, limit)
    }
    fn next_expiration(&self, now: i64) -> Result<Option<i64>> {
        super::expiry::next_expiration(self, now)
    }
    fn media_path_referenced(
        &self,
        chat: &ChatId,
        id: &MessageId,
        path: &Path,
    ) -> Result<bool> {
        super::expiry::media_path_referenced(self, chat, id, path)
    }
    fn max_message_timestamp(&self) -> Result<i64> {
        super::expiry::max_message_timestamp(self)
    }
    fn is_message_expired(&self, chat: &ChatId, id: &MessageId, now: i64) -> Result<bool> {
        super::expiry::is_message_expired(self, chat, id, now)
    }
    fn expired_chat_ids(&self, now: i64) -> Result<Vec<ChatId>> {
        super::expiry::expired_chat_ids(self, now)
    }
    fn delete_expired_message(
        &self,
        chat: &ChatId,
        id: &MessageId,
        files: &[PendingDeleteFile],
        now: i64,
    ) -> Result<bool> {
        super::pending_files::delete_expired_message(self, chat, id, files, now)
    }
    fn pending_file_deletes(&self) -> Result<Vec<PendingFileDelete>> {
        super::pending_files::pending_file_deletes(self)
    }
    fn remove_pending_file_delete(&self, path: &Path) -> Result<bool> {
        super::pending_files::remove_pending_file_delete(self, path)
    }
    fn media_path_referenced_any(&self, path: &Path) -> Result<bool> {
        super::expiry::path_referenced_any(self, path)
    }
    fn load_settings(&self) -> Result<AppSettings> {
        super::settings::load_settings(self)
    }
    fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        super::settings::save_settings(self, settings)
    }
    fn upsert_call_log(&self, record: &CallRecord) -> Result<()> {
        super::calls::upsert_call_log(self, record)
    }
    fn list_call_logs(&self, limit: usize) -> Result<Vec<CallRecord>> {
        super::calls::list_call_logs(self, limit)
    }
    fn get_call_log(&self, call_id: &str) -> Result<Option<CallRecord>> {
        super::calls::get_call_log(self, call_id)
    }
    fn expire_stale_ongoing_calls(&self, older_than_ts: i64) -> Result<usize> {
        super::calls::expire_stale_ongoing_calls(self, older_than_ts)
    }
    fn delete_call_log(&self, call_id: &str) -> Result<bool> {
        super::calls::delete_call_log(self, call_id)
    }
    fn clear_call_logs(&self) -> Result<()> {
        super::calls::clear_call_logs(self)
    }
    fn stage_history_notification(
        &self,
        key: &StagedHistoryKey,
        meta: &StagedHistoryMeta,
        notification: &[u8],
        created_at: i64,
    ) -> Result<()> {
        super::history_staging::stage_history_notification(
            self,
            key,
            meta,
            notification,
            created_at,
        )
    }
    fn stage_history_chunk(
        &self,
        key: &StagedHistoryKey,
        meta: &StagedHistoryMeta,
        compressed: &[u8],
        created_at: i64,
    ) -> Result<()> {
        super::history_staging::stage_history_chunk(self, key, meta, compressed, created_at)
    }
    fn mark_staged_history_ingested_by_hash(&self, compressed_hash: &str) -> Result<usize> {
        super::history_staging::mark_staged_history_ingested_by_hash(self, compressed_hash)
    }
    fn mark_staged_history_ingested_by_key(&self, key: &StagedHistoryKey) -> Result<bool> {
        super::history_staging::mark_staged_history_ingested_by_key(self, key)
    }
    fn list_pending_staged_history_chunks(&self) -> Result<Vec<StagedHistoryChunk>> {
        super::history_staging::list_pending_staged_history_chunks(self)
    }
    fn list_pending_staged_history_notifications(
        &self,
        created_before: i64,
    ) -> Result<Vec<StagedHistoryNotification>> {
        super::history_staging::list_pending_staged_history_notifications(self, created_before)
    }
    fn clear_account_data(&self) -> Result<()> {
        super::store::clear_account_data(self)
    }
}
