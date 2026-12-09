//! Random tokens: session tokens, temporary passwords and recovery codes.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};

/// A new 256-bit session token, URL-safe base64. Only its hash is stored.
pub fn new_session_token() -> String {
    URL_SAFE_NO_PAD.encode(crate::random_bytes::<32>())
}

/// SHA-256 of a high-entropy token (session token or recovery code).
/// A fast hash is enough here: the inputs are random, not user-chosen.
pub fn hash_token(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// Unambiguous alphabet (no 0/O, 1/l/I).
const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";

fn random_chars(n: usize) -> String {
    // Rejection sampling keeps the distribution uniform.
    let limit = 256 - (256 % ALPHABET.len());
    let mut out = String::with_capacity(n);
    while out.len() < n {
        for b in crate::random_bytes::<64>() {
            if (b as usize) < limit && out.len() < n {
                out.push(ALPHABET[b as usize % ALPHABET.len()] as char);
            }
        }
    }
    out
}

/// A temporary password for new users and admin resets (~99 bits).
/// Grouped for readability: `xxxxx-xxxxx-xxxxx-xxxxx`.
pub fn temporary_password() -> String {
    group(&random_chars(20), 5)
}

/// Number of recovery codes issued when 2FA is enabled.
pub const RECOVERY_CODES: usize = 10;

/// A set of one-time recovery codes (`xxxx-xxxx-xxxx`, ~59 bits each).
pub fn recovery_codes() -> Vec<String> {
    (0..RECOVERY_CODES)
        .map(|_| group(&random_chars(12), 4))
        .collect()
}

/// Normalize user input of a recovery code: lowercase, no spaces or dashes.
pub fn normalize_code(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn group(s: &str, size: usize) -> String {
    s.as_bytes()
        .chunks(size)
        .map(|c| std::str::from_utf8(c).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_tokens_are_random_and_hashable() {
        let a = new_session_token();
        assert_eq!(a.len(), 43);
        assert_ne!(a, new_session_token());
        assert_eq!(hash_token(&a), hash_token(&a));
        assert_eq!(hash_token(&a).len(), 32);
    }

    #[test]
    fn readable_codes() {
        let p = temporary_password();
        assert_eq!(p.len(), 23);
        assert_eq!(p.matches('-').count(), 3);
        let codes = recovery_codes();
        assert_eq!(codes.len(), RECOVERY_CODES);
        assert!(codes.iter().all(|c| c.len() == 14));
        assert_eq!(normalize_code(" ABCD-efgh 2345 "), "abcdefgh2345");
        // Normalized code hashes match the stored form.
        let c = &codes[0];
        assert_eq!(
            hash_token(&normalize_code(&c.to_uppercase())),
            hash_token(&normalize_code(c))
        );
    }
}
