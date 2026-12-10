//! Usage and cost, aggregated from the session index (tokens from the
//! transcripts; cost from Codeport's per-turn results, else the transcript).
//! Sessions are matched to projects by working directory, the innermost
//! project winning, like the session list.

use crate::{Store, StoreError, now};
use serde::Serialize;
use sqlx::FromRow;

/// Group usage by this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageBy {
    User,
    Project,
    Workspace,
    Day,
}

pub struct UsageQuery {
    pub by: UsageBy,
    /// Only sessions active in the last `days` days.
    pub days: i64,
    /// Only this workspace's projects (all projects when `None`).
    pub workspace_id: Option<i64>,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct UsageRow {
    /// User name, project name, workspace slug, or `YYYY-MM-DD`; `None` for
    /// sessions started outside Codeport (grouped by user).
    pub key: Option<String>,
    pub sessions: i64,
    pub messages: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    /// Sum of the known costs; sessions without one are left out.
    pub cost_usd: Option<f64>,
    /// Sessions in the row whose cost is unknown.
    pub sessions_without_cost: i64,
}

impl Store {
    pub async fn add_session_cost(&self, session_id: &str, usd: f64) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO session_costs (session_id, cost_usd, updated_at) VALUES (?, ?, ?) \
             ON CONFLICT (session_id) DO UPDATE SET cost_usd = cost_usd + excluded.cost_usd, \
             updated_at = excluded.updated_at",
        )
        .bind(session_id)
        .bind(usd)
        .bind(now())
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn usage(&self, q: &UsageQuery) -> Result<Vec<UsageRow>, StoreError> {
        let (key, join) = match q.by {
            UsageBy::User => ("u.username", ""),
            UsageBy::Project => ("m.project_name", ""),
            UsageBy::Workspace => (
                "w.slug",
                "JOIN workspace_projects wp ON wp.project_id = m.project_id \
                 JOIN workspaces w ON w.id = wp.workspace_id",
            ),
            UsageBy::Day => ("date(s.last_activity, 'unixepoch')", ""),
        };
        // m: each session with its innermost project (enabled roots only).
        let sql = format!(
            "WITH m AS ( \
               SELECT s.session_id, p.id AS project_id, p.name AS project_name, \
                 ROW_NUMBER() OVER (PARTITION BY s.session_id ORDER BY length(p.path) DESC) AS rn \
               FROM sessions_index s \
               JOIN projects p ON s.cwd = p.path OR substr(s.cwd, 1, length(p.path) + 1) = p.path || '/' \
               JOIN allowed_roots r ON r.id = p.root_id AND r.enabled = 1 \
               WHERE s.last_activity >= ?1 AND s.message_count > 0 \
             ) \
             SELECT {key} AS key, COUNT(*) AS sessions, SUM(s.message_count) AS messages, \
               SUM(s.input_tokens) AS input_tokens, SUM(s.output_tokens) AS output_tokens, \
               SUM(s.cache_read_tokens) AS cache_read_tokens, \
               SUM(s.cache_write_tokens) AS cache_write_tokens, \
               SUM(COALESCE(c.cost_usd, s.cost_usd)) AS cost_usd, \
               SUM(COALESCE(c.cost_usd, s.cost_usd) IS NULL) AS sessions_without_cost \
             FROM m JOIN sessions_index s ON s.session_id = m.session_id \
             LEFT JOIN session_origins o ON o.session_id = s.session_id \
             LEFT JOIN users u ON u.id = o.started_by_user_id \
             LEFT JOIN session_costs c ON c.session_id = s.session_id \
             {join} \
             WHERE m.rn = 1 AND (?2 IS NULL OR m.project_id IN \
               (SELECT project_id FROM workspace_projects WHERE workspace_id = ?2)) \
             GROUP BY 1 ORDER BY {order} LIMIT 500",
            order = if q.by == UsageBy::Day {
                "1 DESC"
            } else {
                "cost_usd DESC NULLS LAST, output_tokens DESC"
            },
        );
        let since = now() - q.days.clamp(1, 3650) * 86_400;
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .bind(since)
            .bind(q.workspace_id)
            .fetch_all(self.pool())
            .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{IndexedSession, NewUser};

    #[tokio::test]
    async fn groups_and_costs() {
        let s = Store::open_in_memory().await.unwrap();
        let ann = s
            .create_user(&NewUser {
                username: "ann",
                display_name: "Ann",
                password_hash: "x",
                is_admin: false,
                must_change_password: false,
            })
            .await
            .unwrap();
        let root = s.create_root("/srv", "").await.unwrap();
        let app = s.create_project(root.id, "/srv/app", "app").await.unwrap();
        let web = s
            .create_project(root.id, "/srv/app/web", "web")
            .await
            .unwrap();
        let ws = s.create_workspace("W", "w").await.unwrap();
        s.assign_project(ws.id, app.id).await.unwrap();
        s.assign_project(ws.id, web.id).await.unwrap();
        let t = now();
        for (sid, cwd, out, cost) in [
            ("a", "/srv/app", 100, Some(1.0)),
            ("b", "/srv/app/web/src", 50, None),
            ("c", "/elsewhere", 999, Some(9.0)),
        ] {
            s.upsert_indexed_session(&IndexedSession {
                session_id: sid.into(),
                jsonl_path: format!("/x/{sid}.jsonl"),
                cwd: Some(cwd.into()),
                last_activity: Some(t),
                message_count: 2,
                cost_usd: cost,
                output_tokens: out,
                ..Default::default()
            })
            .await
            .unwrap();
        }
        s.set_session_origin("b", "web", Some(ann.id), Some(ws.id))
            .await
            .unwrap();
        s.add_session_cost("b", 0.25).await.unwrap();
        s.add_session_cost("b", 0.25).await.unwrap();

        let by = |by| UsageQuery {
            by,
            days: 30,
            workspace_id: Some(ws.id),
        };
        let rows = s.usage(&by(UsageBy::Project)).await.unwrap();
        let got: Vec<_> = rows
            .iter()
            .map(|r| (r.key.as_deref(), r.output_tokens, r.cost_usd))
            .collect();
        assert_eq!(
            got,
            vec![(Some("app"), 100, Some(1.0)), (Some("web"), 50, Some(0.5))]
        );

        let rows = s.usage(&by(UsageBy::User)).await.unwrap();
        let got: Vec<_> = rows
            .iter()
            .map(|r| (r.key.as_deref(), r.sessions))
            .collect();
        assert_eq!(got, vec![(None, 1), (Some("ann"), 1)]);

        let rows = s.usage(&by(UsageBy::Workspace)).await.unwrap();
        assert_eq!((rows.len(), rows[0].sessions), (1, 2));
        let all = s
            .usage(&UsageQuery {
                by: UsageBy::Day,
                days: 30,
                workspace_id: None,
            })
            .await
            .unwrap();
        assert_eq!(
            all[0].sessions, 2,
            "the session outside every project is not counted"
        );
    }
}
