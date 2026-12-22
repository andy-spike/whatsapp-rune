pub const MAX_SERVER_TIMESTAMP_CORRECTION_SECS: i64 = 300;

pub fn placeholder_timestamp(placeholder_ts: i64, new_ts: i64) -> i64 {
    if placeholder_ts > 0 && placeholder_ts <= new_ts {
        placeholder_ts
    } else {
        new_ts
    }
}
