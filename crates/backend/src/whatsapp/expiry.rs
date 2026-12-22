use crate::domain::{MessageItem, MessageKind};

pub fn expiry_deadline(message: &MessageItem) -> Option<i64> {
    if message.kept {
        return None;
    }
    if matches!(message.kind, MessageKind::System(_) | MessageKind::Call { .. }) {
        return None;
    }
    let start = if message.ephemeral_start > 0 {
        message.ephemeral_start
    } else {
        message.timestamp
    };
    if message.ephemeral_expiration == 0 || start <= 0 {
        return None;
    }
    Some(start.saturating_add(i64::from(message.ephemeral_expiration)))
}

pub fn is_expired_at(message: &MessageItem, now: i64) -> bool {
    expiry_deadline(message).is_some_and(|deadline| now >= deadline)
}

