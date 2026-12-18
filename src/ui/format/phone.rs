pub fn phone_display(text: &str) -> String {
    thread_local! {
        static CACHE: std::cell::RefCell<std::collections::HashMap<String, String>> =
            std::cell::RefCell::default();
    }
    let Some(digits) = text.strip_prefix('+') else {
        return text.to_owned();
    };
    if !(7..=15).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return text.to_owned();
    }
    CACHE.with_borrow_mut(|cache| {
        cache
            .entry(text.to_owned())
            .or_insert_with(|| {
                phonenumber::parse(None, text)
                    .ok()
                    .filter(phonenumber::is_valid)
                    .map_or_else(
                        || text.to_owned(),
                        |number| {
                            number
                                .format()
                                .mode(phonenumber::Mode::International)
                                .to_string()
                        },
                    )
            })
            .clone()
    })
}
