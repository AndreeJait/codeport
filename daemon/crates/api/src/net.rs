//! Request guard for `/api/*`: client IP, Cloudflare Access, rate limiting,
//! CSRF (Origin) checks and security headers.

use crate::{config::TrustProxy, error::ApiError, state::AppState};
use axum::{
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, HeaderValue, Method, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use codeport_auth::cf_access;
use std::net::{IpAddr, SocketAddr};

/// The client's IP as far as we can trust it. Stored in request extensions.
#[derive(Debug, Clone, Default)]
pub struct ClientIp(pub Option<String>);

impl ClientIp {
    pub fn as_deref(&self) -> Option<&str> {
        self.0.as_deref()
    }
}

/// Resolve the client IP according to `TRUST_PROXY`. Header values must parse
/// as an IP address; anything else is ignored.
pub fn client_ip(
    trust: TrustProxy,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
) -> Option<String> {
    let header_ip = |name: &str, first: bool| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| if first { v.split(',').next() } else { Some(v) })
            .and_then(|v| v.trim().parse::<IpAddr>().ok())
            .map(|ip| ip.to_string())
    };
    let from_header = match trust {
        TrustProxy::None => None,
        TrustProxy::Cloudflare => header_ip("cf-connecting-ip", false),
        TrustProxy::XForwardedFor => header_ip("x-forwarded-for", true),
    };
    from_header.or_else(|| peer.map(|p| p.ip().to_string()))
}

fn is_mutating(m: &Method) -> bool {
    !matches!(*m, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// CSRF defense for state-changing requests: a browser always sends `Origin`
/// on cross-origin (and same-origin) POSTs, so a mismatch means another site
/// is driving the user's browser. Accepted origins: `PUBLIC_URL`, or the host
/// the request was sent to (forwarded by the web proxy). Requests without
/// `Origin` come from non-browser clients and cannot carry a victim's cookies
/// cross-site; `Sec-Fetch-Site` still rejects cross-site ones.
///
/// With `strict` (public mode) only `PUBLIC_URL` is accepted: the request host
/// is not compared, so no other hostname that reaches the server can pass.
pub fn origin_allowed(public_origin: Option<&str>, strict: bool, headers: &HeaderMap) -> bool {
    let get = |n: &str| headers.get(n).and_then(|v| v.to_str().ok());
    match get("origin") {
        Some("null") => false,
        Some(origin) => {
            let origin = origin.trim_end_matches('/').to_ascii_lowercase();
            if public_origin.is_some_and(|p| p == origin) {
                return true;
            }
            if strict {
                return false;
            }
            let host = get("x-forwarded-host")
                .filter(|h| !h.is_empty())
                .or_else(|| get("host"));
            let origin_host = origin.split_once("://").map(|(_, h)| h);
            matches!((host, origin_host), (Some(h), Some(o)) if h.eq_ignore_ascii_case(o))
        }
        None => !matches!(get("sec-fetch-site"), Some("cross-site" | "same-site")),
    }
}

/// Middleware for every `/api` route.
pub async fn api_guard(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0);
    let ip = client_ip(state.config.trust_proxy, req.headers(), peer);
    // Webhook calls come from other servers: no cookies (so no CSRF to guard
    // against) and no Cloudflare Access session. Each carries its own secret
    // token, checked by the handler; rate limits still apply.
    let path = req.uri().path();
    let webhook = path.starts_with("/hooks/") || path.starts_with("/api/hooks/");

    if let (Some(cf), false) = (&state.cf_access, webhook) {
        let token = req
            .headers()
            .get(cf_access::HEADER)
            .and_then(|v| v.to_str().ok());
        if let Err(e) = cf.verify(token).await {
            tracing::warn!(error = %e, ip, "Cloudflare Access check failed");
            return with_headers(
                ApiError::forbidden(
                    "cf_access_required",
                    "Cloudflare Access token missing or invalid.",
                )
                .into_response(),
            );
        }
    }

    if let Err(e) = state.limits.check_api(ip.as_deref()) {
        return with_headers(e.into_response());
    }

    if is_mutating(req.method())
        && !webhook
        && !origin_allowed(
            state.config.public_origin.as_deref(),
            state.config.access_mode == crate::config::AccessMode::Public,
            req.headers(),
        )
    {
        tracing::warn!(ip, origin = ?req.headers().get("origin"), "rejected cross-origin request");
        return with_headers(
            ApiError::forbidden("bad_origin", "Cross-origin request rejected.").into_response(),
        );
    }

    req.extensions_mut().insert(ClientIp(ip));
    with_headers(next.run(req).await)
}

/// Security headers for API responses. Page headers (CSP, HSTS) are set by the web app.
pub fn with_headers(mut res: Response) -> Response {
    let h = res.headers_mut();
    for (name, value) in [
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::REFERRER_POLICY, "no-referrer"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; frame-ancestors 'none'",
        ),
    ] {
        h.insert(name, HeaderValue::from_static(value));
    }
    h.entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    res
}

/// JSON 404 for unknown `/api` paths.
pub async fn api_not_found() -> Response {
    ApiError::not_found().into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, HeaderValue::from_static(v));
        }
        h
    }

    #[test]
    fn client_ip_respects_trust_setting() {
        let peer: Option<SocketAddr> = Some("172.18.0.3:5555".parse().unwrap());
        let h = headers(&[
            ("cf-connecting-ip", "203.0.113.7"),
            ("x-forwarded-for", "198.51.100.1, 10.0.0.1"),
        ]);
        assert_eq!(
            client_ip(TrustProxy::None, &h, peer).as_deref(),
            Some("172.18.0.3")
        );
        assert_eq!(
            client_ip(TrustProxy::Cloudflare, &h, peer).as_deref(),
            Some("203.0.113.7")
        );
        assert_eq!(
            client_ip(TrustProxy::XForwardedFor, &h, peer).as_deref(),
            Some("198.51.100.1")
        );
        let junk = headers(&[("cf-connecting-ip", "<script>")]);
        assert_eq!(
            client_ip(TrustProxy::Cloudflare, &junk, peer).as_deref(),
            Some("172.18.0.3")
        );
        assert_eq!(client_ip(TrustProxy::Cloudflare, &junk, None), None);
    }

    #[test]
    fn origin_rules() {
        let public = Some("https://codeport.example.com");
        // Same host as the request.
        assert!(origin_allowed(
            None,
            false,
            &headers(&[
                ("origin", "http://localhost:3000"),
                ("x-forwarded-host", "localhost:3000")
            ])
        ));
        // PUBLIC_URL.
        assert!(origin_allowed(
            public,
            false,
            &headers(&[
                ("origin", "https://codeport.example.com"),
                ("x-forwarded-host", "web:3000")
            ])
        ));
        // Another site.
        assert!(!origin_allowed(
            public,
            false,
            &headers(&[
                ("origin", "https://evil.example"),
                ("x-forwarded-host", "codeport.example.com")
            ])
        ));
        assert!(!origin_allowed(
            None,
            false,
            &headers(&[("origin", "null"), ("host", "x")])
        ));
        // No Origin: non-browser client unless the browser says cross-site.
        assert!(origin_allowed(None, false, &headers(&[])));
        assert!(!origin_allowed(
            None,
            false,
            &headers(&[("sec-fetch-site", "cross-site")])
        ));
        assert!(origin_allowed(
            None,
            false,
            &headers(&[("sec-fetch-site", "same-origin")])
        ));
        // Public mode: only PUBLIC_URL, even when the host matches.
        assert!(origin_allowed(
            public,
            true,
            &headers(&[("origin", "https://codeport.example.com")])
        ));
        assert!(!origin_allowed(
            public,
            true,
            &headers(&[
                ("origin", "http://10.0.0.5:3000"),
                ("x-forwarded-host", "10.0.0.5:3000")
            ])
        ));
        assert!(!origin_allowed(
            public,
            true,
            &headers(&[("sec-fetch-site", "cross-site")])
        ));
    }
}
