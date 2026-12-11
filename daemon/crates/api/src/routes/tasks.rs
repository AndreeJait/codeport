//! Background tasks: queue, list, cancel, remove a task's worktree, and the
//! "finished since" feed the web app turns into notifications. Usage reports
//! live here too.

use crate::{
    error::{ApiError, ApiResult, JsonBody, PathParams, QueryParams},
    routes::{
        files::workdir,
        live::{RunOptions, check_prompt, resolve},
        workspaces::{Action, WsAccess, access},
    },
    session::{Admin, Authed},
    state::AppState,
    tasks,
};
use axum::{Json, extract::State, http::StatusCode};
use codeport_store::{NewTask, Task, TaskOutcome, UsageBy, UsageQuery, UsageRow, now};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;

/// A task with what its live session is doing right now.
#[derive(Serialize)]
pub struct TaskView {
    #[serde(flatten)]
    task: Task,
    workspace: String,
    /// The session waits for a permission answer.
    needs_input: bool,
    /// The current user may cancel it / remove its worktree.
    can_manage: bool,
}

fn can_manage(w: &WsAccess, a: &Authed, t: &Task) -> bool {
    w.require(Action::Moderate).is_ok()
        || (t.created_by == Some(a.user.id) && w.require(Action::Operate).is_ok())
}

fn view(state: &AppState, w: &WsAccess, a: &Authed, task: Task) -> TaskView {
    let needs_input = task.status == "running"
        && task
            .session_id
            .as_deref()
            .and_then(|sid| state.live.get(sid))
            .is_some_and(|l| !l.view().pending_permissions.is_empty());
    TaskView {
        can_manage: can_manage(w, a, &task),
        workspace: w.ws.slug.clone(),
        needs_input,
        task,
    }
}

#[derive(Deserialize)]
pub struct ListParams {
    status: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

#[derive(Serialize)]
pub struct TaskList {
    tasks: Vec<TaskView>,
    has_more: bool,
}

/// `GET /api/workspaces/{slug}/tasks?status=&limit=&offset=`
pub async fn list(
    State(state): State<AppState>,
    a: Authed,
    PathParams(slug): PathParams<String>,
    QueryParams(q): QueryParams<ListParams>,
) -> ApiResult<Json<TaskList>> {
    let w = access(&state, &a, &slug).await?;
    w.require(Action::View)?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let mut rows = state
        .store
        .workspace_tasks(
            w.ws.id,
            q.status.as_deref(),
            limit + 1,
            q.offset.unwrap_or(0).max(0),
        )
        .await?;
    let has_more = rows.len() > usize::try_from(limit).unwrap_or(usize::MAX);
    rows.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    let tasks = rows.into_iter().map(|t| view(&state, &w, &a, t)).collect();
    Ok(Json(TaskList { tasks, has_more }))
}

#[derive(Deserialize)]
pub struct CreateTask {
    project_id: i64,
    prompt: String,
    title: Option<String>,
    /// Run in a new git worktree on branch `codeport/task-<id>`.
    #[serde(default)]
    worktree: bool,
    #[serde(flatten)]
    options: RunOptions,
}

/// A title from the first line of the prompt.
fn default_title(prompt: &str) -> String {
    let line = prompt
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("Task")
        .trim();
    let mut t: String = line.chars().take(80).collect();
    if line.chars().count() > 80 {
        t.push('…');
    }
    t
}

/// `POST /api/workspaces/{slug}/tasks`: queue a task.
pub async fn create(
    State(state): State<AppState>,
    a: Authed,
    PathParams(slug): PathParams<String>,
    JsonBody(body): JsonBody<CreateTask>,
) -> ApiResult<(StatusCode, Json<TaskView>)> {
    check_prompt(&body.prompt)?;
    if body.prompt.trim().is_empty() {
        return Err(ApiError::bad_request(
            "prompt_required",
            "Describe the task.",
        ));
    }
    // Same checks as for opening the project's files: member with Operate,
    // project in the workspace, root enabled, folder present.
    let wd = workdir(&state, &a, &slug, body.project_id, None, Action::Operate).await?;
    let w = wd.access;
    let r = resolve(&a, &w.ws, &body.options)?;
    let title = body
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map_or_else(
            || default_title(&body.prompt),
            |t| t.chars().take(200).collect(),
        );
    let task = state
        .store
        .create_task(&NewTask {
            workspace_id: w.ws.id,
            project_id: body.project_id,
            created_by: a.user.id,
            title: &title,
            prompt: &body.prompt,
            model: r.model.as_deref(),
            permission_mode: &r.permission_mode,
            budget_usd: r.max_budget_usd,
            use_worktree: body.worktree,
            ..NewTask::default()
        })
        .await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "task.create",
            Some(&task.id.to_string()),
            Some(
                json!({"workspace": w.ws.slug, "project_id": body.project_id,
                        "worktree": body.worktree, "permission_mode": r.permission_mode}),
            ),
        )
        .await;
    state.tasks.kick();
    Ok((StatusCode::CREATED, Json(view(&state, &w, &a, task))))
}

/// The task and the caller's access to its workspace.
async fn task_access(state: &AppState, a: &Authed, id: i64) -> ApiResult<(Task, WsAccess)> {
    let task = state
        .store
        .task(id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let ws = state
        .store
        .workspace_by_id(task.workspace_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let w = access(state, a, &ws.slug).await?;
    w.require(Action::View)?;
    Ok((task, w))
}

/// `GET /api/tasks/{id}`
pub async fn get(
    State(state): State<AppState>,
    a: Authed,
    PathParams(id): PathParams<i64>,
) -> ApiResult<Json<TaskView>> {
    let (task, w) = task_access(&state, &a, id).await?;
    Ok(Json(view(&state, &w, &a, task)))
}

fn forbid_manage() -> ApiError {
    ApiError::forbidden(
        "not_allowed",
        "Only the task's creator or a workspace owner can do this.",
    )
}

/// `POST /api/tasks/{id}/cancel`: a queued task is dropped, a running one stopped.
pub async fn cancel(
    State(state): State<AppState>,
    a: Authed,
    PathParams(id): PathParams<i64>,
) -> ApiResult<Json<TaskView>> {
    let (task, w) = task_access(&state, &a, id).await?;
    if !can_manage(&w, &a, &task) {
        return Err(forbid_manage());
    }
    let o = TaskOutcome {
        status: "cancelled",
        error: Some(&format!("Cancelled by {}.", a.user.username)),
        ..Default::default()
    };
    if !state.store.finish_task(id, &o).await? {
        return Err(ApiError::conflict(
            "task_finished",
            "The task has already finished.",
        ));
    }
    if let Some(live) = task
        .session_id
        .as_deref()
        .and_then(|sid| state.live.get(sid))
    {
        live.stop();
    }
    tokio::spawn(crate::automation::task_ended(state.clone(), id));
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "task.cancel",
            Some(&id.to_string()),
            None,
        )
        .await;
    state.tasks.kick();
    let task = state
        .store
        .task(id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(view(&state, &w, &a, task)))
}

/// `DELETE /api/tasks/{id}/worktree`: remove a finished task's worktree (its
/// branch stays, with any commits).
pub async fn remove_worktree(
    State(state): State<AppState>,
    a: Authed,
    PathParams(id): PathParams<i64>,
) -> ApiResult<StatusCode> {
    let (task, w) = task_access(&state, &a, id).await?;
    if !can_manage(&w, &a, &task) {
        return Err(forbid_manage());
    }
    if !codeport_store::tasks::FINAL.contains(&task.status.as_str()) {
        return Err(ApiError::conflict("task_running", "Cancel the task first."));
    }
    let Some(wt) = task.worktree.clone() else {
        return Err(ApiError::conflict(
            "no_worktree",
            "This task has no worktree.",
        ));
    };
    // Resolves the project and checks the worktree lies inside it.
    let wd = workdir(
        &state,
        &a,
        &w.ws.slug,
        task.project_id,
        None,
        Action::Operate,
    )
    .await?;
    let wt = PathBuf::from(wt);
    if wt != wd.dir.join(tasks::WORKTREE_DIR).join(format!("task-{id}")) {
        return Err(ApiError::conflict(
            "worktree_unknown",
            "Not this task's Codeport worktree.",
        ));
    }
    tasks::remove_worktree(&wd.dir, &wt)
        .await
        .map_err(|e| ApiError::conflict("worktree_remove_failed", e))?;
    state.store.clear_task_worktree(id).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "task.worktree.remove",
            Some(&id.to_string()),
            Some(json!({"worktree": wt, "branch": task.branch})),
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct FinishedParams {
    since: i64,
}

#[derive(Serialize)]
pub struct Finished {
    tasks: Vec<Task>,
    /// Pass back as `since` next time.
    now: i64,
}

/// `GET /api/me/tasks/finished?since=`: the caller's tasks that finished
/// after `since` (unix seconds), for notifications.
pub async fn finished(
    State(state): State<AppState>,
    a: Authed,
    QueryParams(q): QueryParams<FinishedParams>,
) -> ApiResult<Json<Finished>> {
    let now = now();
    let tasks = state.store.finished_tasks_for(a.user.id, q.since).await?;
    Ok(Json(Finished { tasks, now }))
}

#[derive(Deserialize)]
pub struct UsageParams {
    by: Option<String>,
    days: Option<i64>,
}

fn usage_by(raw: Option<&str>, allowed: &[&str]) -> ApiResult<UsageBy> {
    let by = raw.unwrap_or("user");
    if !allowed.contains(&by) {
        return Err(ApiError::bad_request("invalid_group", "Unknown grouping."));
    }
    Ok(match by {
        "project" => UsageBy::Project,
        "workspace" => UsageBy::Workspace,
        "day" => UsageBy::Day,
        _ => UsageBy::User,
    })
}

/// `GET /api/workspaces/{slug}/usage?by=user|project|day&days=30`
pub async fn workspace_usage(
    State(state): State<AppState>,
    a: Authed,
    PathParams(slug): PathParams<String>,
    QueryParams(q): QueryParams<UsageParams>,
) -> ApiResult<Json<Vec<UsageRow>>> {
    let w = access(&state, &a, &slug).await?;
    w.require(Action::View)?;
    let by = usage_by(q.by.as_deref(), &["user", "project", "day"])?;
    Ok(Json(
        state
            .store
            .usage(&UsageQuery {
                by,
                days: q.days.unwrap_or(30),
                workspace_id: Some(w.ws.id),
            })
            .await?,
    ))
}

/// `GET /api/admin/usage?by=user|project|workspace|day&days=30`: everything.
pub async fn admin_usage(
    State(state): State<AppState>,
    _: Admin,
    QueryParams(q): QueryParams<UsageParams>,
) -> ApiResult<Json<Vec<UsageRow>>> {
    let by = usage_by(q.by.as_deref(), &["user", "project", "workspace", "day"])?;
    Ok(Json(
        state
            .store
            .usage(&UsageQuery {
                by,
                days: q.days.unwrap_or(30),
                workspace_id: None,
            })
            .await?,
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn titles() {
        assert_eq!(
            super::default_title("\n  Fix the login bug \nmore"),
            "Fix the login bug"
        );
        assert!(super::default_title(&"x".repeat(100)).ends_with('…'));
    }
}
