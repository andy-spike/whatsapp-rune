use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const MAX_LOG_BYTES: u64 = 1024 * 1024;
const MIN_PRIVATE_DIGITS: usize = 7;
const MIN_ID_LEN: usize = 16;

fn is_boundary(ch: char) -> bool {
    ch.is_whitespace() || "\"'`()[]{}<>,;=".contains(ch)
}

fn is_url_end(ch: char) -> bool {
    ch.is_whitespace() || "\"'`)]}<>".contains(ch)
}

fn is_timestamp(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() >= 20
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes.ends_with(b"Z")
        && token
            .chars()
            .all(|ch| ch.is_ascii_digit() || "-:.TZ".contains(ch))
}

fn is_opaque_id(token: &str) -> bool {
    let token = token.trim_matches(|ch: char| ch.is_ascii_punctuation());
    token.len() >= MIN_ID_LEN
        && token.chars().any(|ch| ch.is_ascii_digit())
        && token
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "-_+/".contains(ch))
}

fn is_pairing_code(token: &str) -> bool {
    let token = token.trim_matches(|ch: char| ch.is_ascii_punctuation());
    let bytes = token.as_bytes();
    bytes.len() == 9
        && bytes[4] == b'-'
        && bytes[..4]
            .iter()
            .chain(&bytes[5..])
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

fn redact_token(token: &str) -> &str {
    if token.contains("://") {
        "<url>"
    } else if token.contains('@') || is_opaque_id(token) {
        "<id>"
    } else if is_pairing_code(token) {
        "<code>"
    } else {
        token
    }
}

fn path_len(text: &str) -> usize {
    let mut from = 0;
    while let Some(offset) = text[from..].find([' ', '\n', '"']) {
        let at = from + offset;
        let rest = &text[at..];
        if !rest.starts_with(' ') {
            return at;
        }
        let word = rest[1..].split(' ').next().unwrap_or("");
        let key = word.split_once('=').map(|(key, _)| key);
        if key.is_some_and(|key| {
            !key.is_empty()
                && key
                    .chars()
                    .all(|ch| ch.is_ascii_lowercase() || "_.".contains(ch))
        }) {
            return at;
        }
        from = at + 1;
    }
    text.len()
}

fn redact_words(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        if is_boundary(first) {
            out.push(first);
            rest = &rest[first.len_utf8()..];
            continue;
        }
        if rest.starts_with('/') || rest.starts_with("~/") || rest.starts_with("file:///") {
            out.push_str("<path>");
            rest = &rest[path_len(rest)..];
            continue;
        }
        let word = rest.find(is_boundary).unwrap_or(rest.len());
        let end = if rest[..word].contains("://") {
            rest.find(is_url_end).unwrap_or(rest.len())
        } else {
            word
        };
        out.push_str(redact_token(&rest[..end]));
        rest = &rest[end..];
    }
    out
}

fn redact_numbers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        if !first.is_ascii_digit() && first != '+' {
            out.push(first);
            rest = &rest[first.len_utf8()..];
            continue;
        }
        let run = rest
            .find(|ch: char| !ch.is_ascii_digit() && !" +-().".contains(ch))
            .unwrap_or(rest.len());
        let end = rest[..run]
            .rfind(|ch: char| ch.is_ascii_digit())
            .map_or(1, |last| last + 1);
        let candidate = &rest[..end];
        let digits = candidate.chars().filter(char::is_ascii_digit).count();
        if digits >= MIN_PRIVATE_DIGITS {
            out.push_str("<number>");
        } else {
            out.push_str(candidate);
        }
        rest = &rest[end..];
    }
    out
}

pub fn redact(line: &str) -> String {
    let (stamp, message) = match line.split_once(' ') {
        Some((first, rest)) if is_timestamp(first) => (Some(first), rest),
        _ => (None, line),
    };
    let message = redact_numbers(&redact_words(message));
    match stamp {
        Some(stamp) => format!("{stamp} {message}"),
        None => message,
    }
}

pub struct RedactedLog {
    path: PathBuf,
    file: File,
    written: u64,
}

fn open_log(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
}

impl RedactedLog {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = open_log(path)?;
        let written = file.metadata()?.len();
        Ok(Self {
            path: path.to_path_buf(),
            file,
            written,
        })
    }

    pub fn previous_path(path: &Path) -> PathBuf {
        path.with_extension("old.log")
    }

    fn rotate(&mut self) -> io::Result<()> {
        fs::rename(&self.path, Self::previous_path(&self.path))?;
        self.file = open_log(&self.path)?;
        self.written = 0;
        Ok(())
    }
}

impl Write for RedactedLog {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let line = redact(&String::from_utf8_lossy(bytes));
        let len = line.len() as u64;
        if self.written > 0 && self.written + len > MAX_LOG_BYTES {
            self.rotate()?;
        }
        self.file.write_all(line.as_bytes())?;
        self.written += len;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod tests_ronda13 {
    use super::redact;

    #[test]
    fn pairing_codes_are_redacted_without_breaking_ordinary_words() {
        let cases = [
            ("pairing code=AB12-CD34 sent", "pairing code=<code> sent"),
            ("enter (WXYZ-1234) on phone", "enter (<code>) on phone"),
            ("got code ABCD-EFGH.", "got code <code>"),
            ("digits 1234-5678 ready", "digits <code> ready"),
        ];
        for (input, expected) in cases {
            assert_eq!(redact(input), expected);
        }
        for line in [
            "opened read-only handle",
            "invalid file-name error",
            "state=Info-Warn count=2",
            "edition Rust-2024 ok",
            "level=warn-1234 active",
        ] {
            assert_eq!(redact(line), line);
        }
    }
}
