//! Sign-in: password, then TOTP or a recovery code when 2FA is on.

use crate::{
    error::{ApiError, ApiResult, JsonBody},
    net::ClientIp,
    session::{
        self, AnySession, BASE_LOCK_SECS, MAX_FAILURES, MAX_LOCK_SECS, MfaPending, start_session,
    },
    state::AppState,
};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use codeport_auth::{password, token, totp};
use codeport_store::{User, now};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Serialize)]
pub struct AuthConfig {
    access_mode: &'static str,
    version: &'static str,
}

/// Public facts the sign-in page needs.
pub async fn config(State(state): State<AppState>) -> Json<AuthConfig> {
    Json(AuthConfig {
        access_mode: state.config.access_mode.as_str(),
        version: env!("CARGO_PKG_VERSION"),
    })
}

#[derive(Deserialize)]
pub struct LoginBody {
    username: String,
    password: String,
}

#[derive(Serialize)]
struct LoginResult {
    /// `ok` (signed in) or `mfa_required` (send a code to /api/auth/2fa).
    status: &'static str,
}

fn invalid_credentials() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "invalid_credentials",
        "Wrong username or password.",
    )
}

fn with_cookie(
    state: &AppState,
    token: Option<&str>,
    max_age: i64,
    body: impl IntoResponse,
) -> Response {
    let mut res = body.into_response();
    res.headers_mut().append(
        header::SET_COOKIE,
        session::session_cookie(state, token, max_age),
    );
    res
}

pub async fn login(
    State(state): State<AppState>,
    ip: ClientIp,
    headers: HeaderMap,
    JsonBody(body): JsonBody<LoginBody>,
) -> ApiResult<Response> {
    state.limits.check_auth(ip.as_deref())?;
    let username = body.username.trim().to_lowercase();
    if username.is_empty() || username.len() > 64 || body.password.len() > 1024 {
        return Err(invalid_credentials());
    }
    let ipr = ip.as_deref();

    let Some(user) = state.store.user_by_username(&username).await? else {
        let pw = body.password;
        tokio::task::spawn_blocking(move || password::verify_dummy(&pw))
            .await
            .map_err(ApiError::internal)?;
        state
            .audit(
                None,
                ipr,
                "auth.login.fail",
                Some(&username),
                Some(json!({"reason": "unknown_user"})),
            )
            .await;
        return Err(invalid_credentials());
    };

    if user.is_locked(now()) {
        state
            .audit(
                Some(user.id),
                ipr,
                "auth.login.locked",
                Some(&user.username),
                None,
            )
            .await;
        return Err(ApiError::too_many(
            "account_locked",
            user.locked_until.unwrap_or(0) - now(),
        ));
    }

    let ok = session::verify_password(body.password, user.password_hash.clone()).await?;
    if !ok {
        let locked = state
            .store
            .record_login_failure(user.id, MAX_FAILURES, BASE_LOCK_SECS, MAX_LOCK_SECS)
            .await?;
        state
            .audit(
                Some(user.id),
                ipr,
                "auth.login.fail",
                Some(&user.username),
                Some(json!({"reason": "bad_password", "locked": locked.is_some()})),
            )
            .await;
        return Err(invalid_credentials());
    }

    if user.is_disabled() {
        state
            .audit(
                Some(user.id),
                ipr,
                "auth.login.fail",
                Some(&user.username),
                Some(json!({"reason": "disabled"})),
            )
            .await;
        return Err(ApiError::forbidden(
            "account_disabled",
            "This account is disabled.",
        ));
    }

    let ua = session::user_agent(&headers);
    if user.totp_enabled {
        // Failures are not reset until the second factor succeeds.
        let (tok, age) = start_session(&state, user.id, true, ipr, ua).await?;
        state
            .audit(
                Some(user.id),
                ipr,
                "auth.login.password_ok",
                Some(&user.username),
                None,
            )
            .await;
        return Ok(with_cookie(
            &state,
            Some(&tok),
            age,
            Json(LoginResult {
                status: "mfa_required",
            }),
        ));
    }

    state.store.record_login_success(user.id).await?;
    let (tok, age) = start_session(&state, user.id, false, ipr, ua).await?;
    state
        .audit(
            Some(user.id),
            ipr,
            "auth.login.ok",
            Some(&user.username),
            None,
        )
        .await;
    Ok(with_cookie(
        &state,
        Some(&tok),
        age,
        Json(LoginResult { status: "ok" }),
    ))
}

#[derive(Deserialize)]
pub struct TwoFactorBody {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    recovery_code: Option<String>,
}

/// Check a TOTP code for `user` and consume its time step (no replay).
pub async fn check_totp(state: &AppState, user: &User, code: &str) -> ApiResult<bool> {
    let Some(enc) = &user.totp_secret_enc else {
        return Ok(false);
    };
    let secret = state
        .secrets
        .open(enc, &totp_context(user.id))
        .map_err(ApiError::internal)?;
    let now_secs = u64::try_from(now()).unwrap_or(0);
    match totp::verify(&secret, code, now_secs) {
        Some(step) => Ok(state.store.advance_totp_step(user.id, step).await?),
        None => Ok(false),
    }
}

/// Associated data binding an encrypted TOTP secret to its user row.
pub fn totp_context(user_id: i64) -> String {
    format!("totp:{user_id}")
}

pub async fn two_factor(
    State(state): State<AppState>,
    pending: MfaPending,
    headers: HeaderMap,
    JsonBody(body): JsonBody<TwoFactorBody>,
) -> ApiResult<Response> {
    let MfaPending { user, session, ip } = pending;
    let ipr = ip.as_deref();
    state.limits.check_auth(ipr)?;
    if user.is_locked(now()) {
        state.store.revoke_session(session.id).await?;
        return Err(ApiError::too_many(
            "account_locked",
            user.locked_until.unwrap_or(0) - now(),
        ));
    }

    let (ok, method) = match (body.code.as_deref(), body.recovery_code.as_deref()) {
        (Some(code), _) => (check_totp(&state, &user, code).await?, "totp"),
        (None, Some(rc)) => {
            let h = token::hash_token(&token::normalize_code(rc));
            (
                state.store.use_recovery_code(user.id, &h).await?,
                "recovery_code",
            )
        }
        (None, None) => return Err(ApiError::bad_request("code_required", "Enter a code.")),
    };

    if !ok {
        let locked = state
            .store
            .record_login_failure(user.id, MAX_FAILURES, BASE_LOCK_SECS, MAX_LOCK_SECS)
            .await?;
        if locked.is_some() {
            state.store.revoke_session(session.id).await?;
        }
        state
            .audit(
                Some(user.id),
                ipr,
                "auth.2fa.fail",
                Some(&user.username),
                Some(json!({"method": method})),
            )
            .await;
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_code",
            "That code is not valid.",
        ));
    }

    state.store.record_login_success(user.id).await?;
    // Fresh token for the full session (no reuse of the pre-2FA one).
    state.store.revoke_session(session.id).await?;
    let (tok, age) =
        start_session(&state, user.id, false, ipr, session::user_agent(&headers)).await?;
    state
        .audit(
            Some(user.id),
            ipr,
            "auth.login.ok",
            Some(&user.username),
            Some(json!({"method": method})),
        )
        .await;
    Ok(with_cookie(
        &state,
        Some(&tok),
        age,
        Json(LoginResult { status: "ok" }),
    ))
}

pub async fn logout(State(state): State<AppState>, s: Option<AnySession>) -> ApiResult<Response> {
    if let Some(s) = s {
        state.store.revoke_session(s.session.id).await?;
        state
            .audit(Some(s.user.id), s.ip.as_deref(), "auth.logout", None, None)
            .await;
    }
    Ok(with_cookie(&state, None, 0, StatusCode::NO_CONTENT))
}
