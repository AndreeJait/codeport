//! Background tasks (table `tasks`). The runner in the daemon moves them from
//! `queued` to `running` to a final status; every transition is conditional on
//! the current status, so a cancel and a finish can't overwrite each other.

use crate::{Store, StoreError, now};
use serde::Serialize;
use sqlx::FromRow;

pub const FINAL: &[&str] = &["succeeded", "failed", "cancelled"];

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Task {
    pub id: i64,
    pub workspace_id: i64,
    pub project_id: i64,
    pub project_name: String,
    pub created_by: Option<i64>,
    pub created_by_name: Option<String>,
    pub title: String,
    pub prompt: String,
    pub model: Option<String>,
    pub permission_mode: String,
    pub budget_usd: Option<f64>,
    pub use_worktree: bool,
    pub worktree: Option<String>,
    pub branch: Option<String>,
    pub session_id: Option<String>,
    pub status: String,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub cost_usd: Option<f64>,
    pub duration_ms: Option<i64>,
    pub num_turns: Option<i64>,
    pub result: Option<String>,
    pub error: Option<String>,
    /// What started it: a schedule or a webhook (both `None`: a person).
    pub schedule_id: Option<i64>,
    pub schedule_name: Option<String>,
    pub webhook_id: Option<i64>,
    pub webhook_name: Option<String>,
    /// Where to POST the outcome; never sent to clients.
    #[serde(skip)]
    pub callback_url: Option<String>,
}

#[derive(Default)]
pub struct NewTask<'a> {
    pub workspace_id: i64,
    pub project_id: i64,
    pub created_by: i64,
    pub title: &'a str,
    pub prompt: &'a str,
    pub model: Option<&'a str>,
    pub permission_mode: &'a str,
    pub budget_usd: Option<f64>,
    pub use_worktree: bool,
    pub schedule_id: Option<i64>,
    pub webhook_id: Option<i64>,
    pub callback_url: Option<&'a str>,
}

/// What the CLI reported at the end of a task.
#[derive(Debug, Default)]
pub struct TaskOutcome<'a> {
    pub status: &'a str,
    pub cost_usd: Option<f64>,
    pub duration_ms: Option<i64>,
    pub num_turns: Option<i64>,
    pub result: Option<&'a str>,
    pub error: Option<&'a str>,
}

const SELECT: &str = "SELECT t.id, t.workspace_id, t.project_id, p.name AS project_name, \
    t.created_by, u.username AS created_by_name, t.title, t.prompt, t.model, t.permission_mode, \
    t.budget_usd, t.use_worktree, t.worktree, t.branch, t.session_id, t.status, t.created_at, \
    t.started_at, t.finished_at, t.cost_usd, t.duration_ms, t.num_turns, t.result, t.error, \
    t.schedule_id, s.name AS schedule_name, t.webhook_id, h.name AS webhook_name, t.callback_url \
    FROM tasks t JOIN projects p ON p.id = t.project_id LEFT JOIN users u ON u.id = t.created_by \
    LEFT JOIN schedules s ON s.id = t.schedule_id LEFT JOIN webhooks h ON h.id = t.webhook_id";

impl Store {
    pub async fn create_task(&self, t: &NewTask<'_>) -> Result<Task, StoreError> {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO tasks (workspace_id, project_id, created_by, title, prompt, model, \
             permission_mode, budget_usd, use_worktree, created_at, schedule_id, webhook_id, \
             callback_url) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(t.workspace_id)
        .bind(t.project_id)
        .bind(t.created_by)
        .bind(t.title)
        .bind(t.prompt)
        .bind(t.model)
        .bind(t.permission_mode)
        .bind(t.budget_usd)
        .bind(t.use_worktree)
        .bind(now())
        .bind(t.schedule_id)
        .bind(t.webhook_id)
        .bind(t.callback_url)
        .fetch_one(&self.pool)
        .await
        .map_err(crate::map_conflict)?;
        Ok(self.task(id).await?.expect("just inserted"))
    }

    pub async fn task(&self, id: i64) -> Result<Option<Task>, StoreError> {
        Ok(
            sqlx::query_as(sqlx::AssertSqlSafe(format!("{SELECT} WHERE t.id = ?")))
                .bind(id)
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    /// Tasks of a workspace, newest first. `status` filters when given.
    pub async fn workspace_tasks(
        &self,
        workspace_id: i64,
        status: Option<&str>,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<Task>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{SELECT} WHERE t.workspace_id = ?1 AND (?2 IS NULL OR t.status = ?2) \
             ORDER BY t.id DESC LIMIT ?3 OFFSET ?4"
        )))
        .bind(workspace_id)
        .bind(status)
        .bind(limit)
        .bind(offset)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Queued tasks, oldest first.
    pub async fn queued_tasks(&self) -> Result<Vec<Task>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{SELECT} WHERE t.status = 'queued' ORDER BY t.id LIMIT 200"
        )))
        .fetch_all(&self.pool)
        .await?)
    }

    /// `queued` → `running`. False when the task is no longer queued.
    pub async fn start_task(
        &self,
        id: i64,
        session_id: &str,
        worktree: Option<&str>,
        branch: Option<&str>,
    ) -> Result<bool, StoreError> {
        let r = sqlx::query(
            "UPDATE tasks SET status = 'running', session_id = ?, worktree = ?, branch = ?, \
             started_at = ? WHERE id = ? AND status = 'queued'",
        )
        .bind(session_id)
        .bind(worktree)
        .bind(branch)
        .bind(now())
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected() == 1)
    }

    /// Move a task that is not final yet to a final status. False when it
    /// already was final (e.g. cancelled while finishing).
    pub async fn finish_task(&self, id: i64, o: &TaskOutcome<'_>) -> Result<bool, StoreError> {
        if !FINAL.contains(&o.status) {
            return Err(StoreError::Invalid(format!(
                "not a final status: {}",
                o.status
            )));
        }
        let r = sqlx::query(
            "UPDATE tasks SET status = ?, finished_at = ?, cost_usd = COALESCE(?, cost_usd), \
             duration_ms = COALESCE(?, duration_ms), num_turns = COALESCE(?, num_turns), \
             result = COALESCE(?, result), error = COALESCE(?, error) \
             WHERE id = ? AND status IN ('queued', 'running')",
        )
        .bind(o.status)
        .bind(now())
        .bind(o.cost_usd)
        .bind(o.duration_ms)
        .bind(o.num_turns)
        .bind(o.result)
        .bind(o.error)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected() == 1)
    }

    /// At startup: tasks left `running` by a previous daemon have no process.
    pub async fn fail_orphaned_tasks(&self, error: &str) -> Result<u64, StoreError> {
        let r = sqlx::query(
            "UPDATE tasks SET status = 'failed', finished_at = ?, error = ? WHERE status = 'running'",
        )
        .bind(now())
        .bind(error)
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected())
    }

    /// The worktree was removed.
    pub async fn clear_task_worktree(&self, id: i64) -> Result<(), StoreError> {
        sqlx::query("UPDATE tasks SET worktree = NULL WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Tasks a user created that finished after `since` (for notifications).
    pub async fn finished_tasks_for(
        &self,
        user_id: i64,
        since: i64,
    ) -> Result<Vec<Task>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{SELECT} WHERE t.created_by = ? AND t.finished_at > ? \
             ORDER BY t.finished_at LIMIT 50"
        )))
        .bind(user_id)
        .bind(since)
        .fetch_all(&self.pool)
        .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewUser;

    #[tokio::test]
    async fn lifecycle_and_races() {
        let s = Store::open_in_memory().await.unwrap();
        let u = s
            .create_user(&NewUser {
                username: "ann",
                display_name: "Ann",
                password_hash: "x",
                is_admin: false,
                must_change_password: false,
            })
            .await
            .unwrap();
        let root = s.create_root("/", "").await.unwrap();
        let p = s.create_project(root.id, "/tmp", "tmp").await.unwrap();
        let ws = s.create_workspace("W", "w").await.unwrap();
        let new = NewTask {
            workspace_id: ws.id,
            project_id: p.id,
            created_by: u.id,
            title: "Fix it",
            prompt: "fix the bug",
            model: None,
            permission_mode: "acceptEdits",
            budget_usd: Some(1.0),
            use_worktree: true,
            ..NewTask::default()
        };
        let t = s.create_task(&new).await.unwrap();
        assert_eq!(
            (t.status.as_str(), t.project_name.as_str()),
            ("queued", "tmp")
        );
        assert_eq!(t.created_by_name.as_deref(), Some("ann"));
        assert_eq!(s.queued_tasks().await.unwrap().len(), 1);

        assert!(
            s.start_task(t.id, "sid", Some("/tmp/wt"), Some("codeport/task-1"))
                .await
                .unwrap()
        );
        assert!(
            !s.start_task(t.id, "sid2", None, None).await.unwrap(),
            "only once"
        );
        // Cancelled first: the late result doesn't overwrite it.
        let cancel = TaskOutcome {
            status: "cancelled",
            ..Default::default()
        };
        assert!(s.finish_task(t.id, &cancel).await.unwrap());
        let done = TaskOutcome {
            status: "succeeded",
            cost_usd: Some(0.5),
            ..Default::default()
        };
        assert!(!s.finish_task(t.id, &done).await.unwrap());
        let t = s.task(t.id).await.unwrap().unwrap();
        assert_eq!((t.status.as_str(), t.cost_usd), ("cancelled", None));
        assert_eq!(s.finished_tasks_for(u.id, 0).await.unwrap().len(), 1);

        let t2 = s.create_task(&new).await.unwrap();
        s.start_task(t2.id, "sid3", None, None).await.unwrap();
        assert_eq!(s.fail_orphaned_tasks("restarted").await.unwrap(), 1);
        let t2 = s.task(t2.id).await.unwrap().unwrap();
        assert_eq!(
            (t2.status.as_str(), t2.error.as_deref()),
            ("failed", Some("restarted"))
        );
        assert_eq!(
            s.workspace_tasks(ws.id, Some("failed"), 10, 0)
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            s.workspace_tasks(ws.id, None, 10, 0).await.unwrap().len(),
            2
        );
    }
}
