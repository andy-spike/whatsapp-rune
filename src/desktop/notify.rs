//! Desktop notifications over `rune-notify`.
//!
//! On Linux `rune-notify` leaves out reply text boxes and has no app badge, so
//! [`NotificationAction::QuickReply`] never fires there and [`DesktopNotifier::set_badge`]
//! returns false. Show unread counts with the tray instead.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, Once};

use rune_notify::{Click, Identity, Notification};

use super::APP_ID;
use crate::domain::{AppSettings, ChatId, NotificationPayload};

/// Older notifications of one chat are withdrawn beyond this many.
const MAX_PER_CHAT: usize = 8;
const CHAT_KEY: &str = "chat";
const REPLY_ID: &str = "reply";

/// `QuickReply` holds message text: do not log with `{:?}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationAction {
    FocusChat(ChatId),
    QuickReply { chat: ChatId, text: String },
}

pub struct DesktopNotifier {
    posted: Mutex<HashMap<ChatId, Vec<String>>>,
    activation_token: Arc<Mutex<Option<String>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn action_for(click: &Click) -> Option<NotificationAction> {
    let chat = ChatId::new(click.get(CHAT_KEY)?);
    Some(match click.input(REPLY_ID).map(str::trim) {
        Some(text) if !text.is_empty() => NotificationAction::QuickReply {
            chat,
            text: text.to_owned(),
        },
        _ => NotificationAction::FocusChat(chat),
    })
}

impl DesktopNotifier {
    /// Call once at startup. Clicks arrive on the returned channel after `wake` is invoked.
    pub fn register(wake: Option<rune::Waker>) -> (Self, Receiver<NotificationAction>) {
        static IDENTITY: Once = Once::new();
        IDENTITY.call_once(|| {
            // Best effort: without an identity notifications still post under the binary name.
            let _ = rune_notify::register(&Identity::new(APP_ID, "WhatsApp"));
        });

        let (tx, rx) = mpsc::channel();
        let activation_token = Arc::new(Mutex::new(None));
        let token = activation_token.clone();
        rune_notify::on_click(move |click| {
            let Some(action) = action_for(&click) else {
                return;
            };
            *lock(&token) = click.activation_token().map(str::to_owned);
            if tx.send(action).is_ok()
                && let Some(wake) = &wake
            {
                wake();
            }
        });
        // The first D-Bus connect can take seconds: do it off-thread, before the first post.
        rune_notify::permission(|_| {});

        let notifier = Self {
            posted: Mutex::default(),
            activation_token,
        };
        (notifier, rx)
    }

    /// The XDG activation token of the last click. Wayland needs it to focus the window:
    /// pass it to `rune::AppHandle::activate`.
    pub fn take_activation_token(&self) -> Option<String> {
        lock(&self.activation_token).take()
    }

    pub fn should_notify(
        payload: &NotificationPayload,
        active_chat: Option<&ChatId>,
        window_focused: bool,
        settings: &AppSettings,
    ) -> bool {
        settings.notifications_enabled && !(window_focused && active_chat == Some(&payload.chat_id))
    }

    /// False when suppressed or there is no notification server.
    pub fn post(
        &self,
        payload: &NotificationPayload,
        active_chat: Option<&ChatId>,
        window_focused: bool,
        settings: &AppSettings,
    ) -> bool {
        if !Self::should_notify(payload, active_chat, window_focused, settings) {
            return false;
        }
        // Message ids are only unique within a chat.
        let id = format!("{}/{}", payload.chat_id, payload.message_id);
        let notification = Notification::new(id.clone(), payload.title.clone())
            .body(payload.body.clone())
            .info(CHAT_KEY, payload.chat_id.as_str())
            .reply(REPLY_ID, "Message", "Send")
            .sound(true);
        if !rune_notify::post(&notification) {
            return false;
        }
        let stale = self.track(&payload.chat_id, id);
        if let Some(stale) = stale {
            rune_notify::remove(&[&stale]);
        }
        true
    }

    /// Records a posted id; returns the one that fell off the end.
    fn track(&self, chat: &ChatId, id: String) -> Option<String> {
        let mut posted = lock(&self.posted);
        let ids = posted.entry(chat.clone()).or_default();
        if ids.contains(&id) {
            return None;
        }
        ids.push(id);
        (ids.len() > MAX_PER_CHAT).then(|| ids.remove(0))
    }

    /// Withdraws this chat's notifications (it was opened or read).
    pub fn clear_chat(&self, chat_id: &ChatId) {
        let ids = lock(&self.posted).remove(chat_id).unwrap_or_default();
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        // `remove` returns early for an empty list without touching D-Bus.
        rune_notify::remove(&ids);
    }

    /// False where the platform has no app badge (Linux).
    pub fn set_badge(&self, total_unread: u32) -> bool {
        rune_notify::set_badge(total_unread)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::MessageId;

    fn payload(chat: &str) -> NotificationPayload {
        NotificationPayload {
            chat_id: ChatId::new(chat),
            message_id: MessageId::new("m1"),
            title: "Ada".into(),
            body: "hi".into(),
            avatar_path: None,
        }
    }

    #[test]
    fn suppression_matrix() {
        let (a, b) = (ChatId::new("a"), ChatId::new("b"));
        let on = AppSettings::default();
        let off = AppSettings {
            notifications_enabled: false,
            ..AppSettings::default()
        };
        let p = payload("a");
        let notify = DesktopNotifier::should_notify;

        for focused in [false, true] {
            for active in [None, Some(&a), Some(&b)] {
                assert!(!notify(&p, active, focused, &off));
            }
        }
        assert!(notify(&p, Some(&a), false, &on));
        assert!(notify(&p, None, false, &on));
        assert!(notify(&p, None, true, &on));
        assert!(notify(&p, Some(&b), true, &on));
        assert!(!notify(&p, Some(&a), true, &on));
    }

    #[test]
    fn clicks_become_actions() {
        let click = |info: &[(&str, &str)]| Click {
            id: "x".into(),
            info: info
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
        };
        let chat = ChatId::new("a");
        assert_eq!(action_for(&click(&[])), None);
        assert_eq!(
            action_for(&click(&[("chat", "a")])),
            Some(NotificationAction::FocusChat(chat.clone()))
        );
        assert_eq!(
            action_for(&click(&[("chat", "a"), ("rune.input.reply", " yo ")])),
            Some(NotificationAction::QuickReply {
                chat: chat.clone(),
                text: "yo".into()
            })
        );
        assert_eq!(
            action_for(&click(&[("chat", "a"), ("rune.input.reply", "  ")])),
            Some(NotificationAction::FocusChat(chat))
        );
    }

    #[test]
    fn tracked_ids_are_bounded_per_chat() {
        let notifier = DesktopNotifier {
            posted: Mutex::default(),
            activation_token: Arc::default(),
        };
        let chat = ChatId::new("a");
        for i in 0..MAX_PER_CHAT {
            assert_eq!(notifier.track(&chat, i.to_string()), None);
        }
        assert_eq!(notifier.track(&chat, "1".into()), None);
        assert_eq!(notifier.track(&chat, "new".into()), Some("0".into()));
    }
}
