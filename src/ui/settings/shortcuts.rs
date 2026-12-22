use super::*;

use crate::ui::shortcuts::SHORTCUTS;

pub(super) fn shortcuts(t: &WhatsAppTheme) -> El {
    let rows = SHORTCUTS
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let (keys, label) = (entry.keys, entry.label);
            row()
                .key(format!("shortcut-{index}"))
                .w_full()
                .gap(16.0)
                .center_y()
                .child(
                    text((*label).to_owned())
                        .font(BODY)
                        .color(t.text)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .wrap(),
                )
                .child(
                    el().h(24.0)
                        .px(8.0)
                        .radius(6.0)
                        .center()
                        .fill(t.text.alpha(if t.dark { 0.08 } else { 0.06 }))
                        .border(1.0, t.separator)
                        .a11y_hidden()
                        .child(
                            text((*keys).to_owned())
                                .font(typo::LABEL)
                                .color(t.text_secondary),
                        ),
                )
        })
        .collect();
    group(t, "settings-shortcuts", "Keyboard shortcuts", rows)
}
