use super::*;

use crate::domain::{missing_dictionary_package, system_locale};

fn effective_language(s: &AppUiState, installed: &[String]) -> Option<String> {
    if let Some(tag) = &s.settings.spell_check_language
        && installed.iter().any(|item| item == tag)
    {
        return Some(tag.clone());
    }
    rune::spell::languages()
        .into_iter()
        .find(|tag| installed.contains(tag))
        .or_else(|| installed.first().cloned())
}

pub(super) fn spell_check_section(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let installed = rune::spell::available_languages();
    let current = effective_language(s, &installed);
    let toggle = setting_row(
        t,
        "set-spell-check",
        "Spell check",
        Some("Underline misspelled words and offer suggestions on right-click"),
        Toggle::new(s.settings.spell_check_enabled).on_toggle(|s: &mut AppUiState| {
            update_settings(s, |settings| {
                settings.spell_check_enabled = !settings.spell_check_enabled;
            });
        }),
    );
    let mut rows = vec![toggle];
    if installed.is_empty() {
        let package = missing_dictionary_package(system_locale().as_deref());
        rows.push(
            col()
                .key("spell-check-missing")
                .w_full()
                .gap(2.0)
                .child(
                    text("No spell-check dictionary is installed")
                        .font(BODY)
                        .color(t.text)
                        .wrap()
                        .w_full(),
                )
                .child(
                    text(format!(
                        "Install the {package} package (Hunspell). Spelling is checked on this computer only and never sent anywhere."
                    ))
                    .font(NOTE)
                    .color(t.text_secondary)
                    .wrap()
                    .w_full(),
                ),
        );
    } else {
        let mut chips = row().key("spell-check-languages").gap(6.0).flex_wrap();
        for tag in &installed {
            let selected = current.as_deref() == Some(tag.as_str());
            let label = rune::spell::language_name(tag);
            let id = tag.clone();
            let mut chip = el()
                .key(format!("spell-check-language-{tag}"))
                .h(28.0)
                .px(10.0)
                .radius(14.0)
                .center()
                .role("radio")
                .label(label.clone())
                .checked(selected)
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    update_settings(s, |settings| {
                        settings.spell_check_language = Some(id.clone());
                    });
                })
                .child(
                    text(label)
                        .font(typo::LABEL)
                        .color(if selected { t.accent } else { t.text_secondary }),
                );
            chip = if selected {
                chip.border(1.0, t.accent).fill(t.accent.alpha(0.10))
            } else {
                chip.border(1.0, t.separator)
            };
            chips = chips.child(chip);
        }
        rows.push(
            row()
                .key("set-spell-check-language")
                .w_full()
                .gap(16.0)
                .center_y()
                .child(label_copy(
                    t,
                    "Spelling language",
                    Some("Dictionaries installed on this computer"),
                ))
                .child(chips),
        );
    }
    group(t, "settings-spell-check", "Spell check", rows)
}
