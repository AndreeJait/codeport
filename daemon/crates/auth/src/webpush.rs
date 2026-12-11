//! Web Push (RFC 8030) with message encryption (RFC 8291, `aes128gcm`) and
//! VAPID authentication (RFC 8292). The browser gives us an endpoint on its
//! push service plus a public key and an auth secret; we encrypt the payload so
//! only that browser can read it, sign a short-lived JWT with our VAPID key and
//! POST the result to the endpoint.

use aes_gcm::{Aes128Gcm, KeyInit, aead::Aead};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use hkdf::Hkdf;
use p256::{
    PublicKey, SecretKey,
    ecdsa::{Signature, SigningKey, signature::Signer},
    elliptic_curve::sec1::ToSec1Point,
};
use sha2::Sha256;
use std::time::Duration;

/// Record size we declare (one record carries the whole message).
const RECORD_SIZE: u32 = 4096;
/// Largest payload we send: push services must accept 4096-byte bodies, and
/// our header (86 bytes), the padding delimiter and the AES-GCM tag take the rest.
pub const MAX_PAYLOAD: usize = 3800;
/// Push services Codeport sends to without extra configuration. Matched
/// against the endpoint's host exactly or as a parent domain.
pub const DEFAULT_PUSH_HOSTS: &[&str] = &[
    "fcm.googleapis.com",                // Chrome, Edge on Android, Brave, Opera
    "updates.push.services.mozilla.com", // Firefox
    "push.apple.com",                    // Safari, iOS home-screen apps
    "notify.windows.com",                // Edge on Windows
];

#[derive(Debug, thiserror::Error)]
pub enum WebPushError {
    #[error("invalid browser key")]
    BadKey,
    #[error("payload too large")]
    TooLarge,
    #[error("invalid push endpoint")]
    BadEndpoint,
}

/// The server's VAPID key pair (P-256).
#[derive(Clone)]
pub struct VapidKey {
    secret: SecretKey,
}

impl std::fmt::Debug for VapidKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VapidKey(..)")
    }
}

fn random_secret() -> SecretKey {
    loop {
        // A random 32-byte string is a valid scalar with overwhelming probability.
        if let Ok(k) = SecretKey::from_slice(&crate::random_bytes::<32>()) {
            return k;
        }
    }
}

fn uncompressed(key: &PublicKey) -> Vec<u8> {
    key.to_sec1_point(false).as_bytes().to_vec()
}

impl VapidKey {
    pub fn generate() -> Self {
        Self {
            secret: random_secret(),
        }
    }

    pub fn from_bytes(raw: &[u8]) -> Result<Self, WebPushError> {
        Ok(Self {
            secret: SecretKey::from_slice(raw).map_err(|_| WebPushError::BadKey)?,
        })
    }

    /// The private scalar, for storing (sealed) and reloading.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.secret.to_bytes().to_vec()
    }

    /// The public key as browsers want it for `applicationServerKey`:
    /// base64url of the uncompressed point.
    pub fn public_key(&self) -> String {
        B64.encode(uncompressed(&self.secret.public_key()))
    }

    /// An ES256 JWT for one push service origin (RFC 8292 §2).
    fn jwt(&self, audience: &str, subject: &str, expires: i64) -> String {
        let header = B64.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
        let claims = B64.encode(
            serde_json::json!({ "aud": audience, "exp": expires, "sub": subject }).to_string(),
        );
        let input = format!("{header}.{claims}");
        let sig: Signature = SigningKey::from(&self.secret).sign(input.as_bytes());
        format!("{input}.{}", B64.encode(sig.to_bytes()))
    }
}

/// Encrypt `payload` for a browser (RFC 8291 §3, one `aes128gcm` record).
/// `p256dh` and `auth` are the subscription's raw (decoded) keys.
pub fn encrypt(p256dh: &[u8], auth: &[u8], payload: &[u8]) -> Result<Vec<u8>, WebPushError> {
    let salt = crate::random_bytes::<16>();
    encrypt_with(&random_secret(), salt, p256dh, auth, payload)
}

fn encrypt_with(
    as_secret: &SecretKey,
    salt: [u8; 16],
    p256dh: &[u8],
    auth: &[u8],
    payload: &[u8],
) -> Result<Vec<u8>, WebPushError> {
    if payload.len() > MAX_PAYLOAD {
        return Err(WebPushError::TooLarge);
    }
    if auth.len() != 16 {
        return Err(WebPushError::BadKey);
    }
    let ua_public = PublicKey::from_sec1_bytes(p256dh).map_err(|_| WebPushError::BadKey)?;
    let ua_bytes = uncompressed(&ua_public);
    let as_bytes = uncompressed(&as_secret.public_key());

    let shared = p256::ecdh::diffie_hellman(as_secret.to_nonzero_scalar(), ua_public.as_affine());

    // IKM = HKDF(salt = auth, ikm = ECDH, info = "WebPush: info\0" || ua || as)
    let mut info = Vec::with_capacity(14 + 65 + 65);
    info.extend_from_slice(b"WebPush: info\0");
    info.extend_from_slice(&ua_bytes);
    info.extend_from_slice(&as_bytes);
    let mut ikm = [0u8; 32];
    Hkdf::<Sha256>::new(Some(auth), shared.raw_secret_bytes())
        .expand(&info, &mut ikm)
        .map_err(|_| WebPushError::BadKey)?;

    // CEK and nonce from (salt, IKM) (RFC 8188 §2.2, §2.3).
    let hk = Hkdf::<Sha256>::new(Some(&salt), &ikm);
    let mut cek = [0u8; 16];
    let mut nonce = [0u8; 12];
    hk.expand(b"Content-Encoding: aes128gcm\0", &mut cek)
        .and_then(|()| hk.expand(b"Content-Encoding: nonce\0", &mut nonce))
        .map_err(|_| WebPushError::BadKey)?;

    // The last (only) record ends with the 0x02 delimiter; no extra padding.
    let mut plain = Vec::with_capacity(payload.len() + 1);
    plain.extend_from_slice(payload);
    plain.push(2);
    let cipher = Aes128Gcm::new_from_slice(&cek).map_err(|_| WebPushError::BadKey)?;
    let sealed = cipher
        .encrypt(&nonce.into(), plain.as_slice())
        .map_err(|_| WebPushError::BadKey)?;

    let mut body = Vec::with_capacity(16 + 4 + 1 + 65 + sealed.len());
    body.extend_from_slice(&salt);
    body.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    body.push(65);
    body.extend_from_slice(&as_bytes);
    body.extend_from_slice(&sealed);
    Ok(body)
}

/// Whether Codeport may POST to this endpoint: HTTPS on the default port, to a
/// known push service (`DEFAULT_PUSH_HOSTS`) or one the admin added. This keeps
/// a signed-in user from making the daemon send requests to arbitrary hosts.
pub fn endpoint_allowed(endpoint: &str, extra_hosts: &[String]) -> bool {
    let Ok(url) = reqwest::Url::parse(endpoint) else {
        return false;
    };
    if url.scheme() != "https" || url.port().is_some() || !url.username().is_empty() {
        return false;
    }
    let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    let ok = |allowed: &str| {
        let allowed = allowed.trim().trim_start_matches('.').to_ascii_lowercase();
        !allowed.is_empty()
            && (host == allowed
                || host
                    .strip_suffix(&allowed)
                    .is_some_and(|rest| rest.ends_with('.')))
    };
    DEFAULT_PUSH_HOSTS.iter().any(|h| ok(h)) || extra_hosts.iter().any(|h| ok(h))
}

/// A browser's subscription, keys still base64url-encoded as the browser gave them.
#[derive(Debug, Clone, Copy)]
pub struct Target<'a> {
    pub endpoint: &'a str,
    pub p256dh: &'a str,
    pub auth: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Urgency {
    Normal,
    High,
}

/// One notification to deliver.
#[derive(Debug, Clone, Copy)]
pub struct Message<'a> {
    pub payload: &'a [u8],
    /// How long the push service keeps it for an offline device.
    pub ttl: Duration,
    pub urgency: Urgency,
    /// Replaces an undelivered message with the same topic (≤ 32 base64url chars).
    pub topic: Option<&'a str>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Delivered,
    /// The subscription no longer exists (404/410): forget it.
    Gone,
    /// Anything else; the text is safe to log.
    Failed(String),
}

/// Sends Web Push messages with one VAPID identity.
#[derive(Debug, Clone)]
pub struct Sender {
    client: reqwest::Client,
    key: VapidKey,
    subject: String,
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

impl Sender {
    /// `subject` is the VAPID contact: a `mailto:` or `https:` URL.
    pub fn new(key: VapidKey, subject: String) -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_default();
        Self {
            client,
            key,
            subject,
        }
    }

    pub fn public_key(&self) -> String {
        self.key.public_key()
    }

    /// Encrypt and deliver one message. The caller checks `endpoint_allowed`
    /// when the subscription is stored.
    pub async fn send(&self, to: Target<'_>, msg: &Message<'_>) -> Outcome {
        let (Ok(p256dh), Ok(auth)) = (
            B64.decode(to.p256dh.trim_end_matches('=')),
            B64.decode(to.auth.trim_end_matches('=')),
        ) else {
            return Outcome::Gone; // unusable keys: drop the subscription
        };
        let body = match encrypt(&p256dh, &auth, msg.payload) {
            Ok(b) => b,
            Err(WebPushError::TooLarge) => return Outcome::Failed("payload too large".into()),
            Err(_) => return Outcome::Gone,
        };
        let Ok(url) = reqwest::Url::parse(to.endpoint) else {
            return Outcome::Gone;
        };
        let audience = url.origin().ascii_serialization();
        let jwt = self
            .key
            .jwt(&audience, &self.subject, now_secs() + 12 * 3600);
        let mut req = self
            .client
            .post(url)
            .header("TTL", msg.ttl.as_secs().to_string())
            .header("Content-Encoding", "aes128gcm")
            .header("Content-Type", "application/octet-stream")
            .header(
                "Urgency",
                match msg.urgency {
                    Urgency::Normal => "normal",
                    Urgency::High => "high",
                },
            )
            .header(
                "Authorization",
                format!("vapid t={jwt}, k={}", self.key.public_key()),
            )
            .body(body);
        if let Some(topic) = msg.topic {
            req = req.header("Topic", topic);
        }
        match req.send().await {
            Ok(r) if r.status().is_success() => Outcome::Delivered,
            Ok(r) if matches!(r.status().as_u16(), 404 | 410) => Outcome::Gone,
            Ok(r) => {
                let status = r.status().as_u16();
                let text: String = r
                    .text()
                    .await
                    .unwrap_or_default()
                    .chars()
                    .take(200)
                    .collect();
                Outcome::Failed(format!("push service answered {status}: {text}"))
            }
            Err(e) => Outcome::Failed(format!("push service unreachable: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(s: &str) -> Vec<u8> {
        B64.decode(s).unwrap()
    }

    /// The worked example in RFC 8291 Appendix A.
    #[test]
    fn rfc8291_example() {
        let as_secret =
            SecretKey::from_slice(&b64("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw")).unwrap();
        assert_eq!(
            B64.encode(uncompressed(&as_secret.public_key())),
            "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"
        );
        let salt: [u8; 16] = b64("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap();
        let body = encrypt_with(
            &as_secret,
            salt,
            &b64("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"),
            &b64("BTBZMqHH6r4Tts7J_aSIgg"),
            b"When I grow up, I want to be a watermelon",
        )
        .unwrap();
        assert_eq!(
            B64.encode(body),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
    }

    #[test]
    fn rejects_bad_input() {
        let k = VapidKey::generate();
        let ua = uncompressed(&random_secret().public_key());
        assert!(matches!(
            encrypt(&ua, &[0; 16], &vec![0; MAX_PAYLOAD + 1]),
            Err(WebPushError::TooLarge)
        ));
        assert!(matches!(
            encrypt(&ua, &[0; 8], b"x"),
            Err(WebPushError::BadKey)
        ));
        assert!(matches!(
            encrypt(&[4; 65], &[0; 16], b"x"),
            Err(WebPushError::BadKey)
        ));
        // Keys survive a round trip through storage.
        let again = VapidKey::from_bytes(&k.to_bytes()).unwrap();
        assert_eq!(again.public_key(), k.public_key());
        assert_eq!(b64(&k.public_key()).len(), 65);
    }

    #[test]
    fn vapid_jwt_verifies() {
        use p256::ecdsa::{VerifyingKey, signature::Verifier};
        let k = VapidKey::generate();
        let jwt = k.jwt(
            "https://fcm.googleapis.com",
            "mailto:ops@example.com",
            1_900_000_000,
        );
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);
        let claims: serde_json::Value = serde_json::from_slice(&b64(parts[1])).unwrap();
        assert_eq!(claims["aud"], "https://fcm.googleapis.com");
        assert_eq!(claims["exp"], 1_900_000_000);
        let sig = Signature::from_slice(&b64(parts[2])).unwrap();
        let vk = VerifyingKey::from_sec1_bytes(&b64(&k.public_key())).unwrap();
        vk.verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &sig)
            .unwrap();
    }

    #[test]
    fn only_known_push_services() {
        let none: &[String] = &[];
        for ok in [
            "https://fcm.googleapis.com/fcm/send/abc",
            "https://updates.push.services.mozilla.com/wpush/v2/abc",
            "https://web.push.apple.com/QGx",
            "https://wns2-par02p.notify.windows.com/w/?token=x",
        ] {
            assert!(endpoint_allowed(ok, none), "{ok}");
        }
        for bad in [
            "http://fcm.googleapis.com/fcm/send/abc",
            "https://fcm.googleapis.com:8443/x",
            "https://evilfcm.googleapis.com.example/x",
            "https://notpush.apple.com.evil.example/x",
            "https://user@fcm.googleapis.com/x",
            "https://127.0.0.1/x",
            "https://daemon/x",
            "not a url",
        ] {
            assert!(!endpoint_allowed(bad, none), "{bad}");
        }
        assert!(endpoint_allowed(
            "https://push.example.org/x",
            &["push.example.org".to_owned()]
        ));
    }
}
