//! Workspaces, members and RBAC (DESIGN §3.1).

use crate::{
    error::{ApiError, ApiResult, JsonBody, PathParams},
    session::{Admin, Authed},
    state::AppState,
};
use axum::{Json, extract::State, http::StatusCode};
use codeport_store::{
    Role, Workspace, WorkspacePatch,
    workspaces::{PERMISSION_MODES, valid_slug},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// What a request wants to do in a workspace, mapped to the minimum role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// See sessions, history, files, diffs.
    View,
    /// Start/chat/resume sessions, queue tasks, answer permission prompts.
    Operate,
    /// Stop other members' sessions and tasks.
    Moderate,
    /// Manage members and workspace defaults.
    Manage,
}

impl Action {
    pub fn min_role(self) -> Role {
        match self {
            Self::View => Role::Viewer,
            Self::Operate => Role::Editor,
            Self::Moderate | Self::Manage => Role::Owner,
        }
    }
}

/// A workspace as seen by one user.
#[derive(Debug, Clone)]
pub struct WsAccess {
    pub ws: Workspace,
    pub role: Option<Role>,
    pub is_admin: bool,
}

impl WsAccess {
    /// Admins act with owner rights everywhere.
    pub fn effective_role(&self) -> Option<Role> {
        if self.is_admin {
            Some(Role::Owner)
        } else {
            self.role
        }
    }
    pub fn can(&self, action: Action) -> bool {
        self.effective_role()
            .is_some_and(|r| r >= action.min_role())
    }
    pub fn require(&self, action: Action) -> ApiResult<()> {
        if self.can(action) {
            Ok(())
        } else {
            Err(ApiError::forbidden(
                "insufficient_role",
                "Your workspace role does not allow this.",
            ))
        }
    }
}

/// Load a workspace for `a`. Non-members get 404, not 403, so workspace
/// names do not leak.
pub async fn access(state: &AppState, a: &Authed, slug: &str) -> ApiResult<WsAccess> {
    let ws = state
        .store
        .workspace_by_slug(slug)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let role = state.store.member_role(ws.id, a.user.id).await?;
    if role.is_none() && !a.user.is_admin {
        return Err(ApiError::not_found());
    }
    Ok(WsAccess {
        ws,
        role,
        is_admin: a.user.is_admin,
    })
}

#[derive(Serialize)]
pub struct WorkspaceView {
    slug: String,
    name: String,
    role: Option<Role>,
    default_model: Option<String>,
    default_permission_mode: String,
    allow_bash: bool,
    ask_rules: serde_json::Value,
    deny_rules: serde_json::Value,
    attribution_enabled: bool,
    budget_usd_per_task: Option<f64>,
    max_concurrent: Option<i64>,
    require_2fa: bool,
    created_at: i64,
}

fn view(ws: Workspace, role: Option<Role>) -> WorkspaceView {
    WorkspaceView {
        ask_rules: serde_json::from_str(&ws.ask_rules_json).unwrap_or_default(),
        deny_rules: serde_json::from_str(&ws.deny_rules_json).unwrap_or_default(),
        slug: ws.slug,
        name: ws.name,
        role,
        default_model: ws.default_model,
        default_permission_mode: ws.default_permission_mode,
        allow_bash: ws.allow_bash,
        attribution_enabled: ws.attribution_enabled,
        budget_usd_per_task: ws.budget_usd_per_task,
        max_concurrent: ws.max_concurrent,
        require_2fa: ws.require_2fa,
        created_at: ws.created_at,
    }
}

pub async fn list(State(state): State<AppState>, a: Authed) -> ApiResult<Json<Vec<WorkspaceView>>> {
    let mine = state.store.list_user_workspaces(a.user.id).await?;
    if !a.user.is_admin {
        return Ok(Json(
            mine.into_iter().map(|(w, r)| view(w, Some(r))).collect(),
        ));
    }
    let all = state.store.list_workspaces().await?;
    Ok(Json(
        all.into_iter()
            .map(|w| {
                let role = mine.iter().find(|(m, _)| m.id == w.id).map(|(_, r)| *r);
                view(w, role)
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
pub struct CreateWorkspace {
    name: String,
    slug: String,
    /// Username of the first owner (optional).
    #[serde(default)]
    owner: Option<String>,
}

fn clean_name(s: &str) -> ApiResult<String> {
    let s = s.trim();
    if s.is_empty() || s.chars().count() > 64 || s.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            "invalid_name",
            "Name: 1–64 characters.",
        ));
    }
    Ok(s.to_owned())
}

pub async fn create(
    State(state): State<AppState>,
    Admin(a): Admin,
    JsonBody(body): JsonBody<CreateWorkspace>,
) -> ApiResult<(StatusCode, Json<WorkspaceView>)> {
    let name = clean_name(&body.name)?;
    let slug = body.slug.trim().to_lowercase();
    if !valid_slug(&slug) {
        return Err(ApiError::bad_request(
            "invalid_slug",
            "Slug: 2–40 characters, a–z, 0–9 and '-', not starting or ending with '-'.",
        ));
    }
    let owner = match body
        .owner
        .as_deref()
        .map(str::trim)
        .filter(|o| !o.is_empty())
    {
        Some(o) => Some(
            state
                .store
                .user_by_username(o)
                .await?
                .ok_or_else(|| ApiError::bad_request("unknown_user", "No such user."))?,
        ),
        None => None,
    };
    let ws = state
        .store
        .create_workspace(&name, &slug)
        .await
        .map_err(|e| match e {
            codeport_store::StoreError::Conflict(_) => {
                ApiError::conflict("slug_taken", "That slug is taken.")
            }
            other => other.into(),
        })?;
    if let Some(o) = &owner {
        state.store.set_member(ws.id, o.id, Role::Owner).await?;
    }
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "workspace.create",
            Some(&slug),
            Some(json!({"owner": owner.as_ref().map(|o| &o.username)})),
        )
        .await;
    let role = state.store.member_role(ws.id, a.user.id).await?;
    Ok((StatusCode::CREATED, Json(view(ws, role))))
}

pub async fn get(
    State(state): State<AppState>,
    a: Authed,
    PathParams(slug): PathParams<String>,
) -> ApiResult<Json<WorkspaceView>> {
    let w = access(&state, &a, &slug).await?;
    Ok(Json(view(w.ws, w.role)))
}

/// Partial update; absent fields are unchanged, `null` clears nullable ones.
#[derive(Deserialize)]
pub struct UpdateWorkspace {
    name: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    default_model: Option<Option<String>>,
    default_permission_mode: Option<String>,
    allow_bash: Option<bool>,
    ask_rules: Option<Vec<String>>,
    deny_rules: Option<Vec<String>>,
    attribution_enabled: Option<bool>,
    #[serde(default, deserialize_with = "double_option")]
    budget_usd_per_task: Option<Option<f64>>,
    #[serde(default, deserialize_with = "double_option")]
    max_concurrent: Option<Option<i64>>,
    require_2fa: Option<bool>,
}

fn double_option<'de, T, D>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

fn rules_json(rules: &[String]) -> ApiResult<String> {
    if rules.len() > 100
        || rules
            .iter()
            .any(|r| r.trim().is_empty() || r.len() > 200 || r.chars().any(char::is_control))
    {
        return Err(ApiError::bad_request(
            "invalid_rules",
            "Rules: up to 100 non-empty entries of at most 200 characters.",
        ));
    }
    serde_json::to_string(rules).map_err(ApiError::internal)
}

pub async fn update(
    State(state): State<AppState>,
    a: Authed,
    PathParams(slug): PathParams<String>,
    JsonBody(body): JsonBody<UpdateWorkspace>,
) -> ApiResult<Json<WorkspaceView>> {
    let w = access(&state, &a, &slug).await?;
    w.require(Action::Manage)?;
    if let Some(m) = &body.default_permission_mode
        && !PERMISSION_MODES.contains(&m.as_str())
    {
        return Err(ApiError::bad_request(
            "invalid_permission_mode",
            "Unknown permission mode.",
        ));
    }
    if let Some(Some(m)) = &body.default_model
        && (m.trim().is_empty() || m.len() > 100)
    {
        return Err(ApiError::bad_request(
            "invalid_model",
            "Model: 1–100 characters.",
        ));
    }
    if let Some(Some(b)) = body.budget_usd_per_task
        && !(b.is_finite() && b >= 0.0)
    {
        return Err(ApiError::bad_request(
            "invalid_budget",
            "Budget must be 0 or more.",
        ));
    }
    if let Some(Some(n)) = body.max_concurrent
        && !(1..=100).contains(&n)
    {
        return Err(ApiError::bad_request(
            "invalid_max_concurrent",
            "Concurrency: 1–100.",
        ));
    }
    let patch = WorkspacePatch {
        name: body.name.as_deref().map(clean_name).transpose()?,
        default_model: body.default_model.clone(),
        default_permission_mode: body.default_permission_mode.clone(),
        allow_bash: body.allow_bash,
        ask_rules_json: body.ask_rules.as_deref().map(rules_json).transpose()?,
        deny_rules_json: body.deny_rules.as_deref().map(rules_json).transpose()?,
        attribution_enabled: body.attribution_enabled,
        budget_usd_per_task: body.budget_usd_per_task,
        max_concurrent: body.max_concurrent,
        require_2fa: body.require_2fa,
    };
    state.store.update_workspace(w.ws.id, &patch).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "workspace.update",
            Some(&slug),
            None,
        )
        .await;
    let ws = state
        .store
        .workspace_by_slug(&slug)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(view(ws, w.role)))
}

pub async fn delete(
    State(state): State<AppState>,
    Admin(a): Admin,
    PathParams(slug): PathParams<String>,
) -> ApiResult<StatusCode> {
    let ws = state
        .store
        .workspace_by_slug(&slug)
        .await?
        .ok_or_else(ApiError::not_found)?;
    state.store.delete_workspace(ws.id).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "workspace.delete",
            Some(&slug),
            None,
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
pub struct MemberView {
    user_id: i64,
    username: String,
    display_name: String,
    role: String,
    added_at: i64,
}

pub async fn members(
    State(state): State<AppState>,
    a: Authed,
    PathParams(slug): PathParams<String>,
) -> ApiResult<Json<Vec<MemberView>>> {
    let w = access(&state, &a, &slug).await?;
    w.require(Action::View)?;
    Ok(Json(
        state
            .store
            .list_members(w.ws.id)
            .await?
            .into_iter()
            .map(|m| MemberView {
                user_id: m.user_id,
                username: m.username,
                display_name: m.display_name,
                role: m.role,
                added_at: m.created_at,
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
pub struct AddMember {
    username: String,
    role: Role,
}

pub async fn add_member(
    State(state): State<AppState>,
    a: Authed,
    PathParams(slug): PathParams<String>,
    JsonBody(body): JsonBody<AddMember>,
) -> ApiResult<StatusCode> {
    let w = access(&state, &a, &slug).await?;
    w.require(Action::Manage)?;
    let user = state
        .store
        .user_by_username(body.username.trim())
        .await?
        .ok_or_else(|| ApiError::bad_request("unknown_user", "No such user."))?;
    set_role(&state, &a, &w, user.id, &user.username, body.role).await
}

#[derive(Deserialize)]
pub struct RoleBody {
    role: Role,
}

pub async fn change_member(
    State(state): State<AppState>,
    a: Authed,
    PathParams((slug, user_id)): PathParams<(String, i64)>,
    JsonBody(body): JsonBody<RoleBody>,
) -> ApiResult<StatusCode> {
    let w = access(&state, &a, &slug).await?;
    w.require(Action::Manage)?;
    if state.store.member_role(w.ws.id, user_id).await?.is_none() {
        return Err(ApiError::not_found());
    }
    let user = state
        .store
        .user_by_id(user_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    set_role(&state, &a, &w, user_id, &user.username, body.role).await
}

async fn set_role(
    state: &AppState,
    a: &Authed,
    w: &WsAccess,
    user_id: i64,
    username: &str,
    role: Role,
) -> ApiResult<StatusCode> {
    let current = state.store.member_role(w.ws.id, user_id).await?;
    if current == Some(Role::Owner) && role != Role::Owner {
        ensure_other_owner(state, w).await?;
    }
    state.store.set_member(w.ws.id, user_id, role).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "workspace.member.set",
            Some(&w.ws.slug),
            Some(json!({"user": username, "role": role})),
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// Owners cannot leave a workspace ownerless; only an admin can.
async fn ensure_other_owner(state: &AppState, w: &WsAccess) -> ApiResult<()> {
    if !w.is_admin && state.store.count_owners(w.ws.id).await? <= 1 {
        return Err(ApiError::conflict(
            "last_owner",
            "A workspace needs at least one owner.",
        ));
    }
    Ok(())
}

pub async fn remove_member(
    State(state): State<AppState>,
    a: Authed,
    PathParams((slug, user_id)): PathParams<(String, i64)>,
) -> ApiResult<StatusCode> {
    let w = access(&state, &a, &slug).await?;
    // Members may leave on their own; removing others needs Manage.
    if user_id != a.user.id {
        w.require(Action::Manage)?;
    }
    let Some(current) = state.store.member_role(w.ws.id, user_id).await? else {
        return Err(ApiError::not_found());
    };
    if current == Role::Owner {
        ensure_other_owner(&state, &w).await?;
    }
    state.store.remove_member(w.ws.id, user_id).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "workspace.member.remove",
            Some(&slug),
            Some(json!({"user_id": user_id})),
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_matrix() {
        let ws = |role, is_admin| WsAccess {
            ws: Workspace {
                id: 1,
                name: String::new(),
                slug: String::new(),
                default_model: None,
                default_permission_mode: String::new(),
                allow_bash: true,
                ask_rules_json: String::new(),
                deny_rules_json: String::new(),
                attribution_enabled: false,
                budget_usd_per_task: None,
                max_concurrent: None,
                require_2fa: false,
                created_at: 0,
                updated_at: 0,
            },
            role,
            is_admin,
        };
        use Action::*;
        let table = [
            (Some(Role::Viewer), [true, false, false, false]),
            (Some(Role::Editor), [true, true, false, false]),
            (Some(Role::Owner), [true, true, true, true]),
            (None, [false, false, false, false]),
        ];
        for (role, expect) in table {
            let w = ws(role, false);
            let got = [View, Operate, Moderate, Manage].map(|a| w.can(a));
            assert_eq!(got, expect, "{role:?}");
        }
        assert!(ws(None, true).can(Manage), "admins act as owners");
    }
}
