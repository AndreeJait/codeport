//! Folder access: allowed roots and projects (admin), and the projects of a
//! workspace (DESIGN §3.2).

use super::workspaces::{Action, access};
use crate::{
    error::{ApiError, ApiResult, JsonBody, PathParams, QueryParams},
    paths::{self, PathError},
    session::{Admin, Authed},
    state::AppState,
};
use axum::{Json, extract::State, http::StatusCode};
use codeport_store::{Project, Root};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};

impl From<PathError> for ApiError {
    fn from(e: PathError) -> Self {
        ApiError::bad_request(e.code(), e.to_string())
    }
}

/// Folders a root may never overlap: Codeport's data and Claude's config.
fn protected(state: &AppState) -> Vec<PathBuf> {
    let mut v = vec![state.config.data_dir.clone()];
    if let Some(parent) = state.config.data_dir.parent() {
        v.push(parent.to_path_buf());
    }
    if let Some(c) = &state.config.claude_config_dir {
        v.push(c.clone());
    }
    v
}

/// Filesystem calls are blocking.
pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> ApiResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(ApiError::internal)
}

#[derive(Serialize)]
pub struct RootView {
    id: i64,
    path: String,
    label: String,
    enabled: bool,
    /// False when the folder is missing (e.g. not mounted into the container).
    exists: bool,
}

async fn root_view(r: Root) -> ApiResult<RootView> {
    let p = r.path.clone();
    let exists = blocking(move || Path::new(&p).is_dir()).await?;
    Ok(RootView {
        id: r.id,
        path: r.path,
        label: r.label,
        enabled: r.enabled,
        exists,
    })
}

pub async fn list_roots(State(state): State<AppState>, _: Admin) -> ApiResult<Json<Vec<RootView>>> {
    let mut out = vec![];
    for r in state.store.list_roots().await? {
        out.push(root_view(r).await?);
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
pub struct CreateRoot {
    path: String,
    #[serde(default)]
    label: String,
}

fn clean_label(s: &str) -> ApiResult<String> {
    let s = s.trim();
    if s.chars().count() > 64 || s.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            "invalid_label",
            "Label: up to 64 characters.",
        ));
    }
    Ok(s.to_owned())
}

pub async fn create_root(
    State(state): State<AppState>,
    Admin(a): Admin,
    JsonBody(body): JsonBody<CreateRoot>,
) -> ApiResult<(StatusCode, Json<RootView>)> {
    let label = clean_label(&body.label)?;
    let protected = protected(&state);
    let raw = body.path.clone();
    let canonical = blocking(move || paths::validate_root(&raw, &protected)).await??;
    let path = canonical.to_string_lossy().into_owned();
    let root = state
        .store
        .create_root(&path, &label)
        .await
        .map_err(|e| match e {
            codeport_store::StoreError::Conflict(_) => {
                ApiError::conflict("root_exists", "That folder is already allowed.")
            }
            other => other.into(),
        })?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "root.create",
            Some(&path),
            None,
        )
        .await;
    Ok((StatusCode::CREATED, Json(root_view(root).await?)))
}

#[derive(Deserialize)]
pub struct UpdateRoot {
    label: Option<String>,
    enabled: Option<bool>,
}

pub async fn update_root(
    State(state): State<AppState>,
    Admin(a): Admin,
    PathParams(id): PathParams<i64>,
    JsonBody(body): JsonBody<UpdateRoot>,
) -> ApiResult<Json<RootView>> {
    let root = state
        .store
        .root_by_id(id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let label = body.label.as_deref().map(clean_label).transpose()?;
    state
        .store
        .update_root(id, label.as_deref(), body.enabled)
        .await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "root.update",
            Some(&root.path),
            Some(json!({"enabled": body.enabled})),
        )
        .await;
    let root = state
        .store
        .root_by_id(id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(root_view(root).await?))
}

pub async fn delete_root(
    State(state): State<AppState>,
    Admin(a): Admin,
    PathParams(id): PathParams<i64>,
) -> ApiResult<StatusCode> {
    let root = state
        .store
        .root_by_id(id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    state.store.delete_root(id).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "root.delete",
            Some(&root.path),
            None,
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct BrowseParams {
    #[serde(default)]
    path: String,
}

#[derive(Serialize)]
pub struct DirEntry {
    name: String,
    path: String,
    project_id: Option<i64>,
}

#[derive(Serialize)]
pub struct Browse {
    path: String,
    /// Path relative to the root ("" at the root itself).
    rel: String,
    entries: Vec<DirEntry>,
}

/// List subfolders of a root, to pick projects. Path-jailed to the root.
pub async fn browse_root(
    State(state): State<AppState>,
    _: Admin,
    PathParams(id): PathParams<i64>,
    QueryParams(p): QueryParams<BrowseParams>,
) -> ApiResult<Json<Browse>> {
    let root = state
        .store
        .root_by_id(id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let base = PathBuf::from(&root.path);
    let rel = p.path.clone();
    let (dir, names) = blocking(move || -> Result<_, PathError> {
        let dir = paths::resolve_within(&base, &rel)?;
        if !dir.is_dir() {
            return Err(PathError::NotADirectory);
        }
        let names = paths::list_dirs(&dir, 1000)?;
        Ok((dir, names))
    })
    .await??;
    let projects = state.store.list_projects().await?;
    let dir_s = dir.to_string_lossy().into_owned();
    let rel = dir
        .strip_prefix(&root.path)
        .map(|r| r.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(Json(Browse {
        entries: names
            .into_iter()
            .map(|name| {
                let path = dir.join(&name).to_string_lossy().into_owned();
                let project_id = projects.iter().find(|p| p.path == path).map(|p| p.id);
                DirEntry {
                    name,
                    path,
                    project_id,
                }
            })
            .collect(),
        path: dir_s,
        rel,
    }))
}

#[derive(Serialize)]
pub struct ProjectView {
    id: i64,
    root_id: i64,
    path: String,
    name: String,
    created_at: i64,
}

impl From<Project> for ProjectView {
    fn from(p: Project) -> Self {
        Self {
            id: p.id,
            root_id: p.root_id,
            path: p.path,
            name: p.name,
            created_at: p.created_at,
        }
    }
}

pub async fn list_projects(
    State(state): State<AppState>,
    _: Admin,
) -> ApiResult<Json<Vec<ProjectView>>> {
    Ok(Json(
        state
            .store
            .list_projects()
            .await?
            .into_iter()
            .map(Into::into)
            .collect(),
    ))
}

#[derive(Deserialize)]
pub struct CreateProject {
    path: String,
    #[serde(default)]
    name: Option<String>,
}

pub async fn create_project(
    State(state): State<AppState>,
    Admin(a): Admin,
    JsonBody(body): JsonBody<CreateProject>,
) -> ApiResult<(StatusCode, Json<ProjectView>)> {
    let raw = body.path.clone();
    let canonical = blocking(move || paths::canonical_dir(&raw)).await??;
    let roots: Vec<Root> = state
        .store
        .list_roots()
        .await?
        .into_iter()
        .filter(|r| r.enabled)
        .collect();
    let root = paths::containing_root(&canonical, &roots, |r| r.path.as_str())
        .ok_or(PathError::Outside)?;
    let path = canonical.to_string_lossy().into_owned();
    let default_name = canonical
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.clone());
    let name = match body
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        Some(n) if n.chars().count() <= 64 && !n.chars().any(char::is_control) => n.to_owned(),
        Some(_) => {
            return Err(ApiError::bad_request(
                "invalid_name",
                "Name: up to 64 characters.",
            ));
        }
        None => default_name,
    };
    let project = state
        .store
        .create_project(root.id, &path, &name)
        .await
        .map_err(|e| match e {
            codeport_store::StoreError::Conflict(_) => {
                ApiError::conflict("project_exists", "That folder is already a project.")
            }
            other => other.into(),
        })?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "project.create",
            Some(&path),
            None,
        )
        .await;
    Ok((StatusCode::CREATED, Json(project.into())))
}

pub async fn delete_project(
    State(state): State<AppState>,
    Admin(a): Admin,
    PathParams(id): PathParams<i64>,
) -> ApiResult<StatusCode> {
    let p = state
        .store
        .project_by_id(id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    state.store.delete_project(id).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "project.delete",
            Some(&p.path),
            None,
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn workspace_projects(
    State(state): State<AppState>,
    a: Authed,
    PathParams(slug): PathParams<String>,
) -> ApiResult<Json<Vec<ProjectView>>> {
    let w = access(&state, &a, &slug).await?;
    w.require(Action::View)?;
    Ok(Json(
        state
            .store
            .workspace_projects(w.ws.id)
            .await?
            .into_iter()
            .map(Into::into)
            .collect(),
    ))
}

pub async fn assign_project(
    State(state): State<AppState>,
    Admin(a): Admin,
    PathParams((slug, project_id)): PathParams<(String, i64)>,
) -> ApiResult<StatusCode> {
    let ws = state
        .store
        .workspace_by_slug(&slug)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let p = state
        .store
        .project_by_id(project_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    state.store.assign_project(ws.id, project_id).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "workspace.project.assign",
            Some(&slug),
            Some(json!({"project": p.path})),
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn unassign_project(
    State(state): State<AppState>,
    Admin(a): Admin,
    PathParams((slug, project_id)): PathParams<(String, i64)>,
) -> ApiResult<StatusCode> {
    let ws = state
        .store
        .workspace_by_slug(&slug)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if !state.store.unassign_project(ws.id, project_id).await? {
        return Err(ApiError::not_found());
    }
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "workspace.project.unassign",
            Some(&slug),
            Some(json!({"project_id": project_id})),
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// The project a user may use for `path`, if any (for sessions, files and git
/// in later phases). Admins may use every project under an enabled root.
pub async fn authorize_path(
    state: &AppState,
    user: &codeport_store::User,
    path: &str,
) -> ApiResult<Option<Project>> {
    let raw = path.to_owned();
    let Ok(canonical) = blocking(move || std::fs::canonicalize(raw)).await? else {
        return Ok(None);
    };
    let projects = if user.is_admin {
        let enabled: Vec<i64> = state
            .store
            .list_roots()
            .await?
            .into_iter()
            .filter(|r| r.enabled)
            .map(|r| r.id)
            .collect();
        state
            .store
            .list_projects()
            .await?
            .into_iter()
            .filter(|p| enabled.contains(&p.root_id))
            .collect()
    } else {
        state.store.user_projects(user.id).await?
    };
    Ok(paths::containing_root(&canonical, &projects, |p| p.path.as_str()).cloned())
}
