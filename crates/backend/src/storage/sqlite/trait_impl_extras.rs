use crate::domain::{ChatId, Mention, MessageId};
use crate::storage::{ChatStoreExtras, Result};

use super::SqliteChatStore;

impl ChatStoreExtras for SqliteChatStore {
    fn delete_expired_community_comments(&self, now: i64) -> Result<Vec<(ChatId, MessageId)>> {
        super::community_comments::delete_expired_community_comments(self, now)
    }

    fn has_deleted_message_tombstone(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        super::messages::wipe_cutoffs::is_message_deleted_tombstone(self, chat, id)
    }

    fn has_expired_message_tombstone(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        super::expiry::has_expired_message_tombstone(self, chat, id)
    }

    fn set_message_ephemeral_expiration(
        &self,
        chat: &ChatId,
        id: &MessageId,
        expiration: u32,
    ) -> Result<bool> {
        super::messages::set_message_ephemeral_expiration(self, chat, id, expiration)
    }

    fn update_body_and_mentions_at(
        &self,
        chat: &ChatId,
        id: &MessageId,
        new_body: &str,
        mentions: &[Mention],
        edited_at: i64,
    ) -> Result<bool> {
        super::messages::update_body_and_mentions_at(self, chat, id, new_body, mentions, edited_at)
    }

    fn scrub_view_once_media_collecting_quotes(
        &self,
        chat: &ChatId,
        id: &MessageId,
    ) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
        super::message_state::scrub_view_once_media_collecting_quotes(self, chat, id)
    }

    fn mark_view_once_opened_collecting_quotes(
        &self,
        chat: &ChatId,
        id: &MessageId,
    ) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
        super::message_state::mark_view_once_opened_collecting_quotes(self, chat, id)
    }
}
