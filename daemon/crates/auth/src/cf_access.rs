//! Optional Cloudflare Access verification (defense in depth, DESIGN §3.3).
//!
//! When Cloudflare Access protects the tunnel hostname, every request carries a
//! `Cf-Access-Jwt-Assertion` header: an RS256 JWT signed by the team's keys,
//! published at `https://<team>.cloudflareaccess.com/cdn-cgi/access/certs`.
//! The daemon checks signature, issuer, audience (the application's AUD tag)
//! and expiry, so a request that bypassed Cloudflare is rejected.

use jsonwebtoken::{Algorithm, DecodingKey, Validation, jwk::JwkSet};
use serde::Deserialize;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tokio::sync::RwLock;

pub const HEADER: &str = "cf-access-jwt-assertion";

/// Refetch keys at most this often when an unknown `kid` shows up.
const MIN_REFRESH: Duration = Duration::from_secs(60);
/// Refetch keys at least this often (Cloudflare rotates them).
const MAX_AGE: Duration = Duration::from_secs(6 * 3600);

#[derive(Debug, thiserror::Error)]
pub enum CfAccessError {
    #[error("missing Cloudflare Access token")]
    Missing,
    #[error("invalid Cloudflare Access token: {0}")]
    Invalid(String),
    #[error("could not fetch Cloudflare Access keys: {0}")]
    Keys(String),
}

/// Claims we use from the Access token.
#[derive(Debug, Clone, Deserialize)]
pub struct AccessClaims {
    #[serde(default)]
    pub email: Option<String>,
    pub sub: String,
}

#[derive(Default)]
struct Keys {
    by_kid: HashMap<String, DecodingKey>,
    fetched_at: Option<Instant>,
}

pub struct CfAccess {
    issuer: String,
    aud: String,
    certs_url: Option<String>,
    client: reqwest::Client,
    keys: RwLock<Keys>,
}

impl std::fmt::Debug for CfAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CfAccess")
            .field("issuer", &self.issuer)
            .field("aud", &self.aud)
            .finish_non_exhaustive()
    }
}

impl CfAccess {
    /// `team_domain` is e.g. `myteam.cloudflareaccess.com` (with or without `https://`).
    pub fn new(team_domain: &str, aud: &str) -> Self {
        let host = team_domain
            .trim()
            .trim_start_matches("https://")
            .trim_end_matches('/');
        let issuer = format!("https://{host}");
        Self {
            certs_url: Some(format!("{issuer}/cdn-cgi/access/certs")),
            issuer,
            aud: aud.trim().to_owned(),
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_default(),
            keys: RwLock::new(Keys::default()),
        }
    }

    /// For tests: fixed keys, never fetched.
    pub fn with_static_keys(issuer: &str, aud: &str, keys: HashMap<String, DecodingKey>) -> Self {
        Self {
            issuer: issuer.to_owned(),
            aud: aud.to_owned(),
            certs_url: None,
            client: reqwest::Client::new(),
            keys: RwLock::new(Keys {
                by_kid: keys,
                fetched_at: Some(Instant::now()),
            }),
        }
    }

    /// Verify the header value and return its claims.
    pub async fn verify(&self, token: Option<&str>) -> Result<AccessClaims, CfAccessError> {
        let token = token
            .filter(|t| !t.is_empty())
            .ok_or(CfAccessError::Missing)?;
        let header = jsonwebtoken::decode_header(token)
            .map_err(|e| CfAccessError::Invalid(e.to_string()))?;
        if header.alg != Algorithm::RS256 {
            return Err(CfAccessError::Invalid("unexpected algorithm".into()));
        }
        let kid = header
            .kid
            .ok_or_else(|| CfAccessError::Invalid("no key id".into()))?;
        let key = self.key(&kid).await?;

        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_audience(&[&self.aud]);
        validation.set_issuer(&[&self.issuer]);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        validation.leeway = 30;
        jsonwebtoken::decode::<AccessClaims>(token, &key, &validation)
            .map(|d| d.claims)
            .map_err(|e| CfAccessError::Invalid(e.to_string()))
    }

    async fn key(&self, kid: &str) -> Result<DecodingKey, CfAccessError> {
        {
            let keys = self.keys.read().await;
            let fresh = keys.fetched_at.is_some_and(|t| t.elapsed() < MAX_AGE);
            if let Some(k) = keys.by_kid.get(kid)
                && (fresh || self.certs_url.is_none())
            {
                return Ok(k.clone());
            }
            let recently = keys.fetched_at.is_some_and(|t| t.elapsed() < MIN_REFRESH);
            if recently || self.certs_url.is_none() {
                return keys
                    .by_kid
                    .get(kid)
                    .cloned()
                    .ok_or_else(|| CfAccessError::Invalid("unknown key id".into()));
            }
        }
        self.refresh().await?;
        self.keys
            .read()
            .await
            .by_kid
            .get(kid)
            .cloned()
            .ok_or_else(|| CfAccessError::Invalid("unknown key id".into()))
    }

    async fn refresh(&self) -> Result<(), CfAccessError> {
        let Some(url) = &self.certs_url else {
            return Ok(());
        };
        let mut keys = self.keys.write().await;
        if keys.fetched_at.is_some_and(|t| t.elapsed() < MIN_REFRESH) {
            return Ok(()); // another request refreshed meanwhile
        }
        // Record the attempt first so a failing endpoint is not hammered.
        keys.fetched_at = Some(Instant::now());
        let set: JwkSet = self
            .client
            .get(url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| CfAccessError::Keys(e.to_string()))?
            .json()
            .await
            .map_err(|e| CfAccessError::Keys(e.to_string()))?;
        let by_kid: HashMap<_, _> = set
            .keys
            .iter()
            .filter_map(|jwk| {
                let kid = jwk.common.key_id.clone()?;
                DecodingKey::from_jwk(jwk).ok().map(|k| (kid, k))
            })
            .collect();
        tracing::info!(keys = by_kid.len(), "fetched Cloudflare Access keys");
        keys.by_kid = by_kid;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jsonwebtoken::{EncodingKey, Header};
    use serde::Serialize;

    const PEM: &str = include_str!("../tests/fixtures/cf-access-test-key.pem");
    const N: &str = include_str!("../tests/fixtures/cf-access-test-key.n");
    const ISS: &str = "https://team.cloudflareaccess.com";

    #[derive(Serialize)]
    struct Claims<'a> {
        sub: &'a str,
        email: &'a str,
        iss: &'a str,
        aud: Vec<&'a str>,
        exp: u64,
    }

    fn now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    fn token(kid: &str, iss: &str, aud: &str, exp: u64) -> String {
        let mut h = Header::new(Algorithm::RS256);
        h.kid = Some(kid.into());
        let claims = Claims {
            sub: "user-1",
            email: "someone@example.com",
            iss,
            aud: vec![aud],
            exp,
        };
        jsonwebtoken::encode(
            &h,
            &claims,
            &EncodingKey::from_rsa_pem(PEM.as_bytes()).unwrap(),
        )
        .unwrap()
    }

    fn verifier() -> CfAccess {
        let key = DecodingKey::from_rsa_components(N.trim(), "AQAB").unwrap();
        CfAccess::with_static_keys(ISS, "aud-tag", HashMap::from([("k1".to_owned(), key)]))
    }

    #[tokio::test]
    async fn accepts_valid_token() {
        let t = token("k1", ISS, "aud-tag", now() + 300);
        let c = verifier().verify(Some(&t)).await.unwrap();
        assert_eq!(c.sub, "user-1");
        assert_eq!(c.email.as_deref(), Some("someone@example.com"));
    }

    #[tokio::test]
    async fn rejects_bad_tokens() {
        let v = verifier();
        let exp = now() + 300;
        assert!(matches!(v.verify(None).await, Err(CfAccessError::Missing)));
        for bad in [
            token("k1", ISS, "other-aud", exp),
            token("k1", "https://evil.cloudflareaccess.com", "aud-tag", exp),
            token("k1", ISS, "aud-tag", now() - 3600),
            token("unknown", ISS, "aud-tag", exp),
            "not.a.jwt".to_owned(),
        ] {
            assert!(
                matches!(v.verify(Some(&bad)).await, Err(CfAccessError::Invalid(_))),
                "{bad}"
            );
        }
        // Tampered payload.
        let good = token("k1", ISS, "aud-tag", exp);
        let mut parts: Vec<&str> = good.split('.').collect();
        let other = token("k1", ISS, "aud-tag", exp + 1);
        parts[1] = other.split('.').nth(1).unwrap();
        assert!(v.verify(Some(&parts.join("."))).await.is_err());
    }

    #[test]
    fn derives_issuer_and_certs_url() {
        let v = CfAccess::new("https://team.cloudflareaccess.com/", "x");
        assert_eq!(v.issuer, ISS);
        assert_eq!(
            v.certs_url.as_deref(),
            Some("https://team.cloudflareaccess.com/cdn-cgi/access/certs")
        );
    }
}
