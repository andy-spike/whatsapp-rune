use whatsapp_rune_domain::domain::{
    AppSettings, locale_from_env, missing_dictionary_package,
};

#[test]
fn locale_resolution_prefers_posix_precedence_and_skips_empty() {
    let values = [
        ("LC_ALL", None),
        ("LC_MESSAGES", Some("")),
        ("LANG", Some("de_DE.UTF-8")),
        ("LANGUAGE", Some("fr_FR")),
    ];
    assert_eq!(locale_from_env(&values).as_deref(), Some("de_DE.UTF-8"));
    let values = [
        ("LC_ALL", Some("es_MX.UTF-8")),
        ("LC_MESSAGES", Some("de_DE")),
        ("LANG", Some("en_US")),
        ("LANGUAGE", None),
    ];
    assert_eq!(locale_from_env(&values).as_deref(), Some("es_MX.UTF-8"));
    assert_eq!(locale_from_env(&[("LANG", None)]), None);
}

#[test]
fn missing_dictionary_package_names_the_locale_package() {
    assert_eq!(missing_dictionary_package(Some("en_US.UTF-8")), "hunspell-en-us");
    assert_eq!(missing_dictionary_package(Some("de_DE@euro")), "hunspell-de-de");
    assert_eq!(missing_dictionary_package(Some("fr_FR:UTF-8")), "hunspell-fr-fr");
    assert_eq!(missing_dictionary_package(Some("es")), "hunspell-es");
    assert_eq!(missing_dictionary_package(Some("C.UTF-8")), "hunspell-en-us");
    assert_eq!(missing_dictionary_package(None), "hunspell-en-us");
}

#[test]
fn old_settings_json_keeps_spell_check_defaults() {
    let mut value = serde_json::to_value(AppSettings::default()).unwrap();
    let object = value.as_object_mut().unwrap();
    object.remove("spell_check_enabled");
    object.remove("spell_check_language");
    let old: AppSettings = serde_json::from_value(value).unwrap();
    assert!(old.spell_check_enabled);
    assert_eq!(old.spell_check_language, None);
}
