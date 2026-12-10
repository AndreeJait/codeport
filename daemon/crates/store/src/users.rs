//! Users and 2FA recovery codes.

use crate::{Store, StoreError, map_conflict, now};
use sqlx::FromRow;

const COLS: &str = "id, username, display_name, password_hash, is_admin, must_change_password, \
    totp_secret_enc, totp_enabled, totp_last_step, failed_logins, locked_until, disabled_at, \
    created_at, updated_at";

#[derive(Debug, Clone, FromRow)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub display_name: String,
    pub password_hash: String,
    pub is_admin: bool,
    pub must_change_password: bool,
    pub totp_secret_enc: Option<Vec<u8>>,
    pub totp_enabled: bool,
    pub totp_last_step: Option<i64>,
    pub failed_logins: i64,
    pub locked_until: Option<i64>,
    pub disabled_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl User {
    pub fn is_disabled(&self) -> bool {
        self.disabled_at.is_some()
    }
    pub fn is_locked(&self, at: i64) -> bool {
        self.locked_until.is_some_and(|t| t > at)
    }
}

#[derive(Debug, Clone)]
pub struct NewUser<'a> {
    pub username: &'a str,
    pub display_name: &'a str,
    pub password_hash: &'a str,
    pub is_admin: bool,
    pub must_change_password: bool,
}

/// Usernames: 2–32 chars of `a-z 0-9 . _ -`, starting with a letter or digit.
/// Kept simple so they are safe in URLs, logs and TOTP labels.
pub fn valid_username(name: &str) -> bool {
    let len = name.len();
    (2..=32).contains(&len)
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

impl Store {
    pub async fn count_users(&self) -> Result<i64, StoreError> {
        Ok(sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(self.pool())
            .await?)
    }

    /// Enabled admins.
    pub async fn count_active_admins(&self) -> Result<i64, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM users WHERE is_admin = 1 AND disabled_at IS NULL",
        )
        .fetch_one(self.pool())
        .await?)
    }

    pub async fn create_user(&self, u: &NewUser<'_>) -> Result<User, StoreError> {
        let t = now();
        sqlx::query_as::<_, User>(sqlx::AssertSqlSafe(format!(
            "INSERT INTO users (username, display_name, password_hash, is_admin, \
             must_change_password, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?) \
             RETURNING {COLS}"
        )))
        .bind(u.username)
        .bind(u.display_name)
        .bind(u.password_hash)
        .bind(u.is_admin)
        .bind(u.must_change_password)
        .bind(t)
        .bind(t)
        .fetch_one(self.pool())
        .await
        .map_err(map_conflict)
    }

    pub async fn user_by_id(&self, id: i64) -> Result<Option<User>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLS} FROM users WHERE id = ?"
        )))
        .bind(id)
        .fetch_optional(self.pool())
        .await?)
    }

    pub async fn user_by_username(&self, username: &str) -> Result<Option<User>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLS} FROM users WHERE username = ?"
        )))
        .bind(username)
        .fetch_optional(self.pool())
        .await?)
    }

    pub async fn list_users(&self) -> Result<Vec<User>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLS} FROM users ORDER BY username"
        )))
        .fetch_all(self.pool())
        .await?)
    }

    /// Count a failed login; lock the account once `max_failures` is reached.
    /// The lock doubles with each further failure, capped at `max_lock_secs`.
    /// Returns the new `locked_until`, if locked.
    pub async fn record_login_failure(
        &self,
        id: i64,
        max_failures: i64,
        base_lock_secs: i64,
        max_lock_secs: i64,
    ) -> Result<Option<i64>, StoreError> {
        let t = now();
        let failures: i64 = sqlx::query_scalar(
            "UPDATE users SET failed_logins = failed_logins + 1, updated_at = ? WHERE id = ? \
             RETURNING failed_logins",
        )
        .bind(t)
        .bind(id)
        .fetch_one(self.pool())
        .await?;
        if failures < max_failures {
            return Ok(None);
        }
        let exp = u32::try_from((failures - max_failures).min(20)).unwrap_or(20);
        let lock = base_lock_secs
            .saturating_mul(2i64.saturating_pow(exp))
            .min(max_lock_secs);
        let until = t + lock;
        sqlx::query("UPDATE users SET locked_until = ? WHERE id = ?")
            .bind(until)
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(Some(until))
    }

    pub async fn record_login_success(&self, id: i64) -> Result<(), StoreError> {
        self.exec_user(
            "UPDATE users SET failed_logins = 0, locked_until = NULL, updated_at = ? WHERE id = ?",
            id,
        )
        .await
    }

    pub async fn unlock_user(&self, id: i64) -> Result<(), StoreError> {
        self.record_login_success(id).await
    }

    pub async fn set_password(
        &self,
        id: i64,
        password_hash: &str,
        must_change: bool,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE users SET password_hash = ?, must_change_password = ?, failed_logins = 0, \
             locked_until = NULL, updated_at = ? WHERE id = ?",
        )
        .bind(password_hash)
        .bind(must_change)
        .bind(now())
        .bind(id)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn set_display_name(&self, id: i64, name: &str) -> Result<(), StoreError> {
        sqlx::query("UPDATE users SET display_name = ?, updated_at = ? WHERE id = ?")
            .bind(name)
            .bind(now())
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    pub async fn set_admin(&self, id: i64, is_admin: bool) -> Result<(), StoreError> {
        sqlx::query("UPDATE users SET is_admin = ?, updated_at = ? WHERE id = ?")
            .bind(is_admin)
            .bind(now())
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    pub async fn set_disabled(&self, id: i64, disabled: bool) -> Result<(), StoreError> {
        let t = now();
        sqlx::query("UPDATE users SET disabled_at = ?, updated_at = ? WHERE id = ?")
            .bind(disabled.then_some(t))
            .bind(t)
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Store a new (not yet confirmed) TOTP secret. 2FA stays off until confirmed.
    pub async fn set_totp_pending(&self, id: i64, secret_enc: &[u8]) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE users SET totp_secret_enc = ?, totp_enabled = 0, totp_last_step = NULL, \
             updated_at = ? WHERE id = ?",
        )
        .bind(secret_enc)
        .bind(now())
        .bind(id)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Turn 2FA on and store its recovery codes, atomically.
    pub async fn enable_totp(
        &self,
        id: i64,
        step: i64,
        recovery_hashes: &[Vec<u8>],
    ) -> Result<(), StoreError> {
        let mut tx = self.pool().begin().await?;
        sqlx::query(
            "UPDATE users SET totp_enabled = 1, totp_last_step = ?, updated_at = ? WHERE id = ?",
        )
        .bind(step)
        .bind(now())
        .bind(id)
        .execute(&mut *tx)
        .await?;
        replace_codes(&mut tx, id, recovery_hashes).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Turn 2FA off: forget the secret and recovery codes.
    pub async fn disable_totp(&self, id: i64) -> Result<(), StoreError> {
        let mut tx = self.pool().begin().await?;
        sqlx::query(
            "UPDATE users SET totp_secret_enc = NULL, totp_enabled = 0, totp_last_step = NULL, \
             updated_at = ? WHERE id = ?",
        )
        .bind(now())
        .bind(id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM recovery_codes WHERE user_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Accept a TOTP step only if it is newer than the last accepted one
    /// (a code can be used once). Returns false on replay.
    pub async fn advance_totp_step(&self, id: i64, step: i64) -> Result<bool, StoreError> {
        let r = sqlx::query(
            "UPDATE users SET totp_last_step = ? \
             WHERE id = ? AND (totp_last_step IS NULL OR totp_last_step < ?)",
        )
        .bind(step)
        .bind(id)
        .bind(step)
        .execute(self.pool())
        .await?;
        Ok(r.rows_affected() == 1)
    }

    pub async fn replace_recovery_codes(
        &self,
        id: i64,
        hashes: &[Vec<u8>],
    ) -> Result<(), StoreError> {
        let mut tx = self.pool().begin().await?;
        replace_codes(&mut tx, id, hashes).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Consume a recovery code. Returns false if unknown or already used.
    pub async fn use_recovery_code(&self, id: i64, hash: &[u8]) -> Result<bool, StoreError> {
        let r = sqlx::query(
            "UPDATE recovery_codes SET used_at = ? \
             WHERE user_id = ? AND code_hash = ? AND used_at IS NULL",
        )
        .bind(now())
        .bind(id)
        .bind(hash)
        .execute(self.pool())
        .await?;
        Ok(r.rows_affected() == 1)
    }

    pub async fn unused_recovery_codes(&self, id: i64) -> Result<i64, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM recovery_codes WHERE user_id = ? AND used_at IS NULL",
        )
        .bind(id)
        .fetch_one(self.pool())
        .await?)
    }

    async fn exec_user(&self, sql: &'static str, id: i64) -> Result<(), StoreError> {
        sqlx::query(sql)
            .bind(now())
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }
}

async fn replace_codes(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    id: i64,
    hashes: &[Vec<u8>],
) -> Result<(), StoreError> {
    sqlx::query("DELETE FROM recovery_codes WHERE user_id = ?")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    let t = now();
    for h in hashes {
        sqlx::query("INSERT INTO recovery_codes (user_id, code_hash, created_at) VALUES (?, ?, ?)")
            .bind(id)
            .bind(h)
            .bind(t)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}
