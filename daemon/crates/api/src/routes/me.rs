//! The signed-in user's own account: profile, password, 2FA, devices.

use super::auth::{check_totp, totp_context};
use crate::{
    error::{ApiError, ApiResult, JsonBody, PathParams},
    session::{self, Authed, AuthedAny, confirm_password},
    state::AppState,
};
use axum::{Json, extract::State, http::StatusCode};
use codeport_auth::{password, token, totp};
use codeport_store::User;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Serialize)]
pub struct WorkspaceRef {
    pub slug: String,
    pub name: String,
    /// The user's own role; `null` for an admin who is not a member.
    pub role: Option<String>,
}

#[derive(Serialize)]
pub struct Me {
    id: i64,
    username: String,
    display_name: String,
    is_admin: bool,
    totp_enabled: bool,
    recovery_codes_left: i64,
    /// Open requirements: the UI sends the user to resolve these first.
    must_change_password: bool,
    two_factor_required: bool,
    access_mode: &'static str,
    /// Who may open web terminals (`off`, `admins`, `editors`).
    terminal: crate::terminal::Policy,
    workspaces: Vec<WorkspaceRef>,
}

pub async fn get(State(state): State<AppState>, a: AuthedAny) -> ApiResult<Json<Me>> {
    let u = &a.user;
    let mut workspaces: Vec<WorkspaceRef> = state
        .store
        .list_user_workspaces(u.id)
        .await?
        .into_iter()
        .map(|(w, r)| WorkspaceRef {
            slug: w.slug,
            name: w.name,
            role: Some(r.as_str().to_owned()),
        })
        .collect();
    if u.is_admin {
        for w in state.store.list_workspaces().await? {
            if !workspaces.iter().any(|x| x.slug == w.slug) {
                workspaces.push(WorkspaceRef {
                    slug: w.slug,
                    name: w.name,
                    role: None,
                });
            }
        }
        workspaces.sort_by_key(|a| a.name.to_lowercase());
    }
    Ok(Json(Me {
        id: u.id,
        username: u.username.clone(),
        display_name: u.display_name.clone(),
        is_admin: u.is_admin,
        totp_enabled: u.totp_enabled,
        recovery_codes_left: state.store.unused_recovery_codes(u.id).await?,
        must_change_password: u.must_change_password,
        two_factor_required: state.two_factor_required(u).await?,
        access_mode: state.config.access_mode.as_str(),
        terminal: state.config.terminal,
        workspaces,
    }))
}

#[derive(Deserialize)]
pub struct ProfileBody {
    display_name: String,
}

pub fn clean_display_name(s: &str) -> ApiResult<String> {
    let s = s.trim();
    if s.chars().count() > 64 || s.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            "invalid_display_name",
            "Display name: up to 64 characters, no control characters.",
        ));
    }
    Ok(s.to_owned())
}

pub async fn update(
    State(state): State<AppState>,
    a: Authed,
    JsonBody(body): JsonBody<ProfileBody>,
) -> ApiResult<StatusCode> {
    let name = clean_display_name(&body.display_name)?;
    state.store.set_display_name(a.user.id, &name).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "me.profile.update",
            None,
            None,
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// Validate a new password and hash it.
pub async fn new_password_hash(user: &User, new: &str) -> ApiResult<String> {
    password::check_policy(new, &user.username)
        .map_err(|e| ApiError::bad_request(e.code(), e.to_string()))?;
    session::hash_password(new.to_owned()).await
}

#[derive(Deserialize)]
pub struct PasswordBody {
    current_password: String,
    new_password: String,
}

pub async fn change_password(
    State(state): State<AppState>,
    a: AuthedAny,
    JsonBody(body): JsonBody<PasswordBody>,
) -> ApiResult<StatusCode> {
    confirm_password(&state, &a.user, &body.current_password).await?;
    if body.new_password == body.current_password {
        return Err(ApiError::bad_request(
            "password_unchanged",
            "Choose a password different from the current one.",
        ));
    }
    let hash = new_password_hash(&a.user, &body.new_password).await?;
    state.store.set_password(a.user.id, &hash, false).await?;
    // Other devices must sign in again with the new password.
    state
        .store
        .revoke_user_sessions(a.user.id, Some(a.session.id))
        .await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "me.password.change",
            None,
            None,
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct PasswordConfirm {
    password: String,
}

#[derive(Serialize)]
pub struct TotpSetup {
    secret: String,
    otpauth_uri: String,
    qr_svg: String,
}

/// Start 2FA setup: a new secret, shown once. Not active until confirmed.
pub async fn totp_setup(
    State(state): State<AppState>,
    a: AuthedAny,
    JsonBody(body): JsonBody<PasswordConfirm>,
) -> ApiResult<Json<TotpSetup>> {
    if a.user.totp_enabled {
        return Err(ApiError::conflict(
            "two_factor_already_enabled",
            "Two-factor authentication is already on.",
        ));
    }
    confirm_password(&state, &a.user, &body.password).await?;
    let secret = totp::new_secret();
    let issuer = issuer(&state);
    let uri = totp::otpauth_uri(&secret, &issuer, &a.user.username)
        .ok_or_else(|| ApiError::internal("could not build otpauth URI"))?;
    let qr = totp::qr_svg(&uri).ok_or_else(|| ApiError::internal("could not render QR"))?;
    let sealed = state.secrets.seal(&secret, &totp_context(a.user.id));
    state.store.set_totp_pending(a.user.id, &sealed).await?;
    Ok(Json(TotpSetup {
        secret: totp::secret_base32(&secret),
        otpauth_uri: uri,
        qr_svg: qr,
    }))
}

/// Label shown in authenticator apps: "Codeport (host)" when a public URL is set.
fn issuer(state: &AppState) -> String {
    match state
        .config
        .public_origin
        .as_deref()
        .and_then(|o| o.split_once("://"))
    {
        Some((_, host)) => format!("Codeport ({host})").replace(':', "-"),
        None => "Codeport".to_owned(),
    }
}

#[derive(Deserialize)]
pub struct CodeBody {
    code: String,
}

#[derive(Serialize)]
pub struct RecoveryCodes {
    recovery_codes: Vec<String>,
}

fn new_codes() -> (Vec<String>, Vec<Vec<u8>>) {
    let codes = token::recovery_codes();
    let hashes = codes
        .iter()
        .map(|c| token::hash_token(&token::normalize_code(c)))
        .collect();
    (codes, hashes)
}

/// Confirm setup with a first code; returns recovery codes (shown once).
pub async fn totp_enable(
    State(state): State<AppState>,
    a: AuthedAny,
    JsonBody(body): JsonBody<CodeBody>,
) -> ApiResult<Json<RecoveryCodes>> {
    if a.user.totp_enabled {
        return Err(ApiError::conflict(
            "two_factor_already_enabled",
            "Two-factor authentication is already on.",
        ));
    }
    let Some(enc) = &a.user.totp_secret_enc else {
        return Err(ApiError::bad_request(
            "two_factor_not_set_up",
            "Start setup first.",
        ));
    };
    let secret = state
        .secrets
        .open(enc, &totp_context(a.user.id))
        .map_err(ApiError::internal)?;
    let now_secs = u64::try_from(codeport_store::now()).unwrap_or(0);
    let Some(step) = totp::verify(&secret, &body.code, now_secs) else {
        return Err(ApiError::bad_request(
            "invalid_code",
            "That code is not valid.",
        ));
    };
    let (codes, hashes) = new_codes();
    state.store.enable_totp(a.user.id, step, &hashes).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "me.2fa.enable",
            None,
            None,
        )
        .await;
    Ok(Json(RecoveryCodes {
        recovery_codes: codes,
    }))
}

#[derive(Deserialize)]
pub struct DisableBody {
    password: String,
    code: String,
}

pub async fn totp_disable(
    State(state): State<AppState>,
    a: Authed,
    JsonBody(body): JsonBody<DisableBody>,
) -> ApiResult<StatusCode> {
    if !a.user.totp_enabled {
        return Ok(StatusCode::NO_CONTENT);
    }
    if state.two_factor_required(&a.user).await? {
        return Err(ApiError::forbidden(
            "two_factor_required",
            "Two-factor authentication is required for your account.",
        ));
    }
    confirm_password(&state, &a.user, &body.password).await?;
    if !check_totp(&state, &a.user, &body.code).await? {
        return Err(ApiError::bad_request(
            "invalid_code",
            "That code is not valid.",
        ));
    }
    state.store.disable_totp(a.user.id).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "me.2fa.disable",
            None,
            None,
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn regenerate_codes(
    State(state): State<AppState>,
    a: Authed,
    JsonBody(body): JsonBody<PasswordConfirm>,
) -> ApiResult<Json<RecoveryCodes>> {
    if !a.user.totp_enabled {
        return Err(ApiError::bad_request(
            "two_factor_not_enabled",
            "Turn on 2FA first.",
        ));
    }
    confirm_password(&state, &a.user, &body.password).await?;
    let (codes, hashes) = new_codes();
    state
        .store
        .replace_recovery_codes(a.user.id, &hashes)
        .await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "me.recovery_codes.regenerate",
            None,
            None,
        )
        .await;
    Ok(Json(RecoveryCodes {
        recovery_codes: codes,
    }))
}

#[derive(Serialize)]
pub struct SessionView {
    id: i64,
    ip: Option<String>,
    user_agent: Option<String>,
    created_at: i64,
    last_seen_at: i64,
    expires_at: i64,
    current: bool,
}

pub async fn sessions(
    State(state): State<AppState>,
    a: Authed,
) -> ApiResult<Json<Vec<SessionView>>> {
    let list = state
        .store
        .list_user_sessions(a.user.id, state.config.session_idle_secs)
        .await?;
    Ok(Json(
        list.into_iter()
            .map(|s| SessionView {
                current: s.id == a.session.id,
                id: s.id,
                ip: s.ip,
                user_agent: s.user_agent,
                created_at: s.created_at,
                last_seen_at: s.last_seen_at,
                expires_at: s.expires_at,
            })
            .collect(),
    ))
}

pub async fn revoke_session(
    State(state): State<AppState>,
    a: Authed,
    PathParams(id): PathParams<i64>,
) -> ApiResult<StatusCode> {
    if !state.store.revoke_user_session(a.user.id, id).await? {
        return Err(ApiError::not_found());
    }
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "me.sessions.revoke",
            Some(&id.to_string()),
            None,
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn revoke_other_sessions(
    State(state): State<AppState>,
    a: Authed,
) -> ApiResult<Json<serde_json::Value>> {
    let n = state
        .store
        .revoke_user_sessions(a.user.id, Some(a.session.id))
        .await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "me.sessions.revoke_others",
            None,
            Some(json!({"count": n})),
        )
        .await;
    Ok(Json(json!({ "revoked": n })))
}
