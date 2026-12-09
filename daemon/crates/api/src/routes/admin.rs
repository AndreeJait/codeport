//! Admin: users, global settings, audit log.

use super::me::{clean_display_name, new_password_hash};
use crate::{
    error::{ApiError, ApiResult, JsonBody, PathParams, QueryParams},
    session::{self, Admin},
    state::AppState,
};
use axum::{Json, extract::State, http::StatusCode};
use codeport_auth::token;
use codeport_store::{AuditQuery, NewUser, User, now, settings, users::valid_username};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Serialize)]
pub struct UserView {
    id: i64,
    username: String,
    display_name: String,
    is_admin: bool,
    totp_enabled: bool,
    must_change_password: bool,
    disabled: bool,
    locked_until: Option<i64>,
    failed_logins: i64,
    created_at: i64,
}

impl From<&User> for UserView {
    fn from(u: &User) -> Self {
        Self {
            id: u.id,
            username: u.username.clone(),
            display_name: u.display_name.clone(),
            is_admin: u.is_admin,
            totp_enabled: u.totp_enabled,
            must_change_password: u.must_change_password,
            disabled: u.is_disabled(),
            locked_until: u.locked_until.filter(|t| *t > now()),
            failed_logins: u.failed_logins,
            created_at: u.created_at,
        }
    }
}

pub async fn list_users(State(state): State<AppState>, _: Admin) -> ApiResult<Json<Vec<UserView>>> {
    Ok(Json(
        state
            .store
            .list_users()
            .await?
            .iter()
            .map(UserView::from)
            .collect(),
    ))
}

async fn find_user(state: &AppState, id: i64) -> ApiResult<User> {
    state
        .store
        .user_by_id(id)
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn get_user(
    State(state): State<AppState>,
    _: Admin,
    PathParams(id): PathParams<i64>,
) -> ApiResult<Json<UserView>> {
    Ok(Json(UserView::from(&find_user(&state, id).await?)))
}

#[derive(Deserialize)]
pub struct CreateUser {
    username: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    is_admin: bool,
    /// Optional; a temporary password is generated when omitted.
    #[serde(default)]
    password: Option<String>,
}

#[derive(Serialize)]
pub struct Created {
    user: UserView,
    /// Present only when generated: show it once and hand it to the user.
    temporary_password: Option<String>,
}

pub async fn create_user(
    State(state): State<AppState>,
    Admin(a): Admin,
    JsonBody(body): JsonBody<CreateUser>,
) -> ApiResult<(StatusCode, Json<Created>)> {
    let username = body.username.trim().to_lowercase();
    if !valid_username(&username) {
        return Err(ApiError::bad_request(
            "invalid_username",
            "Username: 2–32 characters, a–z, 0–9, '.', '_' or '-', starting with a letter or digit.",
        ));
    }
    let display_name = clean_display_name(&body.display_name)?;
    let (password, temporary) = match body.password.filter(|p| !p.is_empty()) {
        Some(p) => (p, None),
        None => {
            let t = token::temporary_password();
            (t.clone(), Some(t))
        }
    };
    let probe = User {
        username: username.clone(),
        ..placeholder()
    };
    let hash = new_password_hash(&probe, &password).await?;
    let user = state
        .store
        .create_user(&NewUser {
            username: &username,
            display_name: &display_name,
            password_hash: &hash,
            is_admin: body.is_admin,
            // Admin-chosen passwords are known to the admin: always change on first sign-in.
            must_change_password: true,
        })
        .await
        .map_err(|e| match e {
            codeport_store::StoreError::Conflict(_) => {
                ApiError::conflict("username_taken", "That username is taken.")
            }
            other => other.into(),
        })?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "user.create",
            Some(&user.username),
            Some(json!({"is_admin": user.is_admin})),
        )
        .await;
    Ok((
        StatusCode::CREATED,
        Json(Created {
            user: UserView::from(&user),
            temporary_password: temporary,
        }),
    ))
}

fn placeholder() -> User {
    User {
        id: 0,
        username: String::new(),
        display_name: String::new(),
        password_hash: String::new(),
        is_admin: false,
        must_change_password: false,
        totp_secret_enc: None,
        totp_enabled: false,
        totp_last_step: None,
        failed_logins: 0,
        locked_until: None,
        disabled_at: None,
        created_at: 0,
        updated_at: 0,
    }
}

#[derive(Deserialize)]
pub struct UpdateUser {
    display_name: Option<String>,
    is_admin: Option<bool>,
    disabled: Option<bool>,
}

pub async fn update_user(
    State(state): State<AppState>,
    Admin(a): Admin,
    PathParams(id): PathParams<i64>,
    JsonBody(body): JsonBody<UpdateUser>,
) -> ApiResult<Json<UserView>> {
    let user = find_user(&state, id).await?;
    let demoting = body.is_admin == Some(false) && user.is_admin;
    let disabling = body.disabled == Some(true) && !user.is_disabled();
    if id == a.user.id && (demoting || disabling) {
        return Err(ApiError::bad_request(
            "cannot_change_self",
            "You cannot remove your own admin role or disable yourself.",
        ));
    }
    if user.is_admin
        && !user.is_disabled()
        && (demoting || disabling)
        && state.store.count_active_admins().await? <= 1
    {
        return Err(ApiError::conflict(
            "last_admin",
            "Keep at least one active admin.",
        ));
    }
    if let Some(name) = &body.display_name {
        state
            .store
            .set_display_name(id, &clean_display_name(name)?)
            .await?;
    }
    if let Some(admin) = body.is_admin {
        state.store.set_admin(id, admin).await?;
    }
    if let Some(disabled) = body.disabled {
        state.store.set_disabled(id, disabled).await?;
        if disabled {
            state.store.revoke_user_sessions(id, None).await?;
        }
    }
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "user.update",
            Some(&user.username),
            Some(json!({"is_admin": body.is_admin, "disabled": body.disabled, "display_name": body.display_name.is_some()})),
        )
        .await;
    Ok(Json(UserView::from(&find_user(&state, id).await?)))
}

#[derive(Serialize)]
pub struct TempPassword {
    temporary_password: String,
}

pub async fn reset_password(
    State(state): State<AppState>,
    Admin(a): Admin,
    PathParams(id): PathParams<i64>,
) -> ApiResult<Json<TempPassword>> {
    let user = find_user(&state, id).await?;
    let temp = token::temporary_password();
    let hash = session::hash_password(temp.clone()).await?;
    state.store.set_password(id, &hash, true).await?;
    state.store.revoke_user_sessions(id, None).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "user.reset_password",
            Some(&user.username),
            None,
        )
        .await;
    Ok(Json(TempPassword {
        temporary_password: temp,
    }))
}

pub async fn reset_2fa(
    State(state): State<AppState>,
    Admin(a): Admin,
    PathParams(id): PathParams<i64>,
) -> ApiResult<StatusCode> {
    let user = find_user(&state, id).await?;
    state.store.disable_totp(id).await?;
    state.store.revoke_user_sessions(id, None).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "user.reset_2fa",
            Some(&user.username),
            None,
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn unlock(
    State(state): State<AppState>,
    Admin(a): Admin,
    PathParams(id): PathParams<i64>,
) -> ApiResult<StatusCode> {
    let user = find_user(&state, id).await?;
    state.store.unlock_user(id).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "user.unlock",
            Some(&user.username),
            None,
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn revoke_sessions(
    State(state): State<AppState>,
    Admin(a): Admin,
    PathParams(id): PathParams<i64>,
) -> ApiResult<StatusCode> {
    let user = find_user(&state, id).await?;
    let keep = (id == a.user.id).then_some(a.session.id);
    state.store.revoke_user_sessions(id, keep).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "user.revoke_sessions",
            Some(&user.username),
            None,
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, Deserialize)]
pub struct Settings {
    /// Require 2FA for everyone (always on in `public` mode).
    require_2fa: bool,
}

#[derive(Serialize)]
pub struct SettingsView {
    #[serde(flatten)]
    settings: Settings,
    access_mode: &'static str,
    public_url: Option<String>,
    cf_access: bool,
}

pub async fn get_settings(
    State(state): State<AppState>,
    _: Admin,
) -> ApiResult<Json<SettingsView>> {
    Ok(Json(SettingsView {
        settings: Settings {
            require_2fa: state
                .store
                .setting(settings::REQUIRE_2FA)
                .await?
                .unwrap_or(false),
        },
        access_mode: state.config.access_mode.as_str(),
        public_url: state.config.public_origin.clone(),
        cf_access: state.cf_access.is_some(),
    }))
}

pub async fn put_settings(
    State(state): State<AppState>,
    Admin(a): Admin,
    JsonBody(body): JsonBody<Settings>,
) -> ApiResult<Json<SettingsView>> {
    // Requiring 2FA would immediately lock this admin out of the admin screens.
    if body.require_2fa && !a.user.totp_enabled {
        return Err(ApiError::conflict(
            "enable_own_2fa_first",
            "Set up two-factor authentication for your own account first.",
        ));
    }
    state
        .store
        .set_setting(settings::REQUIRE_2FA, &body.require_2fa)
        .await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "settings.update",
            None,
            Some(json!({"require_2fa": body.require_2fa})),
        )
        .await;
    get_settings(State(state), Admin(a)).await
}

#[derive(Deserialize)]
pub struct AuditParams {
    before: Option<i64>,
    user_id: Option<i64>,
    action: Option<String>,
    limit: Option<i64>,
}

#[derive(Serialize)]
pub struct AuditView {
    id: i64,
    user_id: Option<i64>,
    username: Option<String>,
    ip: Option<String>,
    action: String,
    target: Option<String>,
    payload: Option<serde_json::Value>,
    at: i64,
}

#[derive(Serialize)]
pub struct AuditPage {
    entries: Vec<AuditView>,
    /// Pass as `before` for the next (older) page; null at the end.
    next_before: Option<i64>,
}

pub async fn audit(
    State(state): State<AppState>,
    _: Admin,
    QueryParams(p): QueryParams<AuditParams>,
) -> ApiResult<Json<AuditPage>> {
    let limit = p.limit.unwrap_or(100).clamp(1, 500);
    let rows = state
        .store
        .list_audit(&AuditQuery {
            before_id: p.before,
            user_id: p.user_id,
            action: p.action.as_deref().filter(|a| !a.is_empty()),
            limit,
        })
        .await?;
    let next_before = (i64::try_from(rows.len()).unwrap_or(0) == limit)
        .then(|| rows.last().map(|r| r.id))
        .flatten();
    Ok(Json(AuditPage {
        entries: rows
            .into_iter()
            .map(|r| AuditView {
                id: r.id,
                user_id: r.user_id,
                username: r.username,
                ip: r.ip,
                action: r.action,
                target: r.target,
                payload: r.payload_json.and_then(|s| serde_json::from_str(&s).ok()),
                at: r.at,
            })
            .collect(),
        next_before,
    }))
}
