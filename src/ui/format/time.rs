use std::sync::OnceLock;

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;

fn local_date(ts: i64, tz: &TimeZone) -> Option<Date> {
    Some(tz.to_datetime(Timestamp::from_second(ts).ok()?).date())
}

fn strftime(ts: i64, tz: &TimeZone, fmt: &str) -> String {
    Timestamp::from_second(ts)
        .map(|t| tz.to_datetime(t).strftime(fmt).to_string())
        .unwrap_or_default()
}

fn days_between(ts: i64, now_ts: i64, tz: &TimeZone) -> Option<(i64, Date, Date)> {
    let (then, now) = (local_date(ts, tz)?, local_date(now_ts, tz)?);
    Some((then.duration_until(now).as_secs() / 86_400, then, now))
}

pub(crate) fn format_time_in(ts: i64, tz: &TimeZone) -> String {
    strftime(ts, tz, "%H:%M")
}

pub(crate) fn format_chat_timestamp_in(ts: i64, now_ts: i64, tz: &TimeZone) -> String {
    match days_between(ts, now_ts, tz) {
        Some((days, _, _)) if days <= 0 => format_time_in(ts, tz),
        Some((1, _, _)) => "Yesterday".into(),
        Some((2..=6, _, _)) => strftime(ts, tz, "%A"),
        Some((_, then, now)) if then.year() == now.year() => strftime(ts, tz, "%b %-d"),
        Some(_) => strftime(ts, tz, "%Y-%m-%d"),
        None => String::new(),
    }
}

pub(crate) fn format_date_divider_in(ts: i64, now_ts: i64, tz: &TimeZone) -> String {
    match days_between(ts, now_ts, tz) {
        Some((days, _, _)) if days <= 0 => "Today".into(),
        Some((1, _, _)) => "Yesterday".into(),
        Some((2..=6, _, _)) => strftime(ts, tz, "%A"),
        Some((_, then, now)) if then.year() == now.year() => strftime(ts, tz, "%a, %b %-d"),
        Some(_) => strftime(ts, tz, "%a, %b %-d, %Y"),
        None => String::new(),
    }
}

pub(crate) fn format_last_seen_in(ts: i64, now_ts: i64, tz: &TimeZone) -> String {
    let time = format_time_in(ts, tz);
    match days_between(ts, now_ts, tz) {
        Some((days, _, _)) if days <= 0 => format!("last seen today at {time}"),
        Some((1, _, _)) => format!("last seen yesterday at {time}"),
        Some(_) => format!("last seen {}", format_date_divider_in(ts, now_ts, tz)),
        None => "last seen recently".into(),
    }
}

fn system_tz() -> &'static TimeZone {
    static TZ: OnceLock<TimeZone> = OnceLock::new();
    TZ.get_or_init(TimeZone::system)
}

pub fn format_time(ts: i64) -> String {
    format_time_in(ts, system_tz())
}

pub fn format_month(ts: i64) -> String {
    strftime(ts, system_tz(), "%B %Y")
}

pub fn format_chat_timestamp(ts: i64, now_ts: i64) -> String {
    format_chat_timestamp_in(ts, now_ts, system_tz())
}

pub fn format_date_divider(ts: i64, now_ts: i64) -> String {
    format_date_divider_in(ts, now_ts, system_tz())
}

pub fn format_last_seen(ts: i64, now_ts: i64) -> String {
    format_last_seen_in(ts, now_ts, system_tz())
}

pub fn same_local_day(a: i64, b: i64) -> bool {
    let tz = system_tz();
    matches!((local_date(a, tz), local_date(b, tz)), (Some(da), Some(db)) if da == db)
}

pub fn format_local_datetime_input(ts: i64) -> String {
    strftime(ts, system_tz(), "%Y-%m-%d %H:%M")
}

pub fn format_scheduled_time(ts: i64) -> String {
    format_date_divider(ts, now_ts()) + " · " + &format_time(ts)
}

pub fn now_ts() -> i64 {
    Timestamp::now().as_second()
}

pub fn format_duration(secs: u32) -> String {
    let (h, m, s) = (secs / 3600, (secs / 60) % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub(crate) fn parse_date_input_in(input: &str, tz: &TimeZone) -> Option<i64> {
    let trimmed = input.trim();
    let date = Date::strptime("%Y-%m-%d", trimmed).ok()?;
    let zoned = date.to_zoned_datetime(tz.clone()).ok()?;
    Some(zoned.timestamp().as_second())
}

pub fn parse_date_input(input: &str) -> Option<i64> {
    parse_date_input_in(input, system_tz())
}

pub(crate) fn local_day_start_in(ts: i64, tz: &TimeZone) -> Option<i64> {
    let date = local_date(ts, tz)?;
    let zoned = date.to_zoned_datetime(tz.clone()).ok()?;
    Some(zoned.timestamp().as_second())
}

pub fn local_day_start(ts: i64) -> Option<i64> {
    local_day_start_in(ts, system_tz())
}

pub fn format_file_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["kB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}
