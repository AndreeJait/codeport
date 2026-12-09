//! Index of Claude Code sessions (table `sessions_index`). The transcripts in
//! `$CLAUDE_CONFIG_DIR/projects` are the source of truth; this table only
//! makes listing and access checks fast.

use crate::{Store, StoreError, now};
use serde::Serialize;
use sqlx::FromRow;

/// Where a session was started.
pub const ORIGINS: &[&str] = &["cli", "web", "task"];

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct ClaudeSession {
    pub session_id: String,
    #[serde(skip)]
    pub jsonl_path: String,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub first_prompt: Option<String>,
    pub last_prompt: Option<String>,
    pub model: Option<String>,
    pub git_branch: Option<String>,
    pub cli_version: Option<String>,
    pub permission_mode: Option<String>,
    pub started_at: Option<i64>,
    pub last_activity: Option<i64>,
    pub message_count: i64,
    pub cost_usd: Option<f64>,
    pub origin: String,
    pub started_by_user_id: Option<i64>,
}

/// Metadata the indexer writes for one transcript file.
#[derive(Debug, Clone, Default)]
pub struct IndexedSession {
    pub session_id: String,
    pub jsonl_path: String,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub first_prompt: Option<String>,
    pub last_prompt: Option<String>,
    pub model: Option<String>,
    pub git_branch: Option<String>,
    pub cli_version: Option<String>,
    pub permission_mode: Option<String>,
    pub started_at: Option<i64>,
    pub last_activity: Option<i64>,
    pub message_count: i64,
    pub cost_usd: Option<f64>,
    pub file_size: i64,
    pub file_mtime_ms: i64,
}

/// Size and modification time recorded for an indexed file.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct FileStamp {
    pub jsonl_path: String,
    pub file_size: i64,
    pub file_mtime_ms: i64,
}

/// A session listed in a workspace, with the project its `cwd` belongs to.
#[derive(Debug, Clone, FromRow, Serialize)]
pub struct WorkspaceSession {
    #[sqlx(flatten)]
    #[serde(flatten)]
    pub session: ClaudeSession,
    pub project_id: i64,
    pub project_name: String,
}

const COLS: &str = "s.session_id, s.jsonl_path, s.cwd, s.title, s.first_prompt, s.last_prompt, \
    s.model, s.git_branch, s.cli_version, s.permission_mode, s.started_at, s.last_activity, \
    s.message_count, s.cost_usd, s.origin, s.started_by_user_id";

/// SQL condition: session `s` runs in project `p` or a folder inside it.
const IN_PROJECT: &str = "(s.cwd = p.path OR substr(s.cwd, 1, length(p.path) + 1) = p.path || '/')";

impl Store {
    /// Insert or refresh a session's metadata. `origin` and `started_by_user_id`
    /// are left as they are.
    pub async fn upsert_indexed_session(&self, s: &IndexedSession) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO sessions_index (session_id, jsonl_path, cwd, title, first_prompt, \
               last_prompt, model, git_branch, cli_version, permission_mode, started_at, \
               last_activity, message_count, cost_usd, file_size, file_mtime_ms, indexed_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT (session_id) DO UPDATE SET jsonl_path = excluded.jsonl_path, \
               cwd = excluded.cwd, title = excluded.title, first_prompt = excluded.first_prompt, \
               last_prompt = excluded.last_prompt, model = excluded.model, \
               git_branch = excluded.git_branch, cli_version = excluded.cli_version, \
               permission_mode = excluded.permission_mode, started_at = excluded.started_at, \
               last_activity = excluded.last_activity, message_count = excluded.message_count, \
               cost_usd = excluded.cost_usd, file_size = excluded.file_size, \
               file_mtime_ms = excluded.file_mtime_ms, indexed_at = excluded.indexed_at",
        )
        .bind(&s.session_id)
        .bind(&s.jsonl_path)
        .bind(&s.cwd)
        .bind(&s.title)
        .bind(&s.first_prompt)
        .bind(&s.last_prompt)
        .bind(&s.model)
        .bind(&s.git_branch)
        .bind(&s.cli_version)
        .bind(&s.permission_mode)
        .bind(s.started_at)
        .bind(s.last_activity)
        .bind(s.message_count)
        .bind(s.cost_usd)
        .bind(s.file_size)
        .bind(s.file_mtime_ms)
        .bind(now())
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Size and mtime of every indexed file (the indexer's change detection).
    pub async fn indexed_file_stamps(&self) -> Result<Vec<FileStamp>, StoreError> {
        Ok(
            sqlx::query_as("SELECT jsonl_path, file_size, file_mtime_ms FROM sessions_index")
                .fetch_all(self.pool())
                .await?,
        )
    }

    /// Forget sessions whose transcript file is gone.
    pub async fn delete_indexed_path(&self, jsonl_path: &str) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM sessions_index WHERE jsonl_path = ?")
            .bind(jsonl_path)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Record who started a session from Codeport (web chat or task).
    pub async fn set_session_origin(
        &self,
        session_id: &str,
        origin: &str,
        user_id: Option<i64>,
    ) -> Result<(), StoreError> {
        if !ORIGINS.contains(&origin) {
            return Err(StoreError::Invalid(format!("origin {origin:?}")));
        }
        sqlx::query(
            "UPDATE sessions_index SET origin = ?, started_by_user_id = ? WHERE session_id = ?",
        )
        .bind(origin)
        .bind(user_id)
        .bind(session_id)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn claude_session(
        &self,
        session_id: &str,
    ) -> Result<Option<ClaudeSession>, StoreError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {COLS} FROM sessions_index s WHERE s.session_id = ?"
        ))
        .bind(session_id)
        .fetch_optional(self.pool())
        .await?)
    }

    /// Sessions whose `cwd` is inside one of the workspace's projects, most
    /// recent first. A session inside nested projects belongs to the innermost.
    pub async fn workspace_sessions(
        &self,
        workspace_id: i64,
        project_id: Option<i64>,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<WorkspaceSession>, StoreError> {
        Ok(sqlx::query_as(&format!(
            "SELECT {COLS}, p.id AS project_id, p.name AS project_name, \
               MAX(length(p.path)) AS _depth \
             FROM sessions_index s \
             JOIN projects p ON {IN_PROJECT} \
             JOIN workspace_projects wp ON wp.project_id = p.id AND wp.workspace_id = ? \
             WHERE s.message_count > 0 AND (? IS NULL OR p.id = ?) \
             GROUP BY s.session_id \
             ORDER BY s.last_activity DESC, s.session_id \
             LIMIT ? OFFSET ?"
        ))
        .bind(workspace_id)
        .bind(project_id)
        .bind(project_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(self.pool())
        .await?)
    }

    /// Workspaces (id, project id) through which `cwd` is reachable.
    pub async fn workspaces_for_cwd(&self, cwd: &str) -> Result<Vec<(i64, i64)>, StoreError> {
        Ok(sqlx::query_as(&format!(
            "SELECT wp.workspace_id, p.id FROM projects p \
             JOIN workspace_projects wp ON wp.project_id = p.id \
             JOIN (SELECT ? AS cwd) s ON {IN_PROJECT} \
             ORDER BY length(p.path) DESC"
        ))
        .bind(cwd)
        .fetch_all(self.pool())
        .await?)
    }
}
