//! Scheduled tasks and inbound webhooks (tables `schedules`, `webhooks`).

use crate::{Store, StoreError, now};
use serde::Serialize;
use sqlx::FromRow;

/// Run options shared by schedules and webhooks. `None` means the workspace
/// default at the time the task is queued.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Preset {
    pub project_id: i64,
    pub prompt: String,
    pub model: Option<String>,
    pub permission_mode: Option<String>,
    pub budget_usd: Option<f64>,
    pub use_worktree: bool,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Schedule {
    pub id: i64,
    pub workspace_id: i64,
    pub project_id: i64,
    pub project_name: String,
    pub created_by: i64,
    pub created_by_name: String,
    pub name: String,
    pub prompt: String,
    pub cron: String,
    pub timezone: String,
    pub model: Option<String>,
    pub permission_mode: Option<String>,
    pub budget_usd: Option<f64>,
    pub use_worktree: bool,
    pub enabled: bool,
    pub next_run_at: Option<i64>,
    pub last_run_at: Option<i64>,
    pub last_task_id: Option<i64>,
    pub last_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct Webhook {
    pub id: i64,
    pub workspace_id: i64,
    pub project_id: i64,
    pub project_name: String,
    pub created_by: i64,
    pub created_by_name: String,
    pub name: String,
    pub prompt: String,
    #[serde(skip)]
    pub secret_hash: Vec<u8>,
    pub model: Option<String>,
    pub permission_mode: Option<String>,
    pub budget_usd: Option<f64>,
    pub use_worktree: bool,
    pub enabled: bool,
    pub max_queued: i64,
    pub last_used_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

const SCHEDULE_SELECT: &str = "SELECT s.id, s.workspace_id, s.project_id, p.name AS project_name, \
    s.created_by, u.username AS created_by_name, s.name, s.prompt, s.cron, s.timezone, s.model, \
    s.permission_mode, s.budget_usd, s.use_worktree, s.enabled, s.next_run_at, s.last_run_at, \
    s.last_task_id, s.last_error, s.created_at, s.updated_at \
    FROM schedules s JOIN projects p ON p.id = s.project_id JOIN users u ON u.id = s.created_by";

const WEBHOOK_SELECT: &str = "SELECT h.id, h.workspace_id, h.project_id, p.name AS project_name, \
    h.created_by, u.username AS created_by_name, h.name, h.prompt, h.secret_hash, h.model, \
    h.permission_mode, h.budget_usd, h.use_worktree, h.enabled, h.max_queued, h.last_used_at, \
    h.created_at, h.updated_at \
    FROM webhooks h JOIN projects p ON p.id = h.project_id JOIN users u ON u.id = h.created_by";

impl Store {
    // ---- schedules ----

    #[allow(clippy::too_many_arguments)]
    pub async fn create_schedule(
        &self,
        workspace_id: i64,
        created_by: i64,
        name: &str,
        cron: &str,
        timezone: &str,
        preset: &Preset,
        next_run_at: Option<i64>,
    ) -> Result<Schedule, StoreError> {
        let t = now();
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO schedules (workspace_id, project_id, created_by, name, prompt, cron, \
             timezone, model, permission_mode, budget_usd, use_worktree, enabled, next_run_at, \
             created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(workspace_id)
        .bind(preset.project_id)
        .bind(created_by)
        .bind(name)
        .bind(&preset.prompt)
        .bind(cron)
        .bind(timezone)
        .bind(&preset.model)
        .bind(&preset.permission_mode)
        .bind(preset.budget_usd)
        .bind(preset.use_worktree)
        .bind(next_run_at.is_some())
        .bind(next_run_at)
        .bind(t)
        .bind(t)
        .fetch_one(&self.pool)
        .await?;
        Ok(self.schedule(id).await?.expect("just inserted"))
    }

    /// Replace a schedule's settings. `next_run_at` `None` disables it.
    pub async fn update_schedule(
        &self,
        id: i64,
        name: &str,
        cron: &str,
        timezone: &str,
        preset: &Preset,
        next_run_at: Option<i64>,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE schedules SET project_id = ?, name = ?, prompt = ?, cron = ?, timezone = ?, \
             model = ?, permission_mode = ?, budget_usd = ?, use_worktree = ?, enabled = ?, \
             next_run_at = ?, last_error = NULL, updated_at = ? WHERE id = ?",
        )
        .bind(preset.project_id)
        .bind(name)
        .bind(&preset.prompt)
        .bind(cron)
        .bind(timezone)
        .bind(&preset.model)
        .bind(&preset.permission_mode)
        .bind(preset.budget_usd)
        .bind(preset.use_worktree)
        .bind(next_run_at.is_some())
        .bind(next_run_at)
        .bind(now())
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn schedule(&self, id: i64) -> Result<Option<Schedule>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{SCHEDULE_SELECT} WHERE s.id = ?"
        )))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn workspace_schedules(
        &self,
        workspace_id: i64,
    ) -> Result<Vec<Schedule>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{SCHEDULE_SELECT} WHERE s.workspace_id = ? ORDER BY s.name COLLATE NOCASE, s.id"
        )))
        .bind(workspace_id)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Enabled schedules whose next run is due at `at`.
    pub async fn due_schedules(&self, at: i64) -> Result<Vec<Schedule>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{SCHEDULE_SELECT} WHERE s.enabled = 1 AND s.next_run_at <= ? ORDER BY s.next_run_at LIMIT 100"
        )))
        .bind(at)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Record a run (or a skipped one) and when the next is due. `next_run_at`
    /// `None` disables the schedule.
    pub async fn schedule_ran(
        &self,
        id: i64,
        at: i64,
        task_id: Option<i64>,
        error: Option<&str>,
        next_run_at: Option<i64>,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE schedules SET last_run_at = ?, last_task_id = COALESCE(?, last_task_id), \
             last_error = ?, next_run_at = ?, enabled = ? WHERE id = ?",
        )
        .bind(at)
        .bind(task_id)
        .bind(error)
        .bind(next_run_at)
        .bind(next_run_at.is_some())
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn delete_schedule(&self, id: i64) -> Result<bool, StoreError> {
        let r = sqlx::query("DELETE FROM schedules WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(r.rows_affected() == 1)
    }

    // ---- webhooks ----

    pub async fn create_webhook(
        &self,
        workspace_id: i64,
        created_by: i64,
        name: &str,
        secret_hash: &[u8],
        preset: &Preset,
        max_queued: i64,
    ) -> Result<Webhook, StoreError> {
        let t = now();
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO webhooks (workspace_id, project_id, created_by, name, prompt, secret_hash, \
             model, permission_mode, budget_usd, use_worktree, max_queued, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(workspace_id)
        .bind(preset.project_id)
        .bind(created_by)
        .bind(name)
        .bind(&preset.prompt)
        .bind(secret_hash)
        .bind(&preset.model)
        .bind(&preset.permission_mode)
        .bind(preset.budget_usd)
        .bind(preset.use_worktree)
        .bind(max_queued)
        .bind(t)
        .bind(t)
        .fetch_one(&self.pool)
        .await?;
        Ok(self.webhook(id).await?.expect("just inserted"))
    }

    pub async fn update_webhook(
        &self,
        id: i64,
        name: &str,
        preset: &Preset,
        enabled: bool,
        max_queued: i64,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE webhooks SET project_id = ?, name = ?, prompt = ?, model = ?, \
             permission_mode = ?, budget_usd = ?, use_worktree = ?, enabled = ?, max_queued = ?, \
             updated_at = ? WHERE id = ?",
        )
        .bind(preset.project_id)
        .bind(name)
        .bind(&preset.prompt)
        .bind(&preset.model)
        .bind(&preset.permission_mode)
        .bind(preset.budget_usd)
        .bind(preset.use_worktree)
        .bind(enabled)
        .bind(max_queued)
        .bind(now())
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn set_webhook_secret(&self, id: i64, secret_hash: &[u8]) -> Result<(), StoreError> {
        sqlx::query("UPDATE webhooks SET secret_hash = ?, updated_at = ? WHERE id = ?")
            .bind(secret_hash)
            .bind(now())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn touch_webhook(&self, id: i64) -> Result<(), StoreError> {
        sqlx::query("UPDATE webhooks SET last_used_at = ? WHERE id = ?")
            .bind(now())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn webhook(&self, id: i64) -> Result<Option<Webhook>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{WEBHOOK_SELECT} WHERE h.id = ?"
        )))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn workspace_webhooks(&self, workspace_id: i64) -> Result<Vec<Webhook>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{WEBHOOK_SELECT} WHERE h.workspace_id = ? ORDER BY h.name COLLATE NOCASE, h.id"
        )))
        .bind(workspace_id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn delete_webhook(&self, id: i64) -> Result<bool, StoreError> {
        let r = sqlx::query("DELETE FROM webhooks WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(r.rows_affected() == 1)
    }

    /// Tasks from this webhook that are queued or running.
    pub async fn webhook_active_tasks(&self, id: i64) -> Result<i64, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM tasks WHERE webhook_id = ? AND status IN ('queued', 'running')",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NewTask, NewUser};

    #[tokio::test]
    async fn schedules_and_webhooks_round_trip() {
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
        let preset = Preset {
            project_id: p.id,
            prompt: "check the logs".into(),
            permission_mode: Some("plan".into()),
            ..Preset::default()
        };

        let sch = s
            .create_schedule(
                ws.id,
                u.id,
                "Nightly",
                "0 2 * * *",
                "UTC",
                &preset,
                Some(100),
            )
            .await
            .unwrap();
        assert!(sch.enabled);
        assert_eq!(
            (sch.project_name.as_str(), sch.created_by_name.as_str()),
            ("tmp", "ann")
        );
        assert_eq!(s.due_schedules(99).await.unwrap().len(), 0);
        assert_eq!(s.due_schedules(100).await.unwrap().len(), 1);

        let task = s
            .create_task(&NewTask {
                workspace_id: ws.id,
                project_id: p.id,
                created_by: u.id,
                title: "Nightly",
                prompt: "check the logs",
                permission_mode: "plan",
                schedule_id: Some(sch.id),
                ..NewTask::default()
            })
            .await
            .unwrap();
        assert_eq!(task.schedule_name.as_deref(), Some("Nightly"));
        s.schedule_ran(sch.id, 100, Some(task.id), None, Some(200))
            .await
            .unwrap();
        let sch = s.schedule(sch.id).await.unwrap().unwrap();
        assert_eq!(
            (sch.last_task_id, sch.next_run_at),
            (Some(task.id), Some(200))
        );
        // A skipped run keeps the last task; no next run disables the schedule.
        s.schedule_ran(sch.id, 200, None, Some("skipped"), None)
            .await
            .unwrap();
        let sch = s.schedule(sch.id).await.unwrap().unwrap();
        assert_eq!(
            (sch.last_task_id, sch.enabled, sch.last_error.as_deref()),
            (Some(task.id), false, Some("skipped"))
        );

        let hook = s
            .create_webhook(ws.id, u.id, "CI", b"hash", &preset, 3)
            .await
            .unwrap();
        assert_eq!(hook.secret_hash, b"hash");
        let t2 = s
            .create_task(&NewTask {
                workspace_id: ws.id,
                project_id: p.id,
                created_by: u.id,
                title: "From CI",
                prompt: "x",
                permission_mode: "plan",
                webhook_id: Some(hook.id),
                callback_url: Some("https://example.com/cb"),
                ..NewTask::default()
            })
            .await
            .unwrap();
        assert_eq!(t2.webhook_name.as_deref(), Some("CI"));
        assert_eq!(t2.callback_url.as_deref(), Some("https://example.com/cb"));
        assert_eq!(s.webhook_active_tasks(hook.id).await.unwrap(), 1);

        // Deleting the source keeps its tasks.
        assert!(s.delete_webhook(hook.id).await.unwrap());
        assert!(s.delete_schedule(sch.id).await.unwrap());
        let t2 = s.task(t2.id).await.unwrap().unwrap();
        assert_eq!(
            (
                t2.webhook_id,
                s.task(task.id).await.unwrap().unwrap().schedule_id
            ),
            (None, None)
        );
    }
}
