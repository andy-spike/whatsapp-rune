use crate::domain::{AppSettings, ChatNotify};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationEvent {
    Message,
    Mention,
    ReplyToMe,
    ReactionOnMine,
    ReactionOnOther,
    CallRinging,
    MissedCall,
    ChannelPost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuppressReason {
    Disabled,
    Paused,
    EventDisabled,
    ChannelDisabled,
    Archived,
    Muted,
    HighlightsOnly,
    NotOnMyMessage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationDecision {
    Suppress(SuppressReason),
    Generic,
    Full { preview: bool },
}

#[derive(Clone, Copy, Debug)]
pub struct NotificationInput<'a> {
    pub event: NotificationEvent,
    pub locked: bool,
    pub archived: bool,
    pub muted: bool,
    pub is_group: bool,
    pub notify_for: ChatNotify,
    pub channel_enabled: bool,
    pub settings: &'a AppSettings,
    pub now: i64,
}

pub fn decide(input: NotificationInput<'_>) -> NotificationDecision {
    let settings = input.settings;
    if !settings.notifications_enabled {
        return NotificationDecision::Suppress(SuppressReason::Disabled);
    }
    if settings.notifications_paused(input.now) {
        return NotificationDecision::Suppress(SuppressReason::Paused);
    }
    let event_enabled = match input.event {
        NotificationEvent::Message
        | NotificationEvent::Mention
        | NotificationEvent::ReplyToMe => settings.notification_messages,
        NotificationEvent::ReactionOnMine | NotificationEvent::ReactionOnOther => {
            settings.notification_reactions
        }
        NotificationEvent::CallRinging | NotificationEvent::MissedCall => {
            settings.notification_calls
        }
        NotificationEvent::ChannelPost => settings.notification_channels,
    };
    if !event_enabled {
        return NotificationDecision::Suppress(SuppressReason::EventDisabled);
    }
    if input.event == NotificationEvent::ChannelPost && !input.channel_enabled {
        return NotificationDecision::Suppress(SuppressReason::ChannelDisabled);
    }
    if input.event == NotificationEvent::ReactionOnOther {
        return NotificationDecision::Suppress(SuppressReason::NotOnMyMessage);
    }
    if input.locked {
        return NotificationDecision::Generic;
    }
    let preview = NotificationDecision::Full {
        preview: settings.notification_preview,
    };
    match input.event {
        NotificationEvent::ReactionOnOther => {
            NotificationDecision::Suppress(SuppressReason::NotOnMyMessage)
        }
        NotificationEvent::ChannelPost => {
            if input.muted {
                NotificationDecision::Suppress(SuppressReason::Muted)
            } else {
                preview
            }
        }
        NotificationEvent::ReactionOnMine => {
            if input.archived {
                NotificationDecision::Suppress(SuppressReason::Archived)
            } else if input.muted {
                NotificationDecision::Suppress(SuppressReason::Muted)
            } else if input.is_group && input.notify_for == ChatNotify::Highlights {
                NotificationDecision::Suppress(SuppressReason::HighlightsOnly)
            } else {
                preview
            }
        }
        NotificationEvent::CallRinging | NotificationEvent::MissedCall => {
            if input.archived {
                NotificationDecision::Suppress(SuppressReason::Archived)
            } else if input.muted {
                NotificationDecision::Suppress(SuppressReason::Muted)
            } else {
                preview
            }
        }
        NotificationEvent::Message => {
            if input.archived {
                NotificationDecision::Suppress(SuppressReason::Archived)
            } else if input.muted {
                NotificationDecision::Suppress(SuppressReason::Muted)
            } else if input.is_group && input.notify_for == ChatNotify::Highlights {
                NotificationDecision::Suppress(SuppressReason::HighlightsOnly)
            } else {
                preview
            }
        }
        NotificationEvent::Mention | NotificationEvent::ReplyToMe => {
            if input.muted && !input.is_group {
                NotificationDecision::Suppress(SuppressReason::Muted)
            } else {
                preview
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> AppSettings {
        AppSettings::default()
    }

    fn input(event: NotificationEvent, settings: &AppSettings) -> NotificationInput<'_> {
        NotificationInput {
            event,
            locked: false,
            archived: false,
            muted: false,
            is_group: false,
            notify_for: ChatNotify::All,
            channel_enabled: true,
            settings,
            now: 1_000,
        }
    }

    #[test]
    fn locked_chats_are_always_generic_when_globally_enabled() {
        let mut settings = settings();
        settings.notification_channels = true;
        for event in [
            NotificationEvent::Message,
            NotificationEvent::Mention,
            NotificationEvent::ReplyToMe,
            NotificationEvent::ReactionOnMine,
            NotificationEvent::CallRinging,
            NotificationEvent::MissedCall,
            NotificationEvent::ChannelPost,
        ] {
            let mut case = input(event, &settings);
            case.locked = true;
            case.muted = true;
            case.archived = true;
            assert_eq!(
                decide(case),
                NotificationDecision::Generic,
                "{event:?} on locked chat"
            );
        }
    }

    #[test]
    fn master_pause_and_event_toggles() {
        let mut off = settings();
        off.notifications_enabled = false;
        assert_eq!(
            decide(input(NotificationEvent::Message, &off)),
            NotificationDecision::Suppress(SuppressReason::Disabled)
        );
        let mut paused = settings();
        paused.notifications_paused_until = Some(2_000);
        assert_eq!(
            decide(input(NotificationEvent::Message, &paused)),
            NotificationDecision::Suppress(SuppressReason::Paused)
        );
        paused.notifications_paused_until = Some(1_000);
        assert!(matches!(
            decide(input(NotificationEvent::Message, &paused)),
            NotificationDecision::Full { .. }
        ));
        let mut all_off = settings();
        all_off.notification_messages = false;
        all_off.notification_reactions = false;
        all_off.notification_calls = false;
        all_off.notification_channels = false;
        for event in [
            NotificationEvent::Message,
            NotificationEvent::Mention,
            NotificationEvent::ReplyToMe,
            NotificationEvent::ReactionOnMine,
            NotificationEvent::CallRinging,
            NotificationEvent::ChannelPost,
        ] {
            assert_eq!(
                decide(input(event, &all_off)),
                NotificationDecision::Suppress(SuppressReason::EventDisabled),
                "{event:?}"
            );
        }
    }

    #[test]
    fn archived_suppresses_except_mentions_and_replies() {
        let settings = settings();
        let check = |event| {
            let mut case = input(event, &settings);
            case.archived = true;
            decide(case)
        };
        assert_eq!(
            check(NotificationEvent::Message),
            NotificationDecision::Suppress(SuppressReason::Archived)
        );
        assert_eq!(
            check(NotificationEvent::ReactionOnMine),
            NotificationDecision::Suppress(SuppressReason::Archived)
        );
        assert_eq!(
            check(NotificationEvent::CallRinging),
            NotificationDecision::Suppress(SuppressReason::Archived)
        );
        assert_eq!(
            check(NotificationEvent::MissedCall),
            NotificationDecision::Suppress(SuppressReason::Archived)
        );
        assert!(matches!(
            check(NotificationEvent::Mention),
            NotificationDecision::Full { .. }
        ));
        assert!(matches!(
            check(NotificationEvent::ReplyToMe),
            NotificationDecision::Full { .. }
        ));
    }

    #[test]
    fn muted_suppresses_messages_reactions_and_calls_but_not_group_highlights() {
        let settings = settings();
        let check = |event, is_group, notify_for| {
            let mut case = input(event, &settings);
            case.muted = true;
            case.is_group = is_group;
            case.notify_for = notify_for;
            decide(case)
        };
        for event in [
            NotificationEvent::Message,
            NotificationEvent::ReactionOnMine,
            NotificationEvent::CallRinging,
            NotificationEvent::MissedCall,
        ] {
            assert_eq!(
                check(event, false, ChatNotify::All),
                NotificationDecision::Suppress(SuppressReason::Muted),
                "{event:?}"
            );
        }
        assert_eq!(
            check(NotificationEvent::Mention, false, ChatNotify::All),
            NotificationDecision::Suppress(SuppressReason::Muted)
        );
        for notify_for in ChatNotify::ALL {
            assert!(matches!(
                check(NotificationEvent::Mention, true, notify_for),
                NotificationDecision::Full { .. }
            ));
            assert!(matches!(
                check(NotificationEvent::ReplyToMe, true, notify_for),
                NotificationDecision::Full { .. }
            ));
            assert_eq!(
                check(NotificationEvent::Message, true, notify_for),
                NotificationDecision::Suppress(SuppressReason::Muted)
            );
        }
    }

    #[test]
    fn group_highlights_only_allows_mentions_and_replies() {
        let settings = settings();
        let check = |event| {
            let mut case = input(event, &settings);
            case.is_group = true;
            case.notify_for = ChatNotify::Highlights;
            decide(case)
        };
        assert_eq!(
            check(NotificationEvent::Message),
            NotificationDecision::Suppress(SuppressReason::HighlightsOnly)
        );
        assert_eq!(
            check(NotificationEvent::ReactionOnMine),
            NotificationDecision::Suppress(SuppressReason::HighlightsOnly)
        );
        assert!(matches!(
            check(NotificationEvent::Mention),
            NotificationDecision::Full { .. }
        ));
        assert!(matches!(
            check(NotificationEvent::CallRinging),
            NotificationDecision::Full { .. }
        ));
        let mut all = input(NotificationEvent::Message, &settings);
        all.is_group = true;
        all.notify_for = ChatNotify::All;
        assert!(matches!(decide(all), NotificationDecision::Full { .. }));
    }

    #[test]
    fn reactions_only_notify_on_my_messages_and_channels_are_opt_in() {
        let mut settings = settings();
        settings.notification_channels = true;
        assert_eq!(
            decide(input(NotificationEvent::ReactionOnOther, &settings)),
            NotificationDecision::Suppress(SuppressReason::NotOnMyMessage)
        );
        assert!(matches!(
            decide(input(NotificationEvent::ReactionOnMine, &settings)),
            NotificationDecision::Full { .. }
        ));
        let mut off = input(NotificationEvent::ChannelPost, &settings);
        off.channel_enabled = false;
        assert_eq!(
            decide(off),
            NotificationDecision::Suppress(SuppressReason::ChannelDisabled)
        );
        let mut on = input(NotificationEvent::ChannelPost, &settings);
        on.channel_enabled = true;
        assert!(matches!(
            decide(on),
            NotificationDecision::Full { .. }
        ));
        let mut muted = input(NotificationEvent::ChannelPost, &settings);
        muted.muted = true;
        assert_eq!(
            decide(muted),
            NotificationDecision::Suppress(SuppressReason::Muted)
        );
    }

    #[test]
    fn locked_chats_suppress_reaction_on_other() {
        let settings = settings();
        let mut case = input(NotificationEvent::ReactionOnOther, &settings);
        case.locked = true;
        assert_eq!(
            decide(case),
            NotificationDecision::Suppress(SuppressReason::NotOnMyMessage)
        );
        case.muted = true;
        case.archived = true;
        assert_eq!(
            decide(case),
            NotificationDecision::Suppress(SuppressReason::NotOnMyMessage)
        );
    }

    #[test]
    fn preview_flag_follows_settings() {
        let mut settings = settings();
        settings.notification_preview = false;
        assert_eq!(
            decide(input(NotificationEvent::Message, &settings)),
            NotificationDecision::Full { preview: false }
        );
        settings.notification_preview = true;
        assert_eq!(
            decide(input(NotificationEvent::Message, &settings)),
            NotificationDecision::Full { preview: true }
        );
    }
}
