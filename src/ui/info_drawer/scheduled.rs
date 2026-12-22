use super::*;

pub(super) fn scheduled_section(s: &AppUiState, t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    let items = s.scheduled_for(chat_id);
    let count = items.len();
    let version = version_of(|h| {
        hash_theme(t, h);
        chat_id.hash(h);
        count.hash(h);
        for item in &items {
            item.id.hash(h);
            item.send_at.hash(h);
            item.preview.hash(h);
        }
    });
    rune::memo("info-scheduled", version, || {
        let count_label = if count == 1 {
            "1 message".to_owned()
        } else {
            format!("{count} messages")
        };
        section(t, "info-scheduled")
            .gap(4.0)
            .child(action_row(
                t,
                "info-scheduled-open",
                &glyphs::CLOCK,
                "Scheduled messages",
                false,
                |s| {
                    crate::ui::rich_cards::open_scheduled_list(s);
                },
            ))
            .child(
                text(if count == 0 {
                    "Nothing scheduled in this chat".to_owned()
                } else {
                    count_label
                })
                .font(META)
                .color(t.text_secondary)
                .px(6.0),
            )
    })
}
