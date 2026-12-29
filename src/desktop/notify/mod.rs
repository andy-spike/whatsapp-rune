use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, Once};

use rune_notify::{Click, Identity, Notification, NotificationImage};

pub mod state;

use self::state::{
    ActivationTokenEvent, ActivationTokenState, NotificationEffect, NotificationEvent,
    NotificationState, transition_activation_token, transition_notification,
};
use super::APP_ID;
use crate::domain::{
    AppSettings, ChatId, MessageId, NotificationPayload, WakeFn, locked_notification_text,
};

const CHAT_KEY: &str = "chat";
const CALL_KEY: &str = "call";
const REPLY_ID: &str = "reply";
const ANSWER_ACTION: &str = "answer";
const DECLINE_ACTION: &str = "decline";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationAction {
    FocusChat(ChatId),
    QuickReply { chat: ChatId, text: String },
    OpenLocked,
    AnswerCall(String),
    DeclineCall(String),
}

pub struct DesktopNotifier {
    posted: Mutex<HashMap<ChatId, NotificationState>>,
    call_notifications: Mutex<HashMap<String, String>>,
    activation_token: Arc<Mutex<ActivationTokenState>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn action_for(click: &Click) -> Option<NotificationAction> {
    if let Some(action) = click.action() {
        let call = click.get(CALL_KEY)?;
        return match action {
            ANSWER_ACTION => Some(NotificationAction::AnswerCall(call.to_owned())),
            DECLINE_ACTION => Some(NotificationAction::DeclineCall(call.to_owned())),
            _ => None,
        };
    }
    let Some(chat) = click.get(CHAT_KEY).map(ChatId::new) else {
        return Some(NotificationAction::OpenLocked);
    };
    Some(match click.input(REPLY_ID).map(str::trim) {
        Some(text) if !text.is_empty() => NotificationAction::QuickReply {
            chat,
            text: text.to_owned(),
        },
        _ => NotificationAction::FocusChat(chat),
    })
}

fn remove_notifications(ids: &[String]) {
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    rune_notify::remove(&refs);
}

impl DesktopNotifier {
    pub fn register(wake: Option<WakeFn>) -> (Self, Receiver<NotificationAction>) {
        static IDENTITY: Once = Once::new();
        IDENTITY.call_once(|| {
            let _ = rune_notify::register(&Identity::new(APP_ID, "WhatsApp"));
        });

        let (tx, rx) = mpsc::channel();
        let activation_token = Arc::new(Mutex::new(ActivationTokenState::Missing));
        let token = activation_token.clone();
        rune_notify::on_click(move |click| {
            let Some(action) = action_for(&click) else {
                return;
            };
            let stored = match click.activation_token() {
                Some(token) => ActivationTokenEvent::Store(token.to_owned()),
                None => ActivationTokenEvent::Clear,
            };
            let mut state = lock(&token);
            let (next, _) = transition_activation_token(state.clone(), stored);
            *state = next;
            drop(state);
            if tx.send(action).is_ok()
                && let Some(wake) = &wake
            {
                wake();
            }
        });
        rune_notify::permission(|_| {});

        let notifier = Self {
            posted: Mutex::default(),
            call_notifications: Mutex::default(),
            activation_token,
        };
        (notifier, rx)
    }

    pub fn take_activation_token(&self) -> Option<String> {
        let mut state = lock(&self.activation_token);
        let (next, token) = transition_activation_token(state.clone(), ActivationTokenEvent::Take);
        *state = next;
        token
    }

    pub fn should_notify(
        payload: &NotificationPayload,
        active_chat: Option<&ChatId>,
        window_focused: bool,
        settings: &AppSettings,
        locked: bool,
    ) -> bool {
        if locked {
            return settings.notifications_enabled;
        }
        settings.notifications_enabled && !(window_focused && active_chat == Some(&payload.chat_id))
    }

    pub fn post(
        &self,
        payload: &NotificationPayload,
        active_chat: Option<&ChatId>,
        window_focused: bool,
        settings: &AppSettings,
        locked: bool,
    ) -> bool {
        let message_id = payload.message_id.as_str();
        if let Some(call_id) = message_id.strip_prefix("call-missed-") {
            self.clear_call(call_id);
        }
        if !Self::should_notify(payload, active_chat, window_focused, settings, locked) {
            return false;
        }
        let id = if locked {
            format!("app-lock/{}", payload.message_id)
        } else if payload.private {
            format!("private/{}", payload.message_id)
        } else {
            format!("{}/{}", payload.chat_id, payload.message_id)
        };
        let sound = settings.notification_sound;
        let avatar = if locked || payload.private {
            None
        } else {
            payload
                .avatar_path
                .as_deref()
                .filter(|path| path.is_file())
                .map(NotificationImage::path)
        };
        let ringing_call_id = message_id.strip_prefix("call-ringing-");
        if let Some(call_id) = ringing_call_id {
            if let Some(previous) = lock(&self.call_notifications).remove(call_id) {
                remove_notifications(&[previous]);
            }
            let (title, body) = if locked {
                let (title, body) = locked_notification_text(true);
                (title.to_owned(), body.to_owned())
            } else {
                (payload.title.clone(), payload.body.clone())
            };
            let mut notification = Notification::new(id.clone(), title)
                .body(body)
                .sound(sound);
            if locked {
                notification = notification
                    .info(CALL_KEY, call_id)
                    .action(ANSWER_ACTION, "Answer")
                    .action(DECLINE_ACTION, "Decline");
            } else if !payload.private {
                notification = notification.info(CHAT_KEY, payload.chat_id.as_str());
            }
            if let Some(avatar) = avatar {
                notification = notification.avatar(avatar);
            }
            if !rune_notify::post(&notification) {
                return false;
            }
            lock(&self.call_notifications).insert(call_id.to_owned(), id);
            return true;
        }
        let (title, body) = if locked {
            let (title, body) = locked_notification_text(false);
            (title.to_owned(), body.to_owned())
        } else {
            (payload.title.clone(), payload.body.clone())
        };
        let is_call = message_id.starts_with("call-missed-");
        let no_reply = locked
            || is_call
            || payload.private
            || message_id.starts_with("channel-")
            || message_id.starts_with("reaction-");
        let mut notification = Notification::new(id.clone(), title)
            .body(body)
            .sound(sound);
        if locked {
            if is_call
                && let Some(call_id) = message_id.strip_prefix("call-missed-")
            {
                notification = notification.info(CALL_KEY, call_id);
            }
        } else if !payload.private {
            notification = notification.info(CHAT_KEY, payload.chat_id.as_str());
        }
        if let Some(avatar) = avatar {
            notification = notification.avatar(avatar);
        }
        if !no_reply {
            notification = notification.reply(REPLY_ID, "Message", "Send");
        }
        if !rune_notify::post(&notification) {
            return false;
        }
        let effects = {
            let mut posted = lock(&self.posted);
            let current = posted.remove(&payload.chat_id).unwrap_or_default();
            let (state, effects) =
                transition_notification(current, NotificationEvent::Posted { id });
            if state != NotificationState::Empty {
                posted.insert(payload.chat_id.clone(), state);
            }
            effects
        };
        for NotificationEffect::Remove { ids } in effects {
            remove_notifications(&ids);
        }
        true
    }

    pub fn clear_message(&self, chat_id: &ChatId, message_id: &MessageId) {
        let effects = {
            let mut posted = lock(&self.posted);
            let current = posted.remove(chat_id).unwrap_or_default();
            let (state, effects) = transition_notification(
                current,
                NotificationEvent::RemovedMessage {
                    message_id: message_id.as_str().to_owned(),
                },
            );
            if state != NotificationState::Empty {
                posted.insert(chat_id.clone(), state);
            }
            effects
        };
        let mut ids = Vec::new();
        for NotificationEffect::Remove { ids: removed } in effects {
            ids.extend(removed);
        }
        if !ids.is_empty() {
            remove_notifications(&ids);
        }
    }

    pub fn clear_chat(&self, chat_id: &ChatId) {
        let effects = {
            let current = lock(&self.posted).remove(chat_id).unwrap_or_default();
            let (_, effects) = transition_notification(current, NotificationEvent::Cleared);
            effects
        };
        let mut ids = Vec::new();
        for NotificationEffect::Remove { ids: removed } in effects {
            ids.extend(removed);
        }
        remove_notifications(&ids);
    }

    pub fn clear_call(&self, call_id: &str) {
        if let Some(id) = lock(&self.call_notifications).remove(call_id) {
            remove_notifications(&[id]);
        }
    }

    pub fn clear_all_calls(&self) {
        let ids: Vec<String> = lock(&self.call_notifications)
            .drain()
            .map(|(_, id)| id)
            .collect();
        if !ids.is_empty() {
            remove_notifications(&ids);
        }
    }

    pub fn clear_all(&self) {
        let mut ids = Vec::new();
        {
            let mut posted = lock(&self.posted);
            for (_, state) in posted.drain() {
                if let NotificationState::Posted { ids: mut list } = state {
                    ids.append(&mut list);
                }
            }
        }
        ids.extend(
            lock(&self.call_notifications)
                .drain()
                .map(|(_, id)| id),
        );
        if !ids.is_empty() {
            remove_notifications(&ids);
        }
    }

    pub fn set_badge(&self, total_unread: u32) -> bool {
        rune_notify::set_badge(total_unread)
    }
}
