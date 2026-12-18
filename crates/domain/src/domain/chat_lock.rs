use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

static PASSCODE_SALT_COUNTER: AtomicU64 = AtomicU64::new(0);

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn new_chat_lock_salt() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let counter = PASSCODE_SALT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut hasher = Sha256::new();
    hasher.update(b"chat-lock-salt:");
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(counter.to_le_bytes());
    hex_encode(&hasher.finalize())
}

pub fn hash_chat_lock_passcode(passcode: &str, salt: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"chat-lock-passcode:");
    hasher.update((salt.len() as u64).to_le_bytes());
    hasher.update(salt.as_bytes());
    hasher.update((passcode.len() as u64).to_le_bytes());
    hasher.update(passcode.as_bytes());
    hex_encode(&hasher.finalize())
}

pub fn make_chat_lock_passcode(passcode: &str) -> (String, String) {
    let salt = new_chat_lock_salt();
    let hash = hash_chat_lock_passcode(passcode, &salt);
    (hash, salt)
}

pub fn verify_chat_lock_passcode(passcode: &str, hash: &str, salt: &str) -> bool {
    let candidate = hash_chat_lock_passcode(passcode, salt);
    let (a, b) = (candidate.as_bytes(), hash.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
