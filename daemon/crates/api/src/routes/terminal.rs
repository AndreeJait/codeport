//! Web terminal API. A terminal belongs to the person who opened it; nobody
//! else (admins included) can see or type into it.
//!
//! Output is a Server-Sent Events stream (`out` events carry base64 bytes and
//! the output offset as their id, so a reconnect replays only what was
//! missed); input and resizes are small POSTs. Both go through the web app's
//! proxy like every other API call.

use crate::{
    error::{ApiError, ApiResult, JsonBody, PathParams},
    paths,
    routes::{
        files::{Workdir, workdir},
        folders::authorize_path,
        live::{RunOptions, build_launch, resolve_for},
        sessions::session_access,
        workspaces::Action,
    },
    session::Authed,
    state::AppState,
    terminal::{CloseReason, Kind, Out, Policy, Spec, TermError, Terminal, TerminalView},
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
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use codeport_store::Role;
use futures_util::{StreamExt, stream};
use serde::Deserialize;
use serde_json::json;
use std::{convert::Infallible, path::PathBuf, sync::Arc, time::Duration};
use tokio_stream::wrappers::BroadcastStream;

/// Largest single input POST.
const MAX_INPUT_BYTES: usize = 64 * 1024;
/// How often access is checked again while a terminal is in use.
const RECHECK_EVERY: Duration = Duration::from_secs(30);

impl From<TermError> for ApiError {
    fn from(e: TermError) -> Self {
        match e {
            TermError::Busy(_) => ApiError::conflict("terminals_busy", e.to_string()),
            TermError::UserBusy(_) => ApiError::conflict("too_many_terminals", e.to_string()),
            TermError::Spawn(m) => ApiError::internal(m),
        }
    }
}

/// The policy check that comes before anything else.
fn policy_allows(state: &AppState, a: &Authed) -> ApiResult<()> {
    match state.config.terminal {
        Policy::Off => Err(ApiError::forbidden(
            "terminal_disabled",
            "Web terminals are turned off on this server (CODEPORT_TERMINAL).",
        )),
        Policy::Admins if !a.user.is_admin => Err(ApiError::forbidden(
            "terminal_admins_only",
            "Only admins can open terminals on this server.",
        )),
        _ => Ok(()),
    }
}

/// The project folder for a new terminal: policy, editor rights, project.
async fn project_dir(
    state: &AppState,
    a: &Authed,
    slug: &str,
    project_id: i64,
) -> ApiResult<Workdir> {
    policy_allows(state, a)?;
    workdir(state, a, slug, project_id, None, Action::Operate).await
}

/// Whether `user_id` may still use a terminal in this workspace and project.
/// Mirrors the checks for opening one.
pub async fn still_allowed(state: &AppState, t: &Terminal) -> ApiResult<bool> {
    let Some(user) = state
        .store
        .user_by_id(t.user_id)
        .await?
        .filter(|u| u.disabled_at.is_none())
    else {
        return Ok(false);
    };
    match state.config.terminal {
        Policy::Off => return Ok(false),
        Policy::Admins if !user.is_admin => return Ok(false),
        _ => {}
    }
    if !user.is_admin {
        let role = state.store.member_role(t.workspace_id, user.id).await?;
        if role.is_none_or(|r| r < Role::Editor) {
            return Ok(false);
        }
    }
    let Some(project) = state
        .store
        .workspace_projects(t.workspace_id)
        .await?
        .into_iter()
        .find(|p| p.id == t.project_id)
    else {
        return Ok(false);
    };
    let allowed = authorize_path(state, &user, &project.path).await?;
    Ok(allowed.map(|p| p.id) == Some(project.id))
}

async fn close(state: &AppState, t: &Terminal, reason: &str, ip: Option<&str>) {
    state
        .audit(
            Some(t.user_id),
            ip,
            "terminal.close",
            Some(&t.workspace),
            Some(json!({"terminal": t.id, "project_id": t.project_id, "reason": reason})),
        )
        .await;
}

/// A terminal of the caller's, with access checked again now and then.
async fn owned(state: &AppState, a: &Authed, id: &str) -> ApiResult<Arc<Terminal>> {
    let t = state
        .terminals
        .get(id)
        .filter(|t| t.user_id == a.user.id)
        .ok_or_else(ApiError::not_found)?;
    if t.needs_check(RECHECK_EVERY) && !still_allowed(state, &t).await? {
        if state.terminals.remove(&t.id).is_some() {
            close(state, &t, "access", a.ip.as_deref()).await;
        }
        return Err(ApiError::not_found());
    }
    Ok(t)
}

#[derive(Deserialize)]
pub struct CreateBody {
    #[serde(default = "shell")]
    kind: Kind,
    /// A Claude session to resume (`kind: claude`).
    session_id: Option<String>,
    #[serde(default = "default_cols")]
    cols: u16,
    #[serde(default = "default_rows")]
    rows: u16,
}

fn shell() -> Kind {
    Kind::Shell
}
fn default_cols() -> u16 {
    100
}
fn default_rows() -> u16 {
    30
}

fn check_size(rows: u16, cols: u16) -> ApiResult<()> {
    if !(2..=500).contains(&rows) || !(2..=1000).contains(&cols) {
        return Err(ApiError::bad_request(
            "invalid_size",
            "Invalid terminal size.",
        ));
    }
    Ok(())
}

/// `POST /api/workspaces/{slug}/projects/{pid}/terminals`
pub async fn create(
    State(state): State<AppState>,
    a: Authed,
    PathParams((slug, project_id)): PathParams<(String, i64)>,
    JsonBody(b): JsonBody<CreateBody>,
) -> ApiResult<(StatusCode, Json<TerminalView>)> {
    check_size(b.rows, b.cols)?;
    let w = project_dir(&state, &a, &slug, project_id).await?;
    let mut cwd = w.dir.clone();
    let (program, args, title, resume) = match b.kind {
        Kind::Shell => {
            if b.session_id.is_some() {
                return Err(ApiError::bad_request(
                    "invalid_kind",
                    "Only a Claude terminal resumes a session.",
                ));
            }
            let shell = state.config.terminal_shell.clone();
            (shell, Vec::new(), "Shell".to_owned(), None)
        }
        Kind::Claude => {
            let r = resolve_for(a.user.is_admin, &w.access.ws, &RunOptions::default())?;
            let launch = build_launch(&w.access.ws, String::new(), false, &r);
            let mut args = vec!["--permission-mode".to_owned(), r.permission_mode.clone()];
            if let Some(settings) = &launch.settings {
                args.push("--settings".into());
                args.push(settings.to_string());
            }
            let mut title = "Claude".to_owned();
            let mut resume = None;
            if let Some(sid) = b.session_id {
                let s = session_access(&state, &a, &sid).await?;
                s.require(Action::Operate)?;
                if s.ws.ws.id != w.access.ws.id || s.project_id != project_id {
                    return Err(ApiError::not_found());
                }
                if state.live.get(&sid).is_some() {
                    return Err(ApiError::conflict(
                        "session_live",
                        "This session is running in Codeport. Stop it first.",
                    ));
                }
                if state.terminals.holds_session(&sid) {
                    return Err(ApiError::conflict(
                        "session_in_terminal",
                        "This session is already open in a terminal.",
                    ));
                }
                // Resume where the session ran, if that is inside the project.
                if let Some(raw) = s.session.cwd.clone() {
                    let base = w.dir.clone();
                    let found =
                        crate::routes::folders::blocking(move || std::fs::canonicalize(raw))
                            .await?
                            .ok()
                            .filter(|p| paths::is_within(&base, p));
                    if let Some(p) = found {
                        cwd = p;
                    }
                }
                args.push("--resume".into());
                args.push(sid.clone());
                title = "Claude · resumed".into();
                resume = Some(sid);
            }
            (state.config.claude_bin.clone(), args, title, resume)
        }
    };
    let t = state.terminals.start(Spec {
        user_id: a.user.id,
        workspace_id: w.access.ws.id,
        workspace: w.access.ws.slug.clone(),
        project_id,
        cwd: PathBuf::from(&cwd),
        kind: b.kind,
        program,
        args,
        resume: resume.clone(),
        title,
        rows: b.rows,
        cols: b.cols,
    })?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "terminal.open",
            Some(&w.access.ws.slug),
            Some(
                json!({"terminal": t.id, "project_id": project_id, "kind": b.kind,
                "session_id": resume}),
            ),
        )
        .await;
    Ok((StatusCode::CREATED, Json(t.view())))
}

/// `GET /api/workspaces/{slug}/projects/{pid}/terminals`: the caller's
/// terminals in this project, and whether they may open one.
pub async fn list(
    State(state): State<AppState>,
    a: Authed,
    PathParams((slug, project_id)): PathParams<(String, i64)>,
) -> ApiResult<Json<serde_json::Value>> {
    let w = workdir(&state, &a, &slug, project_id, None, Action::View).await?;
    let allowed = policy_allows(&state, &a).is_ok() && w.access.require(Action::Operate).is_ok();
    let terminals: Vec<TerminalView> = state
        .terminals
        .list()
        .into_iter()
        .filter(|t| {
            t.user_id == a.user.id && t.workspace_id == w.access.ws.id && t.project_id == project_id
        })
        .map(|t| t.view())
        .collect();
    Ok(Json(json!({
        "allowed": allowed,
        "policy": state.config.terminal,
        "terminals": terminals,
    })))
}

/// `GET /api/terminals`: all of the caller's terminals.
pub async fn mine(State(state): State<AppState>, a: Authed) -> Json<Vec<TerminalView>> {
    Json(
        state
            .terminals
            .list()
            .into_iter()
            .filter(|t| t.user_id == a.user.id)
            .map(|t| t.view())
            .collect(),
    )
}

/// `GET /api/terminals/{id}/events`: `reset` (clear the screen before the
/// replay), `out` (`{"d": base64}`, id = output offset), `exit` (`{"code"}`).
pub async fn events(
    State(state): State<AppState>,
    a: Authed,
    PathParams(id): PathParams<String>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let t = owned(&state, &a, &id).await?;
    let after = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    let attach = t.attach(after);

    let mut first: Vec<Event> = Vec::new();
    if attach.reset {
        first.push(Event::default().event("reset").data("{}"));
    }
    if !attach.backlog.is_empty() {
        first.push(out_event(&attach.backlog, attach.end));
    }
    if let Some(code) = attach.exit {
        first.push(exit_event(code));
    }
    let done = attach.exit.is_some();
    let guard = attach.guard;
    let live = BroadcastStream::new(attach.rx)
        .take_while(|r| std::future::ready(r.is_ok())) // lagged: reconnect and catch up
        .filter_map(|r| std::future::ready(r.ok()))
        .scan(false, |ended, out| {
            if *ended {
                return std::future::ready(None);
            }
            let ev = match out {
                Out::Data { end, bytes } => out_event(&bytes, end),
                Out::Exit(code) => {
                    *ended = true;
                    exit_event(code)
                }
            };
            std::future::ready(Some(ev))
        })
        // Holding the guard keeps this browser counted as attached.
        .map(move |ev| {
            let _ = &guard;
            Ok::<_, Infallible>(ev)
        });
    let head = stream::iter(first.into_iter().map(Ok::<_, Infallible>));
    let body: std::pin::Pin<
        Box<dyn futures_util::Stream<Item = Result<Event, Infallible>> + Send>,
    > = if done {
        Box::pin(head)
    } else {
        Box::pin(head.chain(live).chain(stream::iter([Ok(
            Event::default().retry(Duration::from_secs(2)),
        )])))
    };
    let mut res = Sse::new(body)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response();
    let h = res.headers_mut();
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-store"),
    );
    h.insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(res)
}

fn out_event(bytes: &[u8], end: u64) -> Event {
    Event::default()
        .event("out")
        .id(end.to_string())
        .data(json!({"d": B64.encode(bytes)}).to_string())
}

fn exit_event(code: Option<i32>) -> Event {
    Event::default()
        .event("exit")
        .data(json!({"code": code}).to_string())
}

#[derive(Deserialize)]
pub struct InputBody {
    /// Text typed (UTF-8, control characters included).
    data: String,
    /// The typing screen's size: when several devices show one terminal, the
    /// one being typed on decides its size.
    cols: Option<u16>,
    rows: Option<u16>,
}

/// `POST /api/terminals/{id}/input`
pub async fn input(
    State(state): State<AppState>,
    a: Authed,
    PathParams(id): PathParams<String>,
    JsonBody(b): JsonBody<InputBody>,
) -> ApiResult<StatusCode> {
    if b.data.len() > MAX_INPUT_BYTES {
        return Err(ApiError::bad_request(
            "input_too_long",
            "Too much input at once.",
        ));
    }
    let t = owned(&state, &a, &id).await?;
    if let (Some(rows), Some(cols)) = (b.rows, b.cols) {
        check_size(rows, cols)?;
        t.resize(rows, cols);
    }
    if !t.write(b.data.into_bytes()) {
        return Err(ApiError::conflict(
            "terminal_exited",
            "The terminal has exited.",
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct ResizeBody {
    cols: u16,
    rows: u16,
}

/// `POST /api/terminals/{id}/resize`
pub async fn resize(
    State(state): State<AppState>,
    a: Authed,
    PathParams(id): PathParams<String>,
    JsonBody(b): JsonBody<ResizeBody>,
) -> ApiResult<StatusCode> {
    check_size(b.rows, b.cols)?;
    let t = owned(&state, &a, &id).await?;
    t.resize(b.rows, b.cols);
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/terminals/{id}`: end the program and close the terminal.
pub async fn delete(
    State(state): State<AppState>,
    a: Authed,
    PathParams(id): PathParams<String>,
) -> ApiResult<StatusCode> {
    let t = state
        .terminals
        .get(&id)
        .filter(|t| t.user_id == a.user.id)
        .ok_or_else(ApiError::not_found)?;
    if state.terminals.remove(&t.id).is_some() {
        close(&state, &t, "user", a.ip.as_deref()).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Every 30 s: end terminals nobody watched for too long, forget exited ones,
/// and close terminals whose owner lost access.
pub fn spawn(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(30));
        loop {
            tick.tick().await;
            for (t, reason) in state.terminals.sweep() {
                let reason = match reason {
                    CloseReason::Idle => "idle",
                    CloseReason::Exited => "exited",
                };
                close(&state, &t, reason, None).await;
            }
            for t in state.terminals.list() {
                if !t.is_alive() {
                    continue;
                }
                match still_allowed(&state, &t).await {
                    Ok(true) => {}
                    Ok(false) => {
                        if state.terminals.remove(&t.id).is_some() {
                            close(&state, &t, "access", None).await;
                        }
                    }
                    Err(e) => tracing::warn!(error = %e.message, "terminal access check failed"),
                }
            }
        }
    })
}
