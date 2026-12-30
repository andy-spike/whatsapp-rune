use crate::domain::{ChatId, Mention, MessageId};
use crate::storage::Result;

pub trait ChatStoreExtras: Send + Sync {
    fn delete_expired_community_comments(&self, now: i64) -> Result<Vec<(ChatId, MessageId)>> {
        let _ = now;
        Ok(Vec::new())
    }

    fn has_deleted_message_tombstone(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        let _ = (chat, id);
        Ok(false)
    }

    fn has_expired_message_tombstone(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        let _ = (chat, id);
        Ok(false)
    }

    fn set_message_ephemeral_expiration(
        &self,
        chat: &ChatId,
        id: &MessageId,
        expiration: u32,
    ) -> Result<bool> {
        let _ = (chat, id, expiration);
        Ok(false)
    }

    fn update_body_and_mentions_at(
        &self,
        chat: &ChatId,
        id: &MessageId,
        new_body: &str,
        mentions: &[Mention],
        edited_at: i64,
    ) -> Result<bool> {
        let _ = (chat, id, new_body, mentions, edited_at);
        Ok(false)
    }

    fn scrub_view_once_media_collecting_quotes(
        &self,
        chat: &ChatId,
        id: &MessageId,
    ) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
        let _ = (chat, id);
        Ok((false, Vec::new()))
    }

    fn mark_view_once_opened_collecting_quotes(
        &self,
        chat: &ChatId,
        id: &MessageId,
    ) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
        let _ = (chat, id);
        Ok((false, Vec::new()))
    }

    fn delete_message_collecting_quotes(
        &self,
        chat: &ChatId,
        id: &MessageId,
    ) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
        let _ = (chat, id);
        Ok((false, Vec::new()))
    }

    fn clear_messages_before_collecting_quotes(
        &self,
        chat: &ChatId,
        up_to_ts: i64,
        delete_starred: bool,
    ) -> Result<(usize, Vec<(ChatId, MessageId)>)> {
        let _ = (chat, up_to_ts, delete_starred);
        Ok((0, Vec::new()))
    }

    fn delete_chat_collecting_quotes(
        &self,
        chat: &ChatId,
    ) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
        let _ = chat;
        Ok((false, Vec::new()))
    }

    fn strip_raw_message_quote(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        let _ = (chat, id);
        Ok(false)
    }
}
