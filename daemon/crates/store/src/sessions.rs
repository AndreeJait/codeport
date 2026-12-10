//! Server-side login sessions.

use crate::{Store, StoreError, now};
use sqlx::FromRow;

const COLS: &str = "id, user_id, token_hash, mfa_pending, ip, user_agent, created_at, \
    last_seen_at, expires_at, revoked_at";

#[derive(Debug, Clone, FromRow)]
pub struct AuthSession {
    pub id: i64,
    pub user_id: i64,
    pub token_hash: Vec<u8>,
    pub mfa_pending: bool,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub created_at: i64,
    pub last_seen_at: i64,
    pub expires_at: i64,
    pub revoked_at: Option<i64>,
}

impl AuthSession {
    /// Not revoked, not past its absolute lifetime, not idle for too long.
    pub fn is_live(&self, at: i64, idle_secs: i64) -> bool {
        self.revoked_at.is_none() && self.expires_at > at && self.last_seen_at + idle_secs > at
    }
}

#[derive(Debug, Clone)]
pub struct NewSession<'a> {
    pub user_id: i64,
    pub token_hash: &'a [u8],
    pub mfa_pending: bool,
    pub ip: Option<&'a str>,
    pub user_agent: Option<&'a str>,
    pub expires_at: i64,
}

impl Store {
    pub async fn create_session(&self, s: &NewSession<'_>) -> Result<AuthSession, StoreError> {
        let t = now();
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "INSERT INTO auth_sessions (user_id, token_hash, mfa_pending, ip, user_agent, \
             created_at, last_seen_at, expires_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING {COLS}"
        )))
        .bind(s.user_id)
        .bind(s.token_hash)
        .bind(s.mfa_pending)
        .bind(s.ip)
        .bind(
            s.user_agent
                .map(|u| u.chars().take(512).collect::<String>()),
        )
        .bind(t)
        .bind(t)
        .bind(s.expires_at)
        .fetch_one(self.pool())
        .await?)
    }

    pub async fn session_by_token_hash(
        &self,
        hash: &[u8],
    ) -> Result<Option<AuthSession>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLS} FROM auth_sessions WHERE token_hash = ?"
        )))
        .bind(hash)
        .fetch_optional(self.pool())
        .await?)
    }

    pub async fn touch_session(&self, id: i64, ip: Option<&str>) -> Result<(), StoreError> {
        sqlx::query("UPDATE auth_sessions SET last_seen_at = ?, ip = COALESCE(?, ip) WHERE id = ?")
            .bind(now())
            .bind(ip)
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    pub async fn revoke_session(&self, id: i64) -> Result<(), StoreError> {
        sqlx::query("UPDATE auth_sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
            .bind(now())
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Revoke one of a user's sessions. False if it is not theirs.
    pub async fn revoke_user_session(&self, user_id: i64, id: i64) -> Result<bool, StoreError> {
        let r = sqlx::query(
            "UPDATE auth_sessions SET revoked_at = ? \
             WHERE id = ? AND user_id = ? AND revoked_at IS NULL",
        )
        .bind(now())
        .bind(id)
        .bind(user_id)
        .execute(self.pool())
        .await?;
        Ok(r.rows_affected() == 1)
    }

    /// Revoke every session of a user, optionally keeping one (the caller's).
    pub async fn revoke_user_sessions(
        &self,
        user_id: i64,
        keep: Option<i64>,
    ) -> Result<u64, StoreError> {
        let r = sqlx::query(
            "UPDATE auth_sessions SET revoked_at = ? \
             WHERE user_id = ? AND revoked_at IS NULL AND id IS NOT ?",
        )
        .bind(now())
        .bind(user_id)
        .bind(keep)
        .execute(self.pool())
        .await?;
        Ok(r.rows_affected())
    }

    /// Live, fully authenticated sessions of a user, newest first.
    pub async fn list_user_sessions(
        &self,
        user_id: i64,
        idle_secs: i64,
    ) -> Result<Vec<AuthSession>, StoreError> {
        let t = now();
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLS} FROM auth_sessions WHERE user_id = ? AND revoked_at IS NULL \
             AND mfa_pending = 0 AND expires_at > ? AND last_seen_at + ? > ? \
             ORDER BY last_seen_at DESC"
        )))
        .bind(user_id)
        .bind(t)
        .bind(idle_secs)
        .bind(t)
        .fetch_all(self.pool())
        .await?)
    }

    /// Delete sessions that ended more than `keep_secs` ago (housekeeping).
    pub async fn purge_sessions(&self, idle_secs: i64, keep_secs: i64) -> Result<u64, StoreError> {
        let cutoff = now() - keep_secs;
        let r = sqlx::query(
            "DELETE FROM auth_sessions WHERE expires_at < ? OR revoked_at < ? \
             OR last_seen_at + ? < ?",
        )
        .bind(cutoff)
        .bind(cutoff)
        .bind(idle_secs)
        .bind(cutoff)
        .execute(self.pool())
        .await?;
        Ok(r.rows_affected())
    }
}
