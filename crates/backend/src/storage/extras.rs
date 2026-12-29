use crate::domain::{ChatId, MessageId};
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
}
