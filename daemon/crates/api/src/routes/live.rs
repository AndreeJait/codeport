//! Live session traffic: the event stream (Server-Sent Events) and the
//! actions that drive a `claude` process: start, prompt (resuming when the
//! process is gone), answer permission prompts, interrupt, stop.
//!
//! SSE instead of WebSockets (decision D24): it is plain HTTP, so it goes
//! through the web app's `/api` proxy and Cloudflare unchanged, carries the
//! same cookie/CSRF/RBAC checks as every other route, and browsers reconnect
//! by themselves with `Last-Event-ID`.

use crate::{
    error::{ApiError, ApiResult, JsonBody, PathParams, QueryParams},
    live::{EventBody, LiveError, LiveEvent, LiveSession, StartSpec, StateView, Subscription},
    routes::{
        folders::authorize_path,
        sessions::{SessionAccess, session_access},
        workspaces::{Action, access},
    },
    session::Authed,
    state::AppState,
};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use codeport_claude::protocol::{self, Decision, Launch};
use codeport_store::Workspace;
use futures_util::{Stream, StreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{convert::Infallible, path::PathBuf, sync::Arc, time::Duration};
use tokio_stream::wrappers::{BroadcastStream, errors::BroadcastStreamRecvError};

#[derive(Deserialize)]
pub struct EventsParams {
    /// `<generation>:<seq>` of the last event seen (same as `Last-Event-ID`).
    since: Option<String>,
}

/// Where a client wants to resume.
#[derive(Debug, PartialEq, Eq)]
enum Cursor {
    /// First connection: state + the turn in progress.
    Fresh,
    /// Same process: events after `seq`.
    After(u64),
    /// A previous process: the client missed things and must reload.
    Stale,
}

fn cursor(raw: Option<&str>, generation: &str) -> Cursor {
    let Some(raw) = raw.filter(|r| !r.is_empty()) else {
        return Cursor::Fresh;
    };
    match raw.split_once(':') {
        Some((g, seq)) if g == generation => seq.parse().map_or(Cursor::Stale, Cursor::After),
        _ => Cursor::Stale,
    }
}

fn sse_event(name: &str, id: Option<String>, data: &impl serde::Serialize) -> Event {
    let ev = Event::default()
        .event(name)
        .data(serde_json::to_string(data).unwrap_or_else(|_| "null".into()));
    match id {
        Some(id) => ev.id(id),
        None => ev,
    }
}

fn live_event(generation: &str, e: &LiveEvent) -> Event {
    sse_event("live", Some(format!("{generation}:{}", e.seq)), e)
}

/// `GET /api/sessions/{sid}/events?since=`: `state` (snapshot), then `live`
/// events. `reset` means events were missed: reload the history, then go on.
/// The stream ends when the process does; the client reconnects (`retry`).
pub async fn events(
    State(state): State<AppState>,
    a: Authed,
    PathParams(sid): PathParams<String>,
    QueryParams(q): QueryParams<EventsParams>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let s = session_access(&state, &a, &sid).await?;
    s.require(Action::View)?;
    let last_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or(q.since);

    let body: std::pin::Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>> =
        match state.live.get(&sid) {
            Some(live) => Box::pin(live_stream(&live, last_id.as_deref())),
            None => {
                let offline = serde_json::json!({"session_id": sid, "alive": false, "busy": false,
                    "pending_permissions": []});
                Box::pin(stream::iter([Ok(sse_event("state", None, &offline))]))
            }
        };
    let sse = Sse::new(body.chain(stream::iter([Ok(
        Event::default().retry(Duration::from_secs(3)),
    )])))
    .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)));
    let mut res = sse.into_response();
    let h = res.headers_mut();
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-store"),
    );
    h.insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(res)
}

fn live_stream(
    live: &Arc<LiveSession>,
    last_id: Option<&str>,
) -> impl Stream<Item = Result<Event, Infallible>> + Send + use<> {
    let generation = live.generation.clone();
    let (sub, reset): (Subscription, bool) = match cursor(last_id, &generation) {
        Cursor::After(seq) => {
            let sub = live.subscribe(Some(seq));
            let reset = !sub.complete;
            (sub, reset)
        }
        Cursor::Stale => (live.subscribe_current_turn(), true),
        Cursor::Fresh => (live.subscribe_current_turn(), false),
    };
    let snapshot: StateView = live.view();
    let mut head = vec![sse_event(
        "state",
        Some(format!("{generation}:{}", snapshot.last_seq)),
        &snapshot,
    )];
    if reset {
        head.insert(0, sse_event("reset", None, &serde_json::json!({})));
    }
    // Events already in the snapshot's past are skipped by the client by seq.
    let backlog: Vec<Event> = sub
        .backlog
        .iter()
        .map(|e| live_event(&generation, e))
        .collect();
    let g = generation.clone();
    let tail = BroadcastStream::new(sub.rx)
        .map(move |r| match r {
            Ok(e) => (
                live_event(&g, &e),
                matches!(&e.body, EventBody::State { state } if !state.alive),
            ),
            // Too slow: events were dropped. Tell the client and end the stream.
            Err(BroadcastStreamRecvError::Lagged(_)) => {
                (sse_event("reset", None, &serde_json::json!({})), true)
            }
        })
        // Stop after the process ended or after a reset (inclusive).
        .scan(false, |done, (ev, last)| {
            if *done {
                return std::future::ready(None);
            }
            *done = last;
            std::future::ready(Some(ev))
        });
    stream::iter(head.into_iter().chain(backlog).map(Ok)).chain(tail.map(Ok))
}

// ---------------------------------------------------------------- actions

/// Longest prompt accepted.
pub const MAX_PROMPT_CHARS: usize = 100_000;

impl From<LiveError> for ApiError {
    fn from(e: LiveError) -> Self {
        match e {
            LiveError::Gone => Self::conflict("not_running", "The session is not running."),
            LiveError::NotPending => Self::not_found(),
            LiveError::Busy(_) => Self::conflict(
                "too_many_sessions",
                "Too many sessions are running. Stop one or try again later.",
            ),
            LiveError::Spawn(e) => {
                tracing::error!(error = %e, "could not start claude");
                Self::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "claude_unavailable",
                    "Claude Code could not be started on the server.",
                )
            }
        }
    }
}

pub fn check_prompt(text: &str) -> ApiResult<()> {
    if text.trim().is_empty() {
        return Err(ApiError::bad_request(
            "empty_prompt",
            "Write a message first.",
        ));
    }
    if text.chars().count() > MAX_PROMPT_CHARS {
        return Err(ApiError::bad_request(
            "prompt_too_long",
            "The message is too long.",
        ));
    }
    Ok(())
}

/// Model names/aliases as the CLI takes them (`sonnet`, `claude-x-1[1m]`, ...).
/// Must not start with `-`, so it can never be read as a CLI option.
fn valid_model(m: &str) -> bool {
    m.starts_with(|c: char| c.is_ascii_alphanumeric())
        && m.len() <= 100
        && m.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.:[]/@".contains(c))
}

/// Options a caller may set when starting or resuming.
#[derive(Debug, Default, Deserialize)]
pub struct RunOptions {
    pub model: Option<String>,
    pub permission_mode: Option<String>,
    pub max_budget_usd: Option<f64>,
}

/// Options checked against the caller and the workspace's defaults and limits.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub permission_mode: String,
    pub model: Option<String>,
    pub max_budget_usd: Option<f64>,
}

/// Build the CLI launch from workspace defaults plus the caller's options.
fn launch(
    a: &Authed,
    ws: &Workspace,
    session_id: String,
    resume: bool,
    o: &RunOptions,
) -> ApiResult<Launch> {
    Ok(build_launch(ws, session_id, resume, &resolve(a, ws, o)?))
}

/// Check run options for `a` in `ws`, applying the workspace's defaults.
pub fn resolve(a: &Authed, ws: &Workspace, o: &RunOptions) -> ApiResult<Resolved> {
    resolve_for(a.user.is_admin, ws, o)
}

/// [`resolve`] for a user who is not making a request (schedules, webhooks).
pub fn resolve_for(is_admin: bool, ws: &Workspace, o: &RunOptions) -> ApiResult<Resolved> {
    let mode_raw = o
        .permission_mode
        .as_deref()
        .unwrap_or(&ws.default_permission_mode);
    let mode = protocol::cli_permission_mode(mode_raw).ok_or_else(|| {
        ApiError::bad_request("invalid_permission_mode", "Unknown permission mode.")
    })?;
    if mode == "bypassPermissions" && !is_admin {
        return Err(ApiError::forbidden(
            "admin_required",
            "Only admins can skip permission checks.",
        ));
    }
    let model = o.model.clone().or_else(|| ws.default_model.clone());
    if model.as_deref().is_some_and(|m| !valid_model(m)) {
        return Err(ApiError::bad_request(
            "invalid_model",
            "Invalid model name.",
        ));
    }
    let budget = match (o.max_budget_usd, ws.budget_usd_per_task) {
        (Some(b), _) if !(b > 0.0 && b <= 10_000.0) => {
            return Err(ApiError::bad_request("invalid_budget", "Invalid budget."));
        }
        (Some(b), Some(cap)) if b > cap => {
            return Err(ApiError::bad_request(
                "budget_over_limit",
                "The budget is above the workspace limit.",
            ));
        }
        (Some(b), _) => Some(b),
        (None, cap) => cap,
    };
    Ok(Resolved {
        permission_mode: mode.to_owned(),
        model,
        max_budget_usd: budget,
    })
}

/// The CLI launch for resolved options, with the workspace's permission rules.
pub fn build_launch(ws: &Workspace, session_id: String, resume: bool, r: &Resolved) -> Launch {
    let rules = |raw: &str| serde_json::from_str::<Vec<String>>(raw).unwrap_or_default();
    Launch {
        session_id,
        resume,
        permission_mode: r.permission_mode.clone(),
        model: r.model.clone(),
        max_budget_usd: r.max_budget_usd,
        settings: Some(protocol::settings(
            &rules(&ws.ask_rules_json),
            &rules(&ws.deny_rules_json),
            ws.allow_bash,
            ws.attribution_enabled,
        )),
    }
}

/// Start a process, respecting the workspace's concurrency cap.
fn start(state: &AppState, ws: &Workspace, spec: StartSpec) -> ApiResult<Arc<LiveSession>> {
    if state.terminals.holds_session(&spec.launch.session_id) {
        return Err(ApiError::conflict(
            "session_in_terminal",
            "This session is open in a terminal. Close the terminal first.",
        ));
    }
    if let Some(cap) = ws.max_concurrent.filter(|c| *c > 0) {
        let running = state.live.count_in_workspace(ws.id);
        if i64::try_from(running).unwrap_or(i64::MAX) >= cap {
            return Err(ApiError::conflict(
                "workspace_busy",
                "This workspace already runs its maximum number of sessions.",
            ));
        }
    }
    Ok(state.live.start(spec)?)
}

/// Record and send a prompt.
async fn prompt(state: &AppState, a: &Authed, live: &LiveSession, text: &str) -> ApiResult<()> {
    let prompt_id = state.store.record_prompt(&live.id, a.user.id).await?;
    live.send_prompt(a.user.id, text, Some(prompt_id))?;
    Ok(())
}

#[derive(Deserialize)]
pub struct CreateSession {
    workspace: String,
    project_id: i64,
    prompt: Option<String>,
    #[serde(flatten)]
    options: RunOptions,
}

#[derive(Serialize)]
pub struct Created {
    session_id: String,
}

/// `POST /api/sessions`: start a new session in a project of a workspace.
pub async fn create(
    State(state): State<AppState>,
    a: Authed,
    JsonBody(body): JsonBody<CreateSession>,
) -> ApiResult<(StatusCode, Json<Created>)> {
    let w = access(&state, &a, &body.workspace).await?;
    w.require(Action::Operate)?;
    if let Some(p) = &body.prompt {
        check_prompt(p)?;
    }
    let project = state
        .store
        .workspace_projects(w.ws.id)
        .await?
        .into_iter()
        .find(|p| p.id == body.project_id)
        .ok_or_else(ApiError::not_found)?;
    // Root enabled, folder still there, path canonical.
    let allowed = authorize_path(&state, &a.user, &project.path).await?;
    if allowed.as_ref().map(|p| p.id) != Some(project.id) {
        return Err(ApiError::conflict(
            "project_unavailable",
            "The project folder is missing or disabled.",
        ));
    }
    let session_id = uuid::Uuid::new_v4().to_string();
    let launch = launch(&a, &w.ws, session_id.clone(), false, &body.options)?;
    let live = start(
        &state,
        &w.ws,
        StartSpec {
            launch,
            cwd: PathBuf::from(&project.path),
            workspace_id: w.ws.id,
            user_id: a.user.id,
        },
    )?;
    state
        .store
        .set_session_origin(&session_id, "web", Some(a.user.id), Some(w.ws.id))
        .await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "session.start",
            Some(&session_id),
            Some(json!({"workspace": w.ws.slug, "project": project.path,
                        "permission_mode": live.view().permission_mode})),
        )
        .await;
    if let Some(p) = &body.prompt {
        prompt(&state, &a, &live, p).await?;
    }
    Ok((StatusCode::CREATED, Json(Created { session_id })))
}

#[derive(Deserialize)]
pub struct SendMessage {
    text: String,
    #[serde(flatten)]
    options: RunOptions,
}

/// The running process, or a resumed one (the CLI continues the transcript).
async fn running_or_resume(
    state: &AppState,
    a: &Authed,
    s: &SessionAccess,
    options: &RunOptions,
) -> ApiResult<Arc<LiveSession>> {
    if let Some(live) = state.live.get(&s.session.session_id) {
        return Ok(live);
    }
    let cwd = s.session.cwd.clone().ok_or_else(ApiError::not_found)?;
    if authorize_path(state, &a.user, &cwd).await?.is_none() {
        return Err(ApiError::conflict(
            "project_unavailable",
            "The session's folder is missing or no longer allowed.",
        ));
    }
    if s.session.jsonl_path.is_empty() {
        return Err(LiveError::Gone.into()); // never written: nothing to resume
    }
    let launch = launch(a, &s.ws.ws, s.session.session_id.clone(), true, options)?;
    start(
        state,
        &s.ws.ws,
        StartSpec {
            launch,
            cwd: PathBuf::from(cwd),
            workspace_id: s.ws.ws.id,
            user_id: a.user.id,
        },
    )
}

/// `POST /api/sessions/{sid}/messages`: send a prompt (resumes if needed).
pub async fn send(
    State(state): State<AppState>,
    a: Authed,
    PathParams(sid): PathParams<String>,
    JsonBody(body): JsonBody<SendMessage>,
) -> ApiResult<StatusCode> {
    let s = session_access(&state, &a, &sid).await?;
    s.require(Action::Operate)?;
    check_prompt(&body.text)?;
    let live = running_or_resume(&state, &a, &s, &body.options).await?;
    prompt(&state, &a, &live, &body.text).await?;
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Behavior {
    Allow,
    Deny,
}

#[derive(Deserialize)]
pub struct Answer {
    behavior: Behavior,
    /// Shown to Claude on deny.
    message: Option<String>,
    /// Edited tool input on allow (default: as requested).
    updated_input: Option<Value>,
}

/// `POST /api/sessions/{sid}/permissions/{request_id}`
pub async fn answer(
    State(state): State<AppState>,
    a: Authed,
    PathParams((sid, request_id)): PathParams<(String, String)>,
    JsonBody(body): JsonBody<Answer>,
) -> ApiResult<StatusCode> {
    let s = session_access(&state, &a, &sid).await?;
    s.require(Action::Operate)?;
    let live = state.live.get(&sid).ok_or(LiveError::Gone)?;
    let pending = live
        .pending_permission(&request_id)
        .ok_or(LiveError::NotPending)?;
    let decision = match body.behavior {
        Behavior::Allow => Decision::Allow {
            updated_input: body.updated_input.unwrap_or_else(|| pending.input.clone()),
        },
        Behavior::Deny => Decision::Deny {
            message: body
                .message
                .filter(|m| !m.trim().is_empty())
                .unwrap_or_else(|| format!("{} denied this.", a.user.username)),
        },
    };
    live.answer_permission(&request_id, a.user.id, &decision)?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "session.permission",
            Some(&sid),
            Some(json!({"tool": pending.tool_name, "input": pending.input,
                        "allowed": matches!(decision, Decision::Allow { .. })})),
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/sessions/{sid}/interrupt`: stop the current turn.
pub async fn interrupt(
    State(state): State<AppState>,
    a: Authed,
    PathParams(sid): PathParams<String>,
) -> ApiResult<StatusCode> {
    let s = session_access(&state, &a, &sid).await?;
    s.require(Action::Operate)?;
    state.live.get(&sid).ok_or(LiveError::Gone)?.interrupt()?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/sessions/{sid}/stop`: end the process (the transcript stays).
/// Your own sessions need editor rights; others' need owner rights.
pub async fn stop(
    State(state): State<AppState>,
    a: Authed,
    PathParams(sid): PathParams<String>,
) -> ApiResult<StatusCode> {
    let s = session_access(&state, &a, &sid).await?;
    let live = state.live.get(&sid).ok_or(LiveError::Gone)?;
    s.require(if live.started_by == a.user.id {
        Action::Operate
    } else {
        Action::Moderate
    })?;
    live.stop();
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "session.stop",
            Some(&sid),
            None,
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors() {
        assert_eq!(cursor(None, "g1"), Cursor::Fresh);
        assert_eq!(cursor(Some(""), "g1"), Cursor::Fresh);
        assert_eq!(cursor(Some("g1:41"), "g1"), Cursor::After(41));
        assert_eq!(cursor(Some("g0:41"), "g1"), Cursor::Stale);
        assert_eq!(cursor(Some("g1:x"), "g1"), Cursor::Stale);
        assert_eq!(cursor(Some("junk"), "g1"), Cursor::Stale);
    }

    #[test]
    fn models() {
        for ok in ["sonnet", "claude-x-1[1m]", "us.vendor.model-v1:0"] {
            assert!(valid_model(ok), "{ok}");
        }
        for bad in ["", "a b", "x;rm -rf", "--settings", "-x"] {
            assert!(!valid_model(bad), "{bad}");
        }
    }
}
