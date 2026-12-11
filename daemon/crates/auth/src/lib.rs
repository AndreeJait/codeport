//! Authentication primitives: password hashing and policy, session tokens,
//! TOTP 2FA, recovery codes, at-rest encryption of secrets and Cloudflare
//! Access JWT verification. No I/O except loading the key file and JWKS.

pub mod cf_access;
pub mod password;
pub mod secretbox;
pub mod token;
pub mod totp;
pub mod webpush;

/// Fill a buffer from the OS random number generator.
///
/// # Panics
/// If the OS RNG is unavailable: nothing secure can be done without it.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    getrandom::fill(&mut buf).expect("OS random number generator unavailable");
    buf
}
