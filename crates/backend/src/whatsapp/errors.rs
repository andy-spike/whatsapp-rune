fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

fn is_offline(lower: &str) -> bool {
    contains_any(
        lower,
        &[
            "not connected",
            "not_connected",
            "disconnected",
            "offline",
            "socket",
            "transport",
            "broken pipe",
            "connection reset",
            "connection refused",
            "connection closed",
            "channel closed",
            "not logged in",
            "econnrefused",
            "econnreset",
            "epipe",
        ],
    )
}

fn is_timeout(lower: &str) -> bool {
    contains_any(lower, &["timed out", "timeout", "deadline exceeded"])
}

fn is_rate_limit(lower: &str) -> bool {
    contains_any(
        lower,
        &[
            "rate limit",
            "rate-limit",
            "rate_limit",
            "code=429",
            "status 429",
            "rate-overlimit",
            "too many",
        ],
    )
}

fn is_permission(lower: &str) -> bool {
    contains_any(
        lower,
        &[
            "permission",
            "code=401",
            "code=403",
            "not-authorized",
            "not authorized",
            "unauthorized",
            "forbidden",
        ],
    )
}

fn is_not_found(lower: &str) -> bool {
    contains_any(lower, &["not found", "code=404", "status 404", "item-not-found"])
}

fn is_server_unavailable(lower: &str) -> bool {
    contains_any(
        lower,
        &[
            "server unavailable",
            "code=500",
            "code=502",
            "code=503",
            "code=504",
            "status 500",
            "status 502",
            "status 503",
            "internal-server-error",
            "service-unavailable",
        ],
    )
}

pub fn friendly_action_error(fallback: &str, raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if is_offline(&lower) {
        return "You're offline. Check your connection and try again.".to_owned();
    }
    if is_timeout(&lower) {
        return "This is taking too long. Check your connection and try again.".to_owned();
    }
    if is_rate_limit(&lower) {
        return "Too many requests right now. Please wait a moment and try again.".to_owned();
    }
    if is_permission(&lower) {
        return "You don't have permission to do that.".to_owned();
    }
    if is_not_found(&lower) {
        return "That item is no longer available.".to_owned();
    }
    if is_server_unavailable(&lower) {
        return "WhatsApp is temporarily unavailable. Please try again in a moment.".to_owned();
    }
    fallback.to_owned()
}

pub fn friendly_send_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if is_offline(&lower) {
        return "Couldn't send — you're offline. Tap Retry when reconnected.".to_owned();
    }
    if is_timeout(&lower) {
        return "Sending timed out. Tap Retry to try again.".to_owned();
    }
    friendly_action_error("Couldn't send this message. Tap Retry to try again.", raw)
}

pub fn friendly_disconnect_reason(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if contains_any(
        &lower,
        &[
            "logged out",
            "logout",
            "unlinked",
            "device removed",
            "removed from linked devices",
        ],
    ) {
        return "Logged out from your phone".to_owned();
    }
    if contains_any(
        &lower,
        &[
            "session expired",
            "invalid session",
            "session invalid",
            "session closed",
            "unregistered",
            "not registered",
            "no session",
        ],
    ) {
        return "Session expired. Please link your device again.".to_owned();
    }
    if contains_any(
        &lower,
        &["sqlite", "rusqlite", "database", "disk", "read-only file system"],
    ) {
        return "Couldn't open WhatsApp's local data. Restart the app and try again.".to_owned();
    }
    if is_timeout(&lower) {
        return "Connection timed out. Reconnecting…".to_owned();
    }
    if contains_any(
        &lower,
        &[
            "refused",
            "failed to connect",
            "could not connect",
            "unreachable",
            "no route",
            "dns",
            "resolve",
        ],
    ) {
        return "Couldn't connect to WhatsApp. Check your internet connection.".to_owned();
    }
    if is_offline(&lower)
        || contains_any(
            &lower,
            &["connection", "closed", "reset", "eof", "broken pipe", "channel closed"],
        )
    {
        return "Connection lost. Reconnecting…".to_owned();
    }
    "Couldn't connect to WhatsApp. Check your internet connection.".to_owned()
}

pub fn looks_technical(message: &str) -> bool {
    const MARKERS: &[&str] = &[
        "code=",
        "class=",
        "backoff=",
        "text=bad-request",
        "iq request",
        "server error response",
        "os error",
        "sqlite",
        "rusqlite",
        "signalprotocol",
        "decodeerror",
        "nosenderkeystate",
        "hyper::",
        "reqwest",
        "wacore",
        "protobuf",
        "error=",
        "(server code",
        "status 4",
        "status 5",
        "http 4",
        "http 5",
        ": err(",
        "panicked",
    ];
    let lower = message.to_ascii_lowercase();
    if MARKERS.iter().any(|marker| lower.contains(marker)) {
        return true;
    }
    message
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| token.eq_ignore_ascii_case("eof"))
}

pub fn sanitize_user_error(message: &str) -> String {
    if looks_technical(message) {
        friendly_action_error("Something went wrong. Please try again.", message)
    } else {
        message.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BAD_REQUEST: &str =
        "received a server error response: code=400, text=bad-request, class=None, backoff=None";

    #[test]
    fn bad_request_hides_protocol_details() {
        let send = friendly_send_error(BAD_REQUEST);
        assert_eq!(send, "Couldn't send this message. Tap Retry to try again.");
        let action = friendly_action_error("Couldn't do that. Try again.", BAD_REQUEST);
        assert_eq!(action, "Couldn't do that. Try again.");
        for message in [send, action] {
            assert!(!message.contains("code="));
            assert!(!message.contains("bad-request"));
            assert!(!message.contains("class="));
            assert!(!message.contains("backoff="));
        }
    }

    #[test]
    fn offline_and_timeout_errors_are_friendly() {
        assert_eq!(
            friendly_action_error("fallback", "Not connected to WhatsApp"),
            "You're offline. Check your connection and try again."
        );
        assert_eq!(
            friendly_action_error("fallback", "broken pipe while writing"),
            "You're offline. Check your connection and try again."
        );
        assert_eq!(
            friendly_send_error("Not connected to WhatsApp"),
            "Couldn't send — you're offline. Tap Retry when reconnected."
        );
        assert_eq!(
            friendly_action_error("fallback", "request timed out"),
            "This is taking too long. Check your connection and try again."
        );
        assert_eq!(
            friendly_send_error("request timed out"),
            "Sending timed out. Tap Retry to try again."
        );
    }

    #[test]
    fn server_and_auth_errors_are_friendly() {
        assert_eq!(
            friendly_action_error("fallback", "code=429 rate-overlimit"),
            "Too many requests right now. Please wait a moment and try again."
        );
        assert_eq!(
            friendly_action_error("fallback", "code=403 not-authorized"),
            "You don't have permission to do that."
        );
        assert_eq!(
            friendly_action_error("fallback", "code=404 item-not-found"),
            "That item is no longer available."
        );
        assert_eq!(
            friendly_action_error("fallback", "code=503 service-unavailable"),
            "WhatsApp is temporarily unavailable. Please try again in a moment."
        );
        assert_eq!(
            friendly_action_error("fallback", "code=500 internal-server-error"),
            "WhatsApp is temporarily unavailable. Please try again in a moment."
        );
    }

    #[test]
    fn storage_and_io_errors_are_friendly() {
        assert_eq!(
            friendly_action_error("fallback", "rusqlite: disk I/O error"),
            "fallback"
        );
        assert_eq!(
            sanitize_user_error("rusqlite: disk I/O error"),
            "Something went wrong. Please try again."
        );
        assert_eq!(
            sanitize_user_error("os error 2: No such file or directory"),
            "Something went wrong. Please try again."
        );
        assert_eq!(
            sanitize_user_error("SQLITE_ERROR: database is locked"),
            "Something went wrong. Please try again."
        );
        assert_eq!(
            friendly_disconnect_reason("sqlite: unable to open database file"),
            "Couldn't open WhatsApp's local data. Restart the app and try again."
        );
        assert_eq!(
            friendly_disconnect_reason("os error 104: Connection reset by peer"),
            "Connection lost. Reconnecting…"
        );
    }

    #[test]
    fn disconnect_reasons_are_clean() {
        assert_eq!(
            friendly_disconnect_reason("connection reset by peer"),
            "Connection lost. Reconnecting…"
        );
        assert_eq!(
            friendly_disconnect_reason("connection refused"),
            "Couldn't connect to WhatsApp. Check your internet connection."
        );
        assert_eq!(
            friendly_disconnect_reason("logged out"),
            "Logged out from your phone"
        );
        assert_eq!(
            friendly_disconnect_reason("session expired"),
            "Session expired. Please link your device again."
        );
    }

    #[test]
    fn technical_markers_are_detected() {
        for marker in [
            "code=400",
            "class=Warning",
            "backoff=2",
            "text=bad-request",
            "IQ request failed",
            "server error response",
            "os error 13",
            "SQLITE_BUSY",
            "rusqlite failure",
            "SignalProtocol error",
            "DecodeError",
            "NoSenderKeyState",
            "unexpected EOF",
            "hyper::Error",
            "reqwest error",
            "wacore failed",
            "protobuf decode",
            "error=boom",
            "failed (server code 500)",
            "status 403",
            "HTTP 500",
            "result: Err(bad)",
            "thread panicked",
        ] {
            assert!(looks_technical(marker), "{marker}");
        }
        for friendly in [
            "Enter a display name",
            "Stickers must be WebP images",
            "Not connected to WhatsApp",
            "Couldn't send this message. Tap Retry to try again.",
            "You're offline. Check your connection and try again.",
        ] {
            assert!(!looks_technical(friendly), "{friendly}");
        }
    }

    #[test]
    fn friendly_validation_messages_pass_through() {
        for message in [
            "Enter a display name",
            "Stickers must be WebP images",
            "Not connected to WhatsApp",
        ] {
            assert_eq!(sanitize_user_error(message), message);
        }
    }
}
