//! Append-only audit log.

use crate::{Store, StoreError, now};
use sqlx::FromRow;

#[derive(Debug, Clone, Default)]
pub struct NewAudit<'a> {
    pub user_id: Option<i64>,
    pub ip: Option<&'a str>,
    pub action: &'a str,
    pub target: Option<&'a str>,
    pub payload: Option<serde_json::Value>,
}

#[derive(Debug, Clone, FromRow)]
pub struct AuditEntry {
    pub id: i64,
    pub user_id: Option<i64>,
    pub username: Option<String>,
    pub ip: Option<String>,
    pub action: String,
    pub target: Option<String>,
    pub payload_json: Option<String>,
    pub at: i64,
}

#[derive(Debug, Clone, Default)]
pub struct AuditQuery<'a> {
    /// Entries older than this id (pagination, newest first).
    pub before_id: Option<i64>,
    pub user_id: Option<i64>,
    /// Matches `action` exactly or as a dotted prefix (`auth` matches `auth.login.ok`).
    pub action: Option<&'a str>,
    pub limit: i64,
}

impl Store {
    pub async fn audit(&self, e: &NewAudit<'_>) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO audit_log (user_id, ip, action, target, payload_json, at) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(e.user_id)
        .bind(e.ip)
        .bind(e.action)
        .bind(e.target)
        .bind(e.payload.as_ref().map(serde_json::Value::to_string))
        .bind(now())
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn list_audit(&self, q: &AuditQuery<'_>) -> Result<Vec<AuditEntry>, StoreError> {
        let prefix = q.action.map(|a| format!("{a}."));
        Ok(sqlx::query_as(
            "SELECT a.id, a.user_id, u.username, a.ip, a.action, a.target, a.payload_json, a.at \
             FROM audit_log a LEFT JOIN users u ON u.id = a.user_id \
             WHERE (? IS NULL OR a.id < ?) AND (? IS NULL OR a.user_id = ?) \
             AND (? IS NULL OR a.action = ? OR substr(a.action, 1, length(?)) = ?) \
             ORDER BY a.id DESC LIMIT ?",
        )
        .bind(q.before_id)
        .bind(q.before_id)
        .bind(q.user_id)
        .bind(q.user_id)
        .bind(q.action)
        .bind(q.action)
        .bind(&prefix)
        .bind(&prefix)
        .bind(q.limit.clamp(1, 500))
        .fetch_all(self.pool())
        .await?)
    }
}
