//! Claude sessions: list per workspace, metadata, and history (DESIGN §4.4).
//!
//! A session belongs to every workspace that has a project containing its
//! `cwd`. Access uses the user's best role across those workspaces; sessions
//! outside every assigned project are invisible (404), admins included.

use crate::{
    error::{ApiError, ApiResult, PathParams, QueryParams},
    routes::workspaces::{Action, WsAccess, access},
    session::Authed,
    state::AppState,
};
use axum::{Json, extract::State};
use codeport_claude::transcript::{Entry, Transcript};
use codeport_store::{ClaudeSession, Role, WorkspaceSession};
use serde::{Deserialize, Serialize};

/// A session as seen by one user, through the workspace that grants the most.
#[derive(Debug, Clone)]
pub struct SessionAccess {
    pub session: ClaudeSession,
    pub ws: WsAccess,
    pub project_id: i64,
}

impl SessionAccess {
    pub fn require(&self, action: Action) -> ApiResult<()> {
        self.ws.require(action)
    }
}

/// Load a session for `a`, or 404 when it doesn't exist or isn't visible.
pub async fn session_access(state: &AppState, a: &Authed, sid: &str) -> ApiResult<SessionAccess> {
    if !crate::indexer::is_session_id(sid) {
        return Err(ApiError::not_found());
    }
    let session = match state.store.claude_session(sid).await? {
        Some(s) => s,
        // Started from Codeport but no transcript yet (or not indexed yet).
        None => state
            .live
            .get(sid)
            .map(|l| unindexed(&l))
            .ok_or_else(ApiError::not_found)?,
    };
    let cwd = session.cwd.as_deref().ok_or_else(ApiError::not_found)?;
    let mut best: Option<(Option<Role>, i64, i64)> = None; // (role, workspace, project)
    for (ws_id, project_id) in state.store.workspaces_for_cwd(cwd).await? {
        let role = state.store.member_role(ws_id, a.user.id).await?;
        if role.is_none() && !a.user.is_admin {
            continue;
        }
        if best.as_ref().is_none_or(|(r, _, _)| role > *r) {
            best = Some((role, ws_id, project_id));
        }
    }
    let (role, ws_id, project_id) = best.ok_or_else(ApiError::not_found)?;
    let ws = state
        .store
        .workspace_by_id(ws_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(SessionAccess {
        session,
        ws: WsAccess {
            ws,
            role,
            is_admin: a.user.is_admin,
        },
        project_id,
    })
}

/// A live session the indexer hasn't seen yet.
fn unindexed(l: &crate::live::LiveSession) -> ClaudeSession {
    let v = l.view();
    ClaudeSession {
        session_id: l.id.clone(),
        jsonl_path: String::new(),
        cwd: Some(l.cwd.to_string_lossy().into_owned()),
        title: None,
        first_prompt: None,
        last_prompt: None,
        model: v.model,
        git_branch: None,
        cli_version: None,
        permission_mode: v.permission_mode,
        started_at: Some(l.started_at),
        last_activity: Some(l.started_at),
        message_count: 0,
        cost_usd: None,
        origin: "web".into(),
        started_by_user_id: Some(l.started_by),
        started_by: None,
    }
}

#[derive(Deserialize)]
pub struct ListParams {
    project_id: Option<i64>,
    limit: Option<i64>,
    offset: Option<i64>,
}

#[derive(Serialize)]
pub struct SessionList {
    sessions: Vec<WorkspaceSession>,
    has_more: bool,
}

/// `GET /api/workspaces/{slug}/sessions?project_id&limit&offset`
pub async fn list(
    State(state): State<AppState>,
    a: Authed,
    PathParams(slug): PathParams<String>,
    QueryParams(q): QueryParams<ListParams>,
) -> ApiResult<Json<SessionList>> {
    let ws = access(&state, &a, &slug).await?;
    ws.require(Action::View)?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let offset = q.offset.unwrap_or(0).max(0);
    let mut sessions = state
        .store
        .workspace_sessions(ws.ws.id, q.project_id, limit + 1, offset)
        .await?;
    let has_more = sessions.len() > usize::try_from(limit).unwrap_or(usize::MAX);
    sessions.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    Ok(Json(SessionList { sessions, has_more }))
}

#[derive(Serialize)]
pub struct SessionView {
    #[serde(flatten)]
    session: ClaudeSession,
    workspace: String,
    project_id: i64,
    role: Option<Role>,
    can_operate: bool,
}

/// `GET /api/sessions/{sid}`
pub async fn get(
    State(state): State<AppState>,
    a: Authed,
    PathParams(sid): PathParams<String>,
) -> ApiResult<Json<SessionView>> {
    let s = session_access(&state, &a, &sid).await?;
    s.require(Action::View)?;
    Ok(Json(SessionView {
        can_operate: s.ws.can(Action::Operate),
        role: s.ws.effective_role(),
        workspace: s.ws.ws.slug,
        project_id: s.project_id,
        session: s.session,
    }))
}

#[derive(Deserialize)]
pub struct HistoryParams {
    /// Return entries before this index (default: the end).
    before: Option<usize>,
    limit: Option<usize>,
}

#[derive(Serialize)]
pub struct History {
    /// Number of entries in the visible conversation.
    total: usize,
    /// Index of the first returned entry.
    start: usize,
    entries: Vec<Entry>,
    skipped_lines: usize,
    /// Who sent prompts through Codeport: transcript uuid → username.
    sent_by: std::collections::HashMap<String, String>,
}

/// `GET /api/sessions/{sid}/messages?before&limit`: a page of the visible
/// conversation, newest page by default (chat views load upwards).
pub async fn history(
    State(state): State<AppState>,
    a: Authed,
    PathParams(sid): PathParams<String>,
    QueryParams(q): QueryParams<HistoryParams>,
) -> ApiResult<Json<History>> {
    let s = session_access(&state, &a, &sid).await?;
    s.require(Action::View)?;
    if s.session.jsonl_path.is_empty() {
        return Ok(Json(page(Transcript::default(), None, None)));
    }
    let path = std::path::PathBuf::from(&s.session.jsonl_path);
    let t = tokio::task::spawn_blocking(move || Transcript::read(&path))
        .await
        .map_err(ApiError::internal)?
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => ApiError::not_found(),
            _ => ApiError::internal(e),
        })?;
    let mut h = page(t, q.before, q.limit);
    let shown: std::collections::HashSet<&str> =
        h.entries.iter().map(|e| e.uuid.as_str()).collect();
    h.sent_by = state
        .store
        .prompt_senders(&sid)
        .await?
        .into_iter()
        .filter(|(uuid, _)| shown.contains(uuid.as_str()))
        .collect();
    Ok(Json(h))
}

fn page(t: Transcript, before: Option<usize>, limit: Option<usize>) -> History {
    let total = t.entries.len();
    let end = before.unwrap_or(total).min(total);
    let start = end.saturating_sub(limit.unwrap_or(100).clamp(1, 500));
    let mut entries = t.entries;
    entries.truncate(end);
    entries.drain(..start);
    History {
        total,
        start,
        entries,
        skipped_lines: t.skipped_lines,
        sent_by: std::collections::HashMap::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeport_claude::transcript::EntryKind;

    fn transcript(n: usize) -> Transcript {
        Transcript {
            entries: (0..n)
                .map(|i| Entry {
                    uuid: i.to_string(),
                    timestamp: None,
                    kind: EntryKind::System {
                        subtype: None,
                        level: None,
                        content: None,
                    },
                })
                .collect(),
            ..Transcript::default()
        }
    }

    #[test]
    fn pages_from_the_end() {
        let ids = |h: &History| h.entries.iter().map(|e| e.uuid.clone()).collect::<Vec<_>>();
        let h = page(transcript(5), None, Some(2));
        assert_eq!(
            (h.total, h.start, ids(&h)),
            (5, 3, vec!["3".into(), "4".into()])
        );
        let h = page(transcript(5), Some(3), Some(2));
        assert_eq!((h.start, ids(&h)), (1, vec!["1".into(), "2".into()]));
        let h = page(transcript(5), Some(1), Some(10));
        assert_eq!((h.start, h.entries.len()), (0, 1));
        let h = page(transcript(5), Some(99), None);
        assert_eq!((h.start, h.entries.len()), (0, 5));
    }
}
