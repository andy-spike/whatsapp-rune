#![forbid(unsafe_code)]

mod state;
mod view;

use rune::AppSpec;

use crate::state::{ConnectionStatus, State};

fn main() {
    rune::run(AppSpec::<State> {
        scenes: &[
            ("default", |_| {}),
            ("light", |s| s.force_light = true),
            ("connecting", |s| s.status = ConnectionStatus::Connecting),
            ("connected", |s| s.status = ConnectionStatus::Connected),
            ("second-chat", |s| s.select_chat(2)),
        ],
        ..AppSpec::new("WhatsApp", (1080.0, 720.0), State::default, view::view)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn selecting_a_conversation_switches_active_chat_and_clears_unread() {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(State::default(), view::view, (1080.0, 720.0), env);
        rt.frame(0.0);

        assert_eq!(rt.state.active_chat_id, 1);
        assert_eq!(rt.state.conversations[1].unread, 2);

        let (x, y) = rt.find("chat-2").expect("chat-2 row should be laid out");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);

        assert_eq!(rt.state.active_chat_id, 2);
        assert_eq!(rt.state.conversations[1].unread, 0);
    }
}
