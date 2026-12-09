//! Global settings stored as JSON values.

use crate::{Store, StoreError, now};
use serde::{Serialize, de::DeserializeOwned};

/// Require 2FA for every user, whatever the access mode (bool).
pub const REQUIRE_2FA: &str = "auth.require_2fa";

impl Store {
    /// Read a setting. A missing key or an undecodable value yields `None`.
    pub async fn setting<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>, StoreError> {
        let raw: Option<String> =
            sqlx::query_scalar("SELECT value_json FROM settings WHERE key = ?")
                .bind(key)
                .fetch_optional(self.pool())
                .await?;
        Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
    }

    pub async fn set_setting<T: Serialize>(&self, key: &str, value: &T) -> Result<(), StoreError> {
        let json = serde_json::to_string(value).map_err(|e| StoreError::Invalid(e.to_string()))?;
        sqlx::query(
            "INSERT INTO settings (key, value_json, updated_at) VALUES (?, ?, ?) \
             ON CONFLICT (key) DO UPDATE SET value_json = excluded.value_json, \
             updated_at = excluded.updated_at",
        )
        .bind(key)
        .bind(json)
        .bind(now())
        .execute(self.pool())
        .await?;
        Ok(())
    }
}
