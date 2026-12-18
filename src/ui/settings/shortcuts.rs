use super::*;

const SHORTCUTS: [(&str, &str); 7] = [
    ("Ctrl+K", "Quick Switcher"),
    ("Ctrl+N", "New chat"),
    ("Ctrl+F", "Search in chat"),
    ("Ctrl+B / I / Shift+X / E", "Format text"),
    ("Esc", "Close overlay or exit multi-select"),
    ("← / →", "Browse the Lightbox gallery"),
    ("Enter / Shift+Enter", "Send message or insert a new line"),
];

pub(super) fn shortcuts(t: &WhatsAppTheme) -> El {
    let mut rows = col().w_full().gap(10.0);
    for (index, (keys, label)) in SHORTCUTS.iter().enumerate() {
        rows = rows.child(
            row()
                .key(format!("shortcut-{index}"))
                .w_full()
                .gap(16.0)
                .center_y()
                .child(
                    el().w(168.0).shrink().a11y_hidden().child(
                        text((*keys).to_owned())
                            .font(typo::UI_STRONG)
                            .color(t.text),
                    ),
                )
                .child(
                    text((*label).to_owned())
                        .font(BODY)
                        .color(t.text_secondary)
                        .grow(1.0)
                        .shrink()
                        .wrap(),
                ),
        );
    }
    section(t, "settings-shortcuts", "Keyboard shortcuts").child(rows)
}
