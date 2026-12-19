thread_local! {
    static CACHE: std::cell::RefCell<std::collections::HashMap<String, String>> =
        std::cell::RefCell::default();
}

pub fn phone_display(text: &str) -> String {
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix('+') else {
        return text.to_owned();
    };
    let mut digits = String::with_capacity(rest.len());
    for ch in rest.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else if matches!(ch, ' ' | '-' | '(' | ')' | '.' | '\u{00a0}') {
            continue;
        } else {
            return text.to_owned();
        }
    }
    if !(7..=15).contains(&digits.len()) {
        return text.to_owned();
    }
    let normalized = format!("+{digits}");
    CACHE.with_borrow_mut(|cache| {
        if let Some(cached) = cache.get(&normalized) {
            return cached.clone();
        }
        if cache.len() >= 4096 {
            cache.clear();
        }
        let formatted = format_normalized(&normalized, &digits);
        cache.insert(normalized, formatted.clone());
        formatted
    })
}

pub fn format_jid_phone(jid: &str) -> Option<String> {
    let (user, server) = jid.split_once('@')?;
    (server == "s.whatsapp.net" && !user.is_empty() && user.bytes().all(|b| b.is_ascii_digit()))
        .then(|| phone_display(&format!("+{user}")))
}

fn format_normalized(normalized: &str, digits: &str) -> String {
    if digits.len() == 13
        && digits.starts_with("521")
        && let Some(formatted) = format_with_libphonenumber(&format!("+52{}", &digits[3..]))
        && let Some(rest) = formatted.strip_prefix("+52 ")
    {
        return format!("+52 1 {rest}");
    }
    if digits.len() == 10
        && digits.starts_with("57")
        && matches!(
            digits.as_bytes()[2],
            b'1' | b'2' | b'4' | b'5' | b'6' | b'7' | b'8'
        )
        && phonenumber::parse(None, normalized)
            .ok()
            .is_none_or(|number| !phonenumber::is_valid(&number))
    {
        return format!(
            "+57 {} {} {}",
            &digits[2..3],
            &digits[3..6],
            &digits[6..10]
        );
    }
    if digits.len() == 12
        && digits.starts_with("55")
        && matches!(digits.as_bytes()[4], b'6'..=b'9')
        && phonenumber::parse(None, normalized)
            .ok()
            .is_none_or(|number| !phonenumber::is_valid(&number))
    {
        return format!("+55 {} {}-{}", &digits[2..4], &digits[4..8], &digits[8..12]);
    }
    format_with_libphonenumber(normalized).unwrap_or_else(|| normalized.to_owned())
}

fn format_with_libphonenumber(normalized: &str) -> Option<String> {
    let number = phonenumber::parse(None, normalized).ok()?;
    phonenumber::metadata::DATABASE.by_code(&number.country().code())?;
    Some(
        number
            .format()
            .mode(phonenumber::Mode::International)
            .to_string(),
    )
}
