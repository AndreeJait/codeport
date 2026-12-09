//! Password hashing (argon2id) and the password policy.

use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use std::sync::LazyLock;

pub const MIN_LEN: usize = 12;
/// Upper bound so hashing cost stays predictable.
pub const MAX_LEN: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PolicyError {
    #[error("password must be at least {MIN_LEN} characters")]
    TooShort,
    #[error("password must be at most {MAX_LEN} characters")]
    TooLong,
    #[error("password is too common")]
    Common,
    #[error("password must not contain the username")]
    ContainsUsername,
}

impl PolicyError {
    /// Stable machine-readable code for API responses.
    pub fn code(&self) -> &'static str {
        match self {
            Self::TooShort => "password_too_short",
            Self::TooLong => "password_too_long",
            Self::Common => "password_too_common",
            Self::ContainsUsername => "password_contains_username",
        }
    }
}

static COMMON: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    include_str!("common-passwords.txt")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
});

/// Check a new password against the policy (DESIGN §3.3).
pub fn check_policy(password: &str, username: &str) -> Result<(), PolicyError> {
    let chars = password.chars().count();
    if chars < MIN_LEN {
        return Err(PolicyError::TooShort);
    }
    if chars > MAX_LEN {
        return Err(PolicyError::TooLong);
    }
    let lower = password.to_lowercase();
    if COMMON.contains(&lower.as_str()) || is_repetitive(&lower) {
        return Err(PolicyError::Common);
    }
    if username.chars().count() >= 3 && lower.contains(&username.to_lowercase()) {
        return Err(PolicyError::ContainsUsername);
    }
    Ok(())
}

/// One or two distinct characters, e.g. "aaaaaaaaaaaa" or "abababababab".
fn is_repetitive(s: &str) -> bool {
    let mut distinct: Vec<char> = s.chars().collect();
    distinct.sort_unstable();
    distinct.dedup();
    distinct.len() <= 2
}

/// Hash a password with argon2id (OWASP parameters: m=19 MiB, t=2, p=1).
/// CPU-heavy: call from a blocking thread.
pub fn hash(password: &str) -> String {
    let salt: [u8; 16] = crate::random_bytes();
    Argon2::default()
        .hash_password_with_salt(password.as_bytes(), &salt)
        .expect("argon2 with default params cannot fail for bounded input")
        .to_string()
}

/// Verify a password against a stored PHC hash. False on any mismatch or
/// malformed hash. CPU-heavy: call from a blocking thread.
pub fn verify(password: &str, phc: &str) -> bool {
    match PasswordHash::new(phc) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    }
}

/// Spend the same time as a real verification, for unknown usernames, so
/// response timing does not reveal which accounts exist.
pub fn verify_dummy(password: &str) {
    static DUMMY: LazyLock<String> = LazyLock::new(|| hash("codeport-dummy-password"));
    let _ = verify(password, &DUMMY);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_and_verify() {
        let h = hash("a long enough passphrase");
        assert!(h.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert!(verify("a long enough passphrase", &h));
        assert!(!verify("a long enough passphrasE", &h));
        assert!(!verify("anything", "not-a-hash"));
        // Fresh salt each time.
        assert_ne!(h, hash("a long enough passphrase"));
        verify_dummy("x");
    }

    #[test]
    fn policy() {
        assert_eq!(check_policy("short", "bob"), Err(PolicyError::TooShort));
        assert_eq!(
            check_policy(&"x1".repeat(200), "bob"),
            Err(PolicyError::TooLong)
        );
        assert_eq!(
            check_policy("Password1234", "bob"),
            Err(PolicyError::Common)
        );
        assert_eq!(
            check_policy("abababababab", "bob"),
            Err(PolicyError::Common)
        );
        assert_eq!(
            check_policy("alice-is-great-2026", "Alice"),
            Err(PolicyError::ContainsUsername)
        );
        assert_eq!(check_policy("tide pool otter 42", "alice"), Ok(()));
        // Length counts characters, not bytes.
        assert_eq!(
            check_policy("ééééééééééé", "bob"),
            Err(PolicyError::TooShort)
        );
    }
}
