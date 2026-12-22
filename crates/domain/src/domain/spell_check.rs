pub fn locale_from_env(values: &[(&str, Option<&str>)]) -> Option<String> {
    const KEYS: [&str; 4] = ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"];
    for key in KEYS {
        if let Some((_, Some(value))) = values.iter().find(|(name, value)| {
            *name == key && value.is_some_and(|text| !text.trim().is_empty())
        }) {
            return Some((*value).to_owned());
        }
    }
    None
}

pub fn system_locale() -> Option<String> {
    let lc_all = std::env::var("LC_ALL").ok();
    let lc_messages = std::env::var("LC_MESSAGES").ok();
    let lang = std::env::var("LANG").ok();
    let language = std::env::var("LANGUAGE").ok();
    locale_from_env(&[
        ("LC_ALL", lc_all.as_deref()),
        ("LC_MESSAGES", lc_messages.as_deref()),
        ("LANG", lang.as_deref()),
        ("LANGUAGE", language.as_deref()),
    ])
}

pub fn missing_dictionary_package(locale: Option<&str>) -> String {
    let Some(locale) = locale else {
        return "hunspell-en-us".to_owned();
    };
    let base = locale
        .split([':', '.', '@'])
        .next()
        .unwrap_or("")
        .trim();
    if base.is_empty() || base == "C" || base == "POSIX" {
        return "hunspell-en-us".to_owned();
    }
    let mut parts = base.split(['_', '-']);
    let language = parts.next().unwrap_or("en").to_ascii_lowercase();
    let region = parts
        .next()
        .map(|region| region.to_ascii_lowercase())
        .filter(|region| region.len() == 2 && region.chars().all(|ch| ch.is_ascii_alphabetic()));
    match region {
        Some(region) => format!("hunspell-{language}-{region}"),
        None => format!("hunspell-{language}"),
    }
}
