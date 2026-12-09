//! Session cookies and the extractors that authenticate a request.

use crate::{
    error::{ApiError, ApiResult},
    net::ClientIp,
    state::AppState,
};
use axum::{
    extract::FromRequestParts,
    http::{HeaderMap, HeaderValue, header, request::Parts},
};
use codeport_auth::token;
use codeport_store::{AuthSession, NewSession, User, now};

/// Seconds a password-ok-but-2FA-pending session lives.
pub const MFA_PENDING_SECS: i64 = 300;
/// Only write `last_seen_at` when it is older than this.
const TOUCH_EVERY_SECS: i64 = 60;

pub fn cookie_name(state: &AppState) -> &'static str {
    // `__Host-` makes browsers enforce Secure, Path=/ and no Domain.
    if state.config.secure_cookies() {
        "__Host-codeport_session"
    } else {
        "codeport_session"
    }
}

pub fn read_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.trim())
}

/// `Set-Cookie` for a session token (or for clearing it when `token` is None).
pub fn session_cookie(state: &AppState, token: Option<&str>, max_age: i64) -> HeaderValue {
    let secure = if state.config.secure_cookies() {
        "; Secure"
    } else {
        ""
    };
    let (value, age) = match token {
        Some(t) => (t, max_age),
        None => ("", 0),
    };
    let s = format!(
        "{}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={age}{secure}",
        cookie_name(state)
    );
    HeaderValue::from_str(&s).unwrap_or_else(|_| HeaderValue::from_static(""))
}

/// Create a session row and return its token and cookie lifetime.
pub async fn start_session(
    state: &AppState,
    user_id: i64,
    mfa_pending: bool,
    ip: Option<&str>,
    user_agent: Option<&str>,
) -> ApiResult<(String, i64)> {
    let token = token::new_session_token();
    let lifetime = if mfa_pending {
        MFA_PENDING_SECS
    } else {
        state.config.session_max_secs
    };
    state
        .store
        .create_session(&NewSession {
            user_id,
            token_hash: &token::hash_token(&token),
            mfa_pending,
            ip,
            user_agent,
            expires_at: now() + lifetime,
        })
        .await?;
    Ok((token, lifetime))
}

pub fn user_agent(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
}

/// A live session from the cookie, with its (enabled) user. Pending and full
/// sessions are both returned; callers decide.
async fn load(parts: &Parts, state: &AppState) -> ApiResult<(AuthSession, User)> {
    let token =
        read_cookie(&parts.headers, cookie_name(state)).ok_or_else(ApiError::unauthorized)?;
    let session = state
        .store
        .session_by_token_hash(&token::hash_token(token))
        .await?
        .ok_or_else(ApiError::unauthorized)?;
    let t = now();
    if !session.is_live(t, state.config.session_idle_secs) {
        return Err(ApiError::unauthorized());
    }
    let user = state
        .store
        .user_by_id(session.user_id)
        .await?
        .ok_or_else(ApiError::unauthorized)?;
    if user.is_disabled() {
        state.store.revoke_session(session.id).await?;
        return Err(ApiError::unauthorized());
    }
    if t - session.last_seen_at >= TOUCH_EVERY_SECS {
        let ip = parts
            .extensions
            .get::<ClientIp>()
            .and_then(ClientIp::as_deref);
        state.store.touch_session(session.id, ip).await?;
    }
    Ok((session, user))
}

/// Signed in (password and, if enabled, 2FA done) but account requirements
/// (password change, 2FA setup) may still be open. For the endpoints that
/// resolve those requirements.
#[derive(Debug, Clone)]
pub struct AuthedAny {
    pub user: User,
    pub session: AuthSession,
    pub ip: ClientIp,
}

impl FromRequestParts<AppState> for AuthedAny {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Self> {
        let (session, user) = load(parts, state).await?;
        if session.mfa_pending {
            return Err(ApiError::unauthorized());
        }
        let ip = parts
            .extensions
            .get::<ClientIp>()
            .cloned()
            .unwrap_or_default();
        Ok(Self { user, session, ip })
    }
}

/// Fully authenticated with no open account requirements. Use for everything
/// except the requirement-resolving endpoints.
#[derive(Debug, Clone)]
pub struct Authed {
    pub user: User,
    pub session: AuthSession,
    pub ip: ClientIp,
}

impl FromRequestParts<AppState> for Authed {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Self> {
        let AuthedAny { user, session, ip } = AuthedAny::from_request_parts(parts, state).await?;
        if user.must_change_password {
            return Err(ApiError::forbidden(
                "password_change_required",
                "Change your password to continue.",
            ));
        }
        if !user.totp_enabled && state.two_factor_required(&user).await? {
            return Err(ApiError::forbidden(
                "two_factor_setup_required",
                "Set up two-factor authentication to continue.",
            ));
        }
        Ok(Self { user, session, ip })
    }
}

/// An admin with no open account requirements.
#[derive(Debug, Clone)]
pub struct Admin(pub Authed);

impl FromRequestParts<AppState> for Admin {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Self> {
        let a = Authed::from_request_parts(parts, state).await?;
        if !a.user.is_admin {
            return Err(ApiError::forbidden("admin_required", "Admins only."));
        }
        Ok(Self(a))
    }
}

/// Password accepted, 2FA code still to come.
#[derive(Debug, Clone)]
pub struct MfaPending {
    pub user: User,
    pub session: AuthSession,
    pub ip: ClientIp,
}

impl FromRequestParts<AppState> for MfaPending {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Self> {
        let (session, user) = load(parts, state).await?;
        if !session.mfa_pending || !user.totp_enabled {
            return Err(ApiError::unauthorized());
        }
        let ip = parts
            .extensions
            .get::<ClientIp>()
            .cloned()
            .unwrap_or_default();
        Ok(Self { user, session, ip })
    }
}

/// Any live session (pending or full), e.g. for logout.
#[derive(Debug, Clone)]
pub struct AnySession {
    pub user: User,
    pub session: AuthSession,
    pub ip: ClientIp,
}

impl FromRequestParts<AppState> for AnySession {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Self> {
        let (session, user) = load(parts, state).await?;
        let ip = parts
            .extensions
            .get::<ClientIp>()
            .cloned()
            .unwrap_or_default();
        Ok(Self { user, session, ip })
    }
}

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(parts: &mut Parts, _: &AppState) -> Result<Self, Self::Rejection> {
        Ok(parts
            .extensions
            .get::<ClientIp>()
            .cloned()
            .unwrap_or_default())
    }
}

/// Run argon2 off the async runtime.
pub async fn hash_password(password: String) -> ApiResult<String> {
    tokio::task::spawn_blocking(move || codeport_auth::password::hash(&password))
        .await
        .map_err(ApiError::internal)
}

pub async fn verify_password(password: String, phc: String) -> ApiResult<bool> {
    tokio::task::spawn_blocking(move || codeport_auth::password::verify(&password, &phc))
        .await
        .map_err(ApiError::internal)
}

/// Lockout policy (DESIGN §3.3): 5 failures lock the account for 1 minute,
/// doubling with each further failure up to 1 hour.
pub const MAX_FAILURES: i64 = 5;
pub const BASE_LOCK_SECS: i64 = 60;
pub const MAX_LOCK_SECS: i64 = 3600;

/// Re-check the password of a signed-in user (sensitive changes). Failures
/// count toward the lockout, so a stolen session cannot brute-force it.
pub async fn confirm_password(state: &AppState, user: &User, password: &str) -> ApiResult<()> {
    if user.is_locked(now()) {
        return Err(ApiError::too_many(
            "account_locked",
            user.locked_until.unwrap_or(0) - now(),
        ));
    }
    if verify_password(password.to_owned(), user.password_hash.clone()).await? {
        state.store.record_login_success(user.id).await?;
        Ok(())
    } else {
        state
            .store
            .record_login_failure(user.id, MAX_FAILURES, BASE_LOCK_SECS, MAX_LOCK_SECS)
            .await?;
        Err(ApiError::forbidden("wrong_password", "Wrong password."))
    }
}

impl axum::extract::OptionalFromRequestParts<AppState> for AnySession {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> ApiResult<Option<Self>> {
        match <Self as FromRequestParts<AppState>>::from_request_parts(parts, state).await {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.status == axum::http::StatusCode::UNAUTHORIZED => Ok(None),
            Err(e) => Err(e),
        }
    }
}
