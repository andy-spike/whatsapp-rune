use rune::tok::TextStyle;
use rune::{Color, El, row, text};

use crate::domain::{MessageItem, UserId};
use crate::theme::WhatsAppTheme;
use crate::ui::state::AppUiState;

use super::META;

pub fn aggregate_reactions(msg: &MessageItem, own: Option<&UserId>) -> Vec<(String, usize, bool)> {
    let mut out: Vec<(String, usize, bool)> = Vec::new();
    for r in msg.reactions.iter().filter(|r| !r.emoji.is_empty()) {
        let mine = own.is_some_and(|o| o == &r.sender_id);
        match out.iter_mut().find(|(e, ..)| e == &r.emoji) {
            Some(entry) => {
                entry.1 += 1;
                entry.2 |= mine;
            }
            None => out.push((r.emoji.clone(), 1, mine)),
        }
    }
    out
}

pub(super) fn reactions_row(
    t: &WhatsAppTheme,
    msg: &MessageItem,
    own: Option<&UserId>,
    bubble_max_w: f32,
) -> Option<El> {
    let agg = aggregate_reactions(msg, own);
    if agg.is_empty() || msg.deleted {
        return None;
    }
    let mut pills = row()
        .key(format!("reactions/{}", msg.id))
        .gap(4.0)
        .mt(-4.0)
        .px(8.0)
        .flex_wrap()
        .max_w(bubble_max_w);
    for (emoji, count, mine) in agg {
        let chat = msg.chat_id.clone();
        let message_id = msg.id.clone();
        let filter = emoji.clone();
        let mut pill = row()
            .key(format!("reaction/{}/{emoji}", msg.id))
            .h(24.0)
            .px(7.0)
            .gap(4.0)
            .center_y()
            .radius(12.0)
            .fill(t.header)
            .border(
                1.0,
                if mine {
                    t.accent.alpha(0.7)
                } else {
                    t.bubble_border
                },
            )
            .shadow(1.0, 2.0, Color::BLACK.alpha(0.08))
            .hover(t.row_selected)
            .role("button")
            .focusable(true)
            .press_on_return()
            .label(format!("{emoji} reactions, {count}"))
            .help("See who reacted")
            .cursor(rune::Cursor::Pointer)
            .child(text(emoji.clone()).font(TextStyle::new(13.0, 400.0)))
            .on_press(move |s: &mut AppUiState| {
                s.open_reaction_details(
                    chat.clone(),
                    message_id.clone(),
                    Some(filter.clone()),
                );
            });
        if count > 1 {
            pill = pill.child(text(count.to_string()).font(META).color(t.text_secondary));
        }
        pills = pills.child(pill);
    }
    Some(pills)
}
