//! Scheduled tasks and webhooks: managing them (signed-in members) and the
//! public trigger endpoint (`/api/hooks/{id}`, authenticated by a bearer token).

use crate::{
    automation::{self, CronSpec, Source},
    error::{ApiError, ApiResult, JsonBody, PathParams, QueryParams},
    net::ClientIp,
    routes::{
        files::workdir,
        live::{RunOptions, check_prompt, resolve},
        workspaces::{Action, WsAccess, access},
    },
    session::Authed,
    state::AppState,
};
use axum::{
    Extension, Json,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, header},
};
use codeport_store::{Preset, Schedule, Webhook, now};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

fn can_manage(w: &WsAccess, a: &Authed, created_by: i64) -> bool {
    w.require(Action::Moderate).is_ok()
        || (created_by == a.user.id && w.require(Action::Operate).is_ok())
}

fn require_manage(w: &WsAccess, a: &Authed, created_by: i64) -> ApiResult<()> {
    if can_manage(w, a, created_by) {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "insufficient_role",
            "Only its creator or a workspace owner can change this.",
        ))
    }
}

fn clean_name(name: &str) -> ApiResult<String> {
    let n: String = name.trim().chars().take(100).collect();
    if n.is_empty() {
        return Err(ApiError::bad_request("name_required", "Give it a name."));
    }
    Ok(n)
}

/// Check a preset as the caller would run it now (project, mode, model, budget).
async fn check_preset(
    state: &AppState,
    a: &Authed,
    slug: &str,
    project_id: i64,
    prompt: &str,
    worktree: bool,
    options: RunOptions,
) -> ApiResult<(WsAccess, Preset)> {
    // Webhooks may leave the prompt empty (the caller's input becomes it).
    if !prompt.trim().is_empty() {
        check_prompt(prompt)?;
    }
    let wd = workdir(state, a, slug, project_id, None, Action::Operate).await?;
    resolve(a, &wd.access.ws, &options)?;
    Ok((
        wd.access,
        Preset {
            project_id,
            prompt: prompt.trim().to_owned(),
            model: options.model.filter(|m| !m.trim().is_empty()),
            permission_mode: options.permission_mode,
            budget_usd: options.max_budget_usd,
            use_worktree: worktree,
        },
    ))
}

// ---------------------------------------------------------------- schedules

#[derive(Serialize)]
pub struct ScheduleView {
    #[serde(flatten)]
    schedule: Schedule,
    workspace: String,
    /// Plain-English cron summary.
    description: String,
    can_manage: bool,
}

fn schedule_view(w: &WsAccess, a: &Authed, s: Schedule) -> ScheduleView {
    let description = CronSpec::parse(&s.cron, &s.timezone)
        .map(|c| c.describe())
        .unwrap_or_default();
    ScheduleView {
        can_manage: can_manage(w, a, s.created_by),
        workspace: w.ws.slug.clone(),
        description,
        schedule: s,
    }
}

#[derive(Deserialize)]
pub struct ScheduleBody {
    name: String,
    project_id: i64,
    prompt: String,
    cron: String,
    #[serde(default = "utc")]
    timezone: String,
    #[serde(default)]
    worktree: bool,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(flatten)]
    options: RunOptions,
}

fn utc() -> String {
    "UTC".to_owned()
}
fn yes() -> bool {
    true
}

fn parse_cron(cron: &str, tz: &str) -> ApiResult<CronSpec> {
    CronSpec::parse(cron, tz).map_err(|m| ApiError::bad_request("invalid_schedule", m))
}

/// `GET /api/workspaces/{slug}/schedules`
pub async fn list_schedules(
    State(state): State<AppState>,
    a: Authed,
    PathParams(slug): PathParams<String>,
) -> ApiResult<Json<Vec<ScheduleView>>> {
    let w = access(&state, &a, &slug).await?;
    w.require(Action::View)?;
    let rows = state.store.workspace_schedules(w.ws.id).await?;
    Ok(Json(
        rows.into_iter().map(|s| schedule_view(&w, &a, s)).collect(),
    ))
}

/// `POST /api/workspaces/{slug}/schedules`
pub async fn create_schedule(
    State(state): State<AppState>,
    a: Authed,
    PathParams(slug): PathParams<String>,
    JsonBody(b): JsonBody<ScheduleBody>,
) -> ApiResult<(StatusCode, Json<ScheduleView>)> {
    let name = clean_name(&b.name)?;
    check_prompt(&b.prompt)?;
    let spec = parse_cron(&b.cron, &b.timezone)?;
    let (w, preset) = check_preset(
        &state,
        &a,
        &slug,
        b.project_id,
        &b.prompt,
        b.worktree,
        b.options,
    )
    .await?;
    let next = if b.enabled {
        Some(
            spec.next_run(now())
                .map_err(|m| ApiError::bad_request("invalid_schedule", m))?,
        )
    } else {
        None
    };
    let s = state
        .store
        .create_schedule(
            w.ws.id,
            a.user.id,
            &name,
            b.cron.trim(),
            b.timezone.trim(),
            &preset,
            next,
        )
        .await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "schedule.create",
            Some(&s.id.to_string()),
            Some(json!({"workspace": w.ws.slug, "cron": s.cron, "timezone": s.timezone})),
        )
        .await;
    Ok((StatusCode::CREATED, Json(schedule_view(&w, &a, s))))
}

async fn schedule_access(state: &AppState, a: &Authed, id: i64) -> ApiResult<(Schedule, WsAccess)> {
    let s = state
        .store
        .schedule(id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let ws = state
        .store
        .workspace_by_id(s.workspace_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let w = access(state, a, &ws.slug).await?;
    w.require(Action::View)?;
    Ok((s, w))
}

/// `PUT /api/schedules/{id}`: replace its settings. It keeps running as its creator.
pub async fn update_schedule(
    State(state): State<AppState>,
    a: Authed,
    PathParams(id): PathParams<i64>,
    JsonBody(b): JsonBody<ScheduleBody>,
) -> ApiResult<Json<ScheduleView>> {
    let (s, w) = schedule_access(&state, &a, id).await?;
    require_manage(&w, &a, s.created_by)?;
    let name = clean_name(&b.name)?;
    check_prompt(&b.prompt)?;
    let spec = parse_cron(&b.cron, &b.timezone)?;
    let (w, preset) = check_preset(
        &state,
        &a,
        &w.ws.slug,
        b.project_id,
        &b.prompt,
        b.worktree,
        b.options,
    )
    .await?;
    let next = if b.enabled {
        Some(
            spec.next_run(now())
                .map_err(|m| ApiError::bad_request("invalid_schedule", m))?,
        )
    } else {
        None
    };
    state
        .store
        .update_schedule(id, &name, b.cron.trim(), b.timezone.trim(), &preset, next)
        .await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "schedule.update",
            Some(&id.to_string()),
            None,
        )
        .await;
    let s = state
        .store
        .schedule(id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(schedule_view(&w, &a, s)))
}

/// `DELETE /api/schedules/{id}` (its past tasks stay).
pub async fn delete_schedule(
    State(state): State<AppState>,
    a: Authed,
    PathParams(id): PathParams<i64>,
) -> ApiResult<StatusCode> {
    let (s, w) = schedule_access(&state, &a, id).await?;
    require_manage(&w, &a, s.created_by)?;
    state.store.delete_schedule(id).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "schedule.delete",
            Some(&id.to_string()),
            None,
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/schedules/{id}/run`: queue a run now; the timetable is unchanged.
pub async fn run_schedule(
    State(state): State<AppState>,
    a: Authed,
    PathParams(id): PathParams<i64>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let (s, w) = schedule_access(&state, &a, id).await?;
    require_manage(&w, &a, s.created_by)?;
    let task = automation::run_schedule(&state, &s)
        .await
        .map_err(|m| ApiError::conflict("schedule_not_run", m))?;
    state
        .store
        .schedule_ran(id, now(), Some(task.id), None, s.next_run_at)
        .await?;
    Ok((StatusCode::CREATED, Json(json!({"task_id": task.id}))))
}

#[derive(Deserialize)]
pub struct PreviewParams {
    cron: String,
    timezone: Option<String>,
}

/// `GET /api/schedules/preview?cron=&timezone=`: check a schedule and show its next runs.
pub async fn preview(
    _a: Authed,
    QueryParams(q): QueryParams<PreviewParams>,
) -> ApiResult<Json<Value>> {
    let spec = parse_cron(&q.cron, q.timezone.as_deref().unwrap_or("UTC"))?;
    let runs = spec
        .next_runs(now(), 5)
        .map_err(|m| ApiError::bad_request("invalid_schedule", m))?;
    Ok(Json(
        json!({"description": spec.describe(), "next_runs": runs}),
    ))
}

// ----------------------------------------------------------------- webhooks

#[derive(Serialize)]
pub struct WebhookView {
    #[serde(flatten)]
    webhook: Webhook,
    workspace: String,
    /// Path to POST to, relative to the site (`/api/hooks/{id}`).
    path: String,
    can_manage: bool,
    /// Only right after creating or rotating: shown once.
    #[serde(skip_serializing_if = "Option::is_none")]
    token: Option<String>,
}

fn webhook_view(w: &WsAccess, a: &Authed, h: Webhook, token: Option<String>) -> WebhookView {
    WebhookView {
        can_manage: can_manage(w, a, h.created_by),
        workspace: w.ws.slug.clone(),
        path: format!("/api/hooks/{}", h.id),
        token,
        webhook: h,
    }
}

#[derive(Deserialize)]
pub struct WebhookBody {
    name: String,
    project_id: i64,
    #[serde(default)]
    prompt: String,
    #[serde(default)]
    worktree: bool,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default = "three")]
    max_queued: i64,
    #[serde(flatten)]
    options: RunOptions,
}

fn three() -> i64 {
    3
}

fn check_max_queued(n: i64) -> ApiResult<i64> {
    if (1..=20).contains(&n) {
        Ok(n)
    } else {
        Err(ApiError::bad_request(
            "invalid_max_queued",
            "Allow between 1 and 20 runs at once.",
        ))
    }
}

/// `GET /api/workspaces/{slug}/webhooks`
pub async fn list_webhooks(
    State(state): State<AppState>,
    a: Authed,
    PathParams(slug): PathParams<String>,
) -> ApiResult<Json<Vec<WebhookView>>> {
    let w = access(&state, &a, &slug).await?;
    w.require(Action::View)?;
    let rows = state.store.workspace_webhooks(w.ws.id).await?;
    Ok(Json(
        rows.into_iter()
            .map(|h| webhook_view(&w, &a, h, None))
            .collect(),
    ))
}

/// `POST /api/workspaces/{slug}/webhooks`: the response carries the token, once.
pub async fn create_webhook(
    State(state): State<AppState>,
    a: Authed,
    PathParams(slug): PathParams<String>,
    JsonBody(b): JsonBody<WebhookBody>,
) -> ApiResult<(StatusCode, Json<WebhookView>)> {
    let name = clean_name(&b.name)?;
    let max = check_max_queued(b.max_queued)?;
    let (w, preset) = check_preset(
        &state,
        &a,
        &slug,
        b.project_id,
        &b.prompt,
        b.worktree,
        b.options,
    )
    .await?;
    let (token, hash) = automation::new_token();
    let h = state
        .store
        .create_webhook(w.ws.id, a.user.id, &name, &hash, &preset, max)
        .await?;
    if !b.enabled {
        state
            .store
            .update_webhook(h.id, &name, &preset, false, max)
            .await?;
    }
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "webhook.create",
            Some(&h.id.to_string()),
            Some(json!({"workspace": w.ws.slug})),
        )
        .await;
    let h = state
        .store
        .webhook(h.id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok((
        StatusCode::CREATED,
        Json(webhook_view(&w, &a, h, Some(token))),
    ))
}

async fn webhook_access(state: &AppState, a: &Authed, id: i64) -> ApiResult<(Webhook, WsAccess)> {
    let h = state
        .store
        .webhook(id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let ws = state
        .store
        .workspace_by_id(h.workspace_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let w = access(state, a, &ws.slug).await?;
    w.require(Action::View)?;
    Ok((h, w))
}

/// `PUT /api/webhooks/{id}`
pub async fn update_webhook(
    State(state): State<AppState>,
    a: Authed,
    PathParams(id): PathParams<i64>,
    JsonBody(b): JsonBody<WebhookBody>,
) -> ApiResult<Json<WebhookView>> {
    let (h, w) = webhook_access(&state, &a, id).await?;
    require_manage(&w, &a, h.created_by)?;
    let name = clean_name(&b.name)?;
    let max = check_max_queued(b.max_queued)?;
    let (w, preset) = check_preset(
        &state,
        &a,
        &w.ws.slug,
        b.project_id,
        &b.prompt,
        b.worktree,
        b.options,
    )
    .await?;
    state
        .store
        .update_webhook(id, &name, &preset, b.enabled, max)
        .await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "webhook.update",
            Some(&id.to_string()),
            None,
        )
        .await;
    let h = state
        .store
        .webhook(id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(webhook_view(&w, &a, h, None)))
}

/// `POST /api/webhooks/{id}/rotate`: a new token; the old one stops working.
pub async fn rotate_webhook(
    State(state): State<AppState>,
    a: Authed,
    PathParams(id): PathParams<i64>,
) -> ApiResult<Json<WebhookView>> {
    let (h, w) = webhook_access(&state, &a, id).await?;
    require_manage(&w, &a, h.created_by)?;
    let (token, hash) = automation::new_token();
    state.store.set_webhook_secret(id, &hash).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "webhook.rotate",
            Some(&id.to_string()),
            None,
        )
        .await;
    let h = state
        .store
        .webhook(id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(webhook_view(&w, &a, h, Some(token))))
}

/// `DELETE /api/webhooks/{id}` (its past tasks stay).
pub async fn delete_webhook(
    State(state): State<AppState>,
    a: Authed,
    PathParams(id): PathParams<i64>,
) -> ApiResult<StatusCode> {
    let (h, w) = webhook_access(&state, &a, id).await?;
    require_manage(&w, &a, h.created_by)?;
    state.store.delete_webhook(id).await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "webhook.delete",
            Some(&id.to_string()),
            None,
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

// ------------------------------------------------------ public trigger API

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

/// The webhook if the bearer token matches. Failures count against the
/// sign-in rate limit and all look the same (no hint whether the id exists).
async fn authenticate(
    state: &AppState,
    ip: &ClientIp,
    headers: &HeaderMap,
    id: i64,
) -> ApiResult<Webhook> {
    let denied = || {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_token",
            "Invalid webhook token.",
        )
    };
    let given = bearer(headers).map(automation::token_hash);
    let hook = state.store.webhook(id).await?;
    let ok = match (&hook, &given) {
        (Some(h), Some(g)) => {
            use subtle::ConstantTimeEq;
            bool::from(h.secret_hash.as_slice().ct_eq(g.as_slice()))
        }
        _ => false,
    };
    if !ok {
        state.limits.check_auth(ip.as_deref())?;
        tracing::warn!(
            ip = ip.as_deref(),
            webhook = id,
            "webhook call with a wrong token"
        );
        return Err(denied());
    }
    Ok(hook.expect("checked above"))
}

#[derive(Deserialize, Default)]
pub struct TriggerBody {
    /// Text for the prompt template (`{{input}}`, or appended).
    input: Option<String>,
    title: Option<String>,
    /// POSTed the task's outcome when it ends (e.g. an n8n "Wait" resume URL).
    callback_url: Option<String>,
}

/// `POST /api/hooks/{id}` with `Authorization: Bearer <token>`: queue a task.
pub async fn trigger(
    State(state): State<AppState>,
    Extension(ip): Extension<ClientIp>,
    PathParams(id): PathParams<i64>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let hook = authenticate(&state, &ip, &headers, id).await?;
    let b: TriggerBody = if body.iter().all(u8::is_ascii_whitespace) {
        TriggerBody::default()
    } else {
        serde_json::from_slice(&body).map_err(|e| {
            ApiError::bad_request("invalid_body", format!("Expected a JSON object: {e}."))
        })?
    };
    if !hook.enabled {
        return Err(ApiError::forbidden(
            "webhook_disabled",
            "This webhook is turned off.",
        ));
    }
    if let Some(cb) = b.callback_url.as_deref() {
        if !automation::valid_callback(cb) {
            return Err(ApiError::bad_request(
                "invalid_callback_url",
                "callback_url must be an http(s) URL.",
            ));
        }
    }
    if state.store.webhook_active_tasks(hook.id).await? >= hook.max_queued {
        return Err(ApiError::too_many("too_many_runs", 60));
    }
    let prompt = automation::webhook_prompt(&hook.prompt, b.input.as_deref());
    let title: String = b
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or(&hook.name)
        .chars()
        .take(200)
        .collect();
    let preset = Preset {
        project_id: hook.project_id,
        prompt: prompt.clone(),
        model: hook.model.clone(),
        permission_mode: hook.permission_mode.clone(),
        budget_usd: hook.budget_usd,
        use_worktree: hook.use_worktree,
    };
    let source = Source::Webhook {
        id: hook.id,
        callback_url: b.callback_url.as_deref(),
    };
    let task = automation::queue_as(
        &state,
        hook.created_by,
        hook.workspace_id,
        &preset,
        &prompt,
        &title,
        source,
    )
    .await
    .map_err(|m| ApiError::conflict("webhook_not_run", m))?;
    state.store.touch_webhook(hook.id).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "task_id": task.id,
            "status": task.status,
            "status_url": format!("/api/hooks/{}/tasks/{}", hook.id, task.id),
        })),
    ))
}

/// `GET /api/hooks/{id}/tasks/{task_id}` with the same token: a task's outcome.
pub async fn task_status(
    State(state): State<AppState>,
    Extension(ip): Extension<ClientIp>,
    PathParams((id, task_id)): PathParams<(i64, i64)>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let hook = authenticate(&state, &ip, &headers, id).await?;
    let task = state
        .store
        .task(task_id)
        .await?
        .filter(|t| t.webhook_id == Some(hook.id))
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(automation::task_report(&task)))
}
