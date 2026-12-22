const MAX_BIG_EMOJI: usize = 3;

fn is_modifier(c: char) -> bool {
    matches!(c, '\u{FE0F}' | '\u{20E3}' | '\u{1F3FB}'..='\u{1F3FF}' | '\u{E0020}'..='\u{E007F}')
}

fn is_flag_half(c: char) -> bool {
    matches!(c, '\u{1F1E6}'..='\u{1F1FF}')
}

fn is_pictograph(c: char) -> bool {
    matches!(
        c,
        '\u{1F000}'..='\u{1FAFF}'
            | '\u{2600}'..='\u{27BF}'
            | '\u{2B05}'..='\u{2B55}'
            | '\u{231A}'..='\u{23FF}'
    )
}

pub fn is_big_emoji(body: &str) -> bool {
    let mut count = 0;
    let mut joined = false;
    let mut half_flag = false;
    for c in body.trim().chars() {
        if c == '\u{200D}' {
            joined = true;
        } else if is_modifier(c) {
            continue;
        } else if is_flag_half(c) {
            count += usize::from(!half_flag);
            half_flag = !half_flag;
        } else if is_pictograph(c) {
            count += usize::from(!joined);
            joined = false;
        } else {
            return false;
        }
    }
    (1..=MAX_BIG_EMOJI).contains(&count)
}
