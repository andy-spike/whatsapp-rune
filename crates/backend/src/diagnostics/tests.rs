use std::os::unix::fs::PermissionsExt;

use super::*;

#[test]
fn private_values_are_removed_and_the_cause_stays() {
    let cases = [
        (
            "2026-12-24T11:51:03.123456Z  WARN whatsapp_rune_backend::whatsapp: message send failed error=server code 463 chat=573001234567@s.whatsapp.net message_id=3EB0C767D26A1B2F4E5D",
            "2026-12-24T11:51:03.123456Z  WARN whatsapp_rune_backend::whatsapp: message send failed error=server code 463 chat=<id> message_id=<id>",
        ),
        (
            "could not check +57 300 123 4567 on WhatsApp",
            "could not check <number> on WhatsApp",
        ),
        ("no user 573001234567 (code 404)", "no user <number> (code 404)"),
        (
            "failures=[(120363041234567890@g.us, 403)]",
            "failures=[(<id>, 403)]",
        ),
        (
            "saved source=/home/ana/My taxes 2026.pdf dest=/tmp/a b.pdf error=disk full",
            "saved source=<path> dest=<path> error=disk full",
        ),
        (
            "request to https://mmg.whatsapp.net/v/t62?oh=abc failed",
            "request to <url> failed",
        ),
        (
            "could not open \"/home/ana/chat.db\": os error 13",
            "could not open \"<path>\": os error 13",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(redact(input), expected);
    }
}

#[test]
fn ordinary_log_lines_are_unchanged() {
    for line in [
        "2026-12-24T11:51:03.123456Z  INFO whatsapp_rune::app: started version=\"0.1.0\"\n",
        "the app crashed location=src/ui/root.rs:168:5 thread=\"main\"",
        "added community chats without messages added=12",
        "",
        "ñandú 🚀 +",
    ] {
        assert_eq!(redact(line), line);
    }
}

#[test]
fn the_log_is_private_redacted_and_bounded() {
    let dir = std::env::temp_dir().join(format!("wr-log-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("app.log");
    let mut log = RedactedLog::open(&path).unwrap();
    log.write_all(b"chat=573001234567@s.whatsapp.net\n").unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "chat=<id>\n");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let line = format!("{}\n", "word ".repeat(2000));
    for _ in 0..250 {
        log.write_all(line.as_bytes()).unwrap();
    }
    assert!(fs::metadata(&path).unwrap().len() <= MAX_LOG_BYTES);
    let previous = RedactedLog::previous_path(&path);
    assert!(fs::metadata(&previous).unwrap().len() <= MAX_LOG_BYTES);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    fs::remove_dir_all(&dir).unwrap();
}
