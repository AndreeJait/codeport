//! TOTP (RFC 6238): SHA-1, 6 digits, 30-second steps, as every authenticator app expects.

use subtle::ConstantTimeEq;
use totp_rs::{Algorithm, TOTP};

pub const STEP_SECS: u64 = 30;
const DIGITS: usize = 6;
/// Accept codes from one step before and after, for clock drift.
const SKEW: i64 = 1;

/// A new 160-bit TOTP secret.
pub fn new_secret() -> Vec<u8> {
    crate::random_bytes::<20>().to_vec()
}

fn totp(secret: &[u8], issuer: &str, account: &str) -> Result<TOTP, totp_rs::TotpUrlError> {
    TOTP::new(
        Algorithm::SHA1,
        DIGITS,
        0, // skew is handled in `verify`, which also reports the matched step
        STEP_SECS,
        secret.to_vec(),
        Some(issuer.to_owned()),
        account.to_owned(),
    )
}

/// `otpauth://` URI for authenticator apps. `account` must not contain ':'.
pub fn otpauth_uri(secret: &[u8], issuer: &str, account: &str) -> Option<String> {
    totp(secret, issuer, account).ok().map(|t| t.get_url())
}

/// The secret as base32, for manual entry.
pub fn secret_base32(secret: &[u8]) -> String {
    totp_rs::Secret::Raw(secret.to_vec())
        .to_encoded()
        .to_string()
}

/// Check `code` at unix time `now`. Returns the matching time step, which the
/// caller must store and require to increase (replay protection).
pub fn verify(secret: &[u8], code: &str, now: u64) -> Option<i64> {
    let code = code.trim().replace(' ', "");
    if code.len() != DIGITS || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let t = totp(secret, "codeport", "user").ok()?;
    let current = i64::try_from(now / STEP_SECS).ok()?;
    let mut found = None;
    for step in (current - SKEW)..=(current + SKEW) {
        let Ok(at) = u64::try_from(step) else {
            continue;
        };
        let expected = t.generate(at * STEP_SECS);
        if bool::from(expected.as_bytes().ct_eq(code.as_bytes())) && found.is_none() {
            found = Some(step);
        }
    }
    found
}

/// Render a QR code for `data` as an SVG document.
pub fn qr_svg(data: &str) -> Option<String> {
    let code = qrcode::QrCode::new(data.as_bytes()).ok()?;
    Some(
        code.render::<qrcode::render::svg::Color>()
            .min_dimensions(200, 200)
            .quiet_zone(true)
            .build(),
    )
}

/// The code for `secret` at unix time `at` (for tests and tooling).
pub fn code_at(secret: &[u8], at: u64) -> Option<String> {
    totp(secret, "codeport", "user")
        .ok()
        .map(|t| t.generate(at))
}

/// Decode a base32 secret as shown to users.
pub fn secret_from_base32(s: &str) -> Option<Vec<u8>> {
    totp_rs::Secret::Encoded(s.to_owned()).to_bytes().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 6238 Appendix B test secret (SHA-1).
    const RFC_SECRET: &[u8] = b"12345678901234567890";

    #[test]
    fn rfc6238_vectors() {
        // 8-digit vectors 94287082 / 07081804 → last 6 digits.
        assert_eq!(verify(RFC_SECRET, "287082", 59), Some(1));
        assert_eq!(
            verify(RFC_SECRET, "081804", 1_111_111_109),
            Some(37_037_036)
        );
    }

    #[test]
    fn skew_and_rejects() {
        let secret = new_secret();
        let t = totp(&secret, "codeport", "u").unwrap();
        let now = 1_700_000_000u64;
        let prev = t.generate(now - STEP_SECS);
        assert_eq!(
            verify(&secret, &prev, now),
            Some(i64::try_from(now / STEP_SECS).unwrap() - 1)
        );
        let old = t.generate(now - 3 * STEP_SECS);
        assert_eq!(verify(&secret, &old, now), None);
        assert_eq!(verify(&secret, "12345", now), None);
        assert_eq!(verify(&secret, "abcdef", now), None);
    }

    #[test]
    fn uri_and_qr() {
        let s = new_secret();
        let uri = otpauth_uri(&s, "Codeport", "alice").unwrap();
        assert!(uri.starts_with("otpauth://totp/Codeport:alice?"));
        assert!(uri.contains(&format!("secret={}", secret_base32(&s))));
        assert!(qr_svg(&uri).unwrap().contains("<svg"));
    }
}
