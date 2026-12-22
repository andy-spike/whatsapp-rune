use super::*;
use crate::domain::QuickReply;

static QUICK_REPLY_ID_COUNTER: AtomicU64 = AtomicU64::new(0);

fn new_quick_reply_id(existing: &[QuickReply]) -> String {
    let base = now().saturating_mul(1000) as u64;
    loop {
        let candidate = base.saturating_add(QUICK_REPLY_ID_COUNTER.fetch_add(1, Ordering::Relaxed));
        let id = candidate.to_string();
        if !existing.iter().any(|reply| reply.id == id) {
            return id;
        }
    }
}

fn normalize_shortcut(raw: &str) -> String {
    raw.trim().trim_start_matches('/').trim().to_owned()
}

pub async fn save_quick_reply(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    id: Option<String>,
    shortcut: String,
    message: String,
) {
    let shortcut = normalize_shortcut(&shortcut);
    let message = message.trim().to_owned();
    if shortcut.is_empty() {
        core.error(None, "Enter a shortcut for the quick reply");
        return;
    }
    if shortcut.chars().any(char::is_whitespace) {
        core.error(None, "Quick reply shortcuts can't contain spaces");
        return;
    }
    if message.is_empty() {
        core.error(None, "Enter a message for the quick reply");
        return;
    }
    let replies = core.quick_replies();
    let existing = id
        .as_ref()
        .and_then(|wanted| replies.iter().find(|reply| &reply.id == wanted))
        .cloned();
    if replies.iter().any(|reply| {
        reply.shortcut.eq_ignore_ascii_case(&shortcut)
            && existing
                .as_ref()
                .is_none_or(|current| current.id != reply.id)
    }) {
        core.error(None, "That shortcut is already in use");
        return;
    }
    let Some(client) = client else {
        core.error(
            None,
            errors::friendly_action_error(
                "Couldn't save the quick reply. Try again.",
                NOT_CONNECTED,
            ),
        );
        return;
    };
    let (id, created) = match (id, existing) {
        (Some(id), existing) => (id, existing.is_none()),
        (None, _) => (new_quick_reply_id(&replies), true),
    };
    let previous = replies.iter().find(|reply| reply.id == id).cloned();
    let keywords = previous
        .as_ref()
        .map(|reply| reply.keywords.clone())
        .unwrap_or_default();
    let count = previous.as_ref().map(|reply| reply.count).unwrap_or(0);
    match client
        .quick_replies()
        .set_quick_reply(&id, &shortcut, &message, keywords.clone(), count)
        .await
    {
        Ok(()) => {
            let reply = QuickReply {
                id,
                shortcut,
                message,
                keywords,
                count,
            };
            if core
                .checked(core.store.upsert_quick_reply(&reply))
                .is_some()
            {
                core.emit_quick_replies();
                core.emit(BackendEvent::Toast {
                    message: if created {
                        "Quick reply saved".to_owned()
                    } else {
                        "Quick reply updated".to_owned()
                    },
                    is_error: false,
                });
            }
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not save quick reply");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't save the quick reply. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn delete_quick_reply(core: Arc<Core>, client: Option<Arc<Client>>, id: String) {
    if id.trim().is_empty() {
        return;
    }
    let Some(client) = client else {
        core.error(
            None,
            errors::friendly_action_error(
                "Couldn't delete the quick reply. Try again.",
                NOT_CONNECTED,
            ),
        );
        return;
    };
    match client.quick_replies().delete_quick_reply(&id).await {
        Ok(()) => {
            if core.checked(core.store.delete_quick_reply(&id)).is_some() {
                core.emit_quick_replies();
                core.emit(BackendEvent::Toast {
                    message: "Quick reply deleted".to_owned(),
                    is_error: false,
                });
            }
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not delete quick reply");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't delete the quick reply. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}
