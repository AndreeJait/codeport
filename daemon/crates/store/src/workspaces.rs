//! Workspaces (teams) and their members.

use crate::{Store, StoreError, map_conflict, now};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use std::{fmt, str::FromStr};

const COLS: &str = "id, name, slug, default_model, default_permission_mode, allow_bash, \
    ask_rules_json, deny_rules_json, attribution_enabled, budget_usd_per_task, max_concurrent, \
    require_2fa, created_at, updated_at";

#[derive(Debug, Clone, FromRow)]
pub struct Workspace {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub default_model: Option<String>,
    pub default_permission_mode: String,
    pub allow_bash: bool,
    pub ask_rules_json: String,
    pub deny_rules_json: String,
    pub attribution_enabled: bool,
    pub budget_usd_per_task: Option<f64>,
    pub max_concurrent: Option<i64>,
    pub require_2fa: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Workspace role, ordered by privilege.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Viewer,
    Editor,
    Owner,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Editor => "editor",
            Self::Owner => "owner",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Role {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        match s {
            "viewer" => Ok(Self::Viewer),
            "editor" => Ok(Self::Editor),
            "owner" => Ok(Self::Owner),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, FromRow)]
pub struct Member {
    pub user_id: i64,
    pub username: String,
    pub display_name: String,
    pub role: String,
    pub created_at: i64,
}

/// Editable workspace settings. `None` leaves a field unchanged; for nullable
/// columns, `Some(None)` clears it.
#[derive(Debug, Clone, Default)]
pub struct WorkspacePatch {
    pub name: Option<String>,
    pub default_model: Option<Option<String>>,
    pub default_permission_mode: Option<String>,
    pub allow_bash: Option<bool>,
    pub ask_rules_json: Option<String>,
    pub deny_rules_json: Option<String>,
    pub attribution_enabled: Option<bool>,
    pub budget_usd_per_task: Option<Option<f64>>,
    pub max_concurrent: Option<Option<i64>>,
    pub require_2fa: Option<bool>,
}

/// Slugs: 2–40 chars of `a-z 0-9 -`, not starting or ending with `-`.
pub fn valid_slug(slug: &str) -> bool {
    (2..=40).contains(&slug.len())
        && !slug.starts_with('-')
        && !slug.ends_with('-')
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub const PERMISSION_MODES: &[&str] = &["default", "acceptEdits", "plan", "bypassPermissions"];

impl Store {
    pub async fn create_workspace(&self, name: &str, slug: &str) -> Result<Workspace, StoreError> {
        let t = now();
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "INSERT INTO workspaces (name, slug, created_at, updated_at) VALUES (?, ?, ?, ?) \
             RETURNING {COLS}"
        )))
        .bind(name)
        .bind(slug)
        .bind(t)
        .bind(t)
        .fetch_one(self.pool())
        .await
        .map_err(map_conflict)
    }

    pub async fn workspace_by_slug(&self, slug: &str) -> Result<Option<Workspace>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLS} FROM workspaces WHERE slug = ?"
        )))
        .bind(slug)
        .fetch_optional(self.pool())
        .await?)
    }

    pub async fn workspace_by_id(&self, id: i64) -> Result<Option<Workspace>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLS} FROM workspaces WHERE id = ?"
        )))
        .bind(id)
        .fetch_optional(self.pool())
        .await?)
    }

    pub async fn list_workspaces(&self) -> Result<Vec<Workspace>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLS} FROM workspaces ORDER BY name"
        )))
        .fetch_all(self.pool())
        .await?)
    }

    /// Workspaces a user belongs to, with their role.
    pub async fn list_user_workspaces(
        &self,
        user_id: i64,
    ) -> Result<Vec<(Workspace, Role)>, StoreError> {
        #[derive(FromRow)]
        struct Row {
            #[sqlx(flatten)]
            ws: Workspace,
            role: String,
        }
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT w.*, m.role FROM workspaces w \
             JOIN workspace_members m ON m.workspace_id = w.id \
             WHERE m.user_id = ? ORDER BY w.name",
        )
        .bind(user_id)
        .fetch_all(self.pool())
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|r| Some((r.ws, r.role.parse().ok()?)))
            .collect())
    }

    pub async fn update_workspace(&self, id: i64, p: &WorkspacePatch) -> Result<(), StoreError> {
        let mut tx = self.pool().begin().await?;
        macro_rules! set {
            ($col:literal, $val:expr) => {
                if let Some(v) = $val {
                    sqlx::query(concat!("UPDATE workspaces SET ", $col, " = ? WHERE id = ?"))
                        .bind(v)
                        .bind(id)
                        .execute(&mut *tx)
                        .await?;
                }
            };
        }
        set!("name", &p.name);
        set!("default_model", &p.default_model);
        set!("default_permission_mode", &p.default_permission_mode);
        set!("allow_bash", p.allow_bash);
        set!("ask_rules_json", &p.ask_rules_json);
        set!("deny_rules_json", &p.deny_rules_json);
        set!("attribution_enabled", p.attribution_enabled);
        set!("budget_usd_per_task", p.budget_usd_per_task);
        set!("max_concurrent", p.max_concurrent);
        set!("require_2fa", p.require_2fa);
        sqlx::query("UPDATE workspaces SET updated_at = ? WHERE id = ?")
            .bind(now())
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn delete_workspace(&self, id: i64) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM workspaces WHERE id = ?")
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    pub async fn list_members(&self, workspace_id: i64) -> Result<Vec<Member>, StoreError> {
        Ok(sqlx::query_as(
            "SELECT m.user_id, u.username, u.display_name, m.role, m.created_at \
             FROM workspace_members m JOIN users u ON u.id = m.user_id \
             WHERE m.workspace_id = ? ORDER BY u.username",
        )
        .bind(workspace_id)
        .fetch_all(self.pool())
        .await?)
    }

    pub async fn member_role(
        &self,
        workspace_id: i64,
        user_id: i64,
    ) -> Result<Option<Role>, StoreError> {
        let role: Option<String> = sqlx::query_scalar(
            "SELECT role FROM workspace_members WHERE workspace_id = ? AND user_id = ?",
        )
        .bind(workspace_id)
        .bind(user_id)
        .fetch_optional(self.pool())
        .await?;
        Ok(role.and_then(|r| r.parse().ok()))
    }

    /// Add a member or change their role.
    pub async fn set_member(
        &self,
        workspace_id: i64,
        user_id: i64,
        role: Role,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO workspace_members (workspace_id, user_id, role, created_at) \
             VALUES (?, ?, ?, ?) \
             ON CONFLICT (workspace_id, user_id) DO UPDATE SET role = excluded.role",
        )
        .bind(workspace_id)
        .bind(user_id)
        .bind(role.as_str())
        .bind(now())
        .execute(self.pool())
        .await
        .map_err(map_conflict)?;
        Ok(())
    }

    pub async fn remove_member(&self, workspace_id: i64, user_id: i64) -> Result<bool, StoreError> {
        let r = sqlx::query("DELETE FROM workspace_members WHERE workspace_id = ? AND user_id = ?")
            .bind(workspace_id)
            .bind(user_id)
            .execute(self.pool())
            .await?;
        Ok(r.rows_affected() == 1)
    }

    pub async fn count_owners(&self, workspace_id: i64) -> Result<i64, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM workspace_members WHERE workspace_id = ? AND role = 'owner'",
        )
        .bind(workspace_id)
        .fetch_one(self.pool())
        .await?)
    }

    /// Whether any workspace the user belongs to requires 2FA.
    pub async fn workspace_requires_2fa(&self, user_id: i64) -> Result<bool, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM workspace_members m JOIN workspaces w \
             ON w.id = m.workspace_id WHERE m.user_id = ? AND w.require_2fa = 1)",
        )
        .bind(user_id)
        .fetch_one(self.pool())
        .await?)
    }
}
