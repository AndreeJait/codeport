//! Folder access: the admin allowlist (roots), projects inside them, and the
//! projects assigned to each workspace. Paths are stored canonical; callers
//! canonicalize before writing (see the daemon's path-jail helper).

use crate::{Store, StoreError, map_conflict, now};
use sqlx::FromRow;

#[derive(Debug, Clone, FromRow)]
pub struct Root {
    pub id: i64,
    pub path: String,
    pub label: String,
    pub enabled: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, FromRow)]
pub struct Project {
    pub id: i64,
    pub root_id: i64,
    pub path: String,
    pub name: String,
    pub created_at: i64,
}

const PROJECT_COLS: &str = "p.id, p.root_id, p.path, p.name, p.created_at";

impl Store {
    pub async fn list_roots(&self) -> Result<Vec<Root>, StoreError> {
        Ok(sqlx::query_as(
            "SELECT id, path, label, enabled, created_at FROM allowed_roots ORDER BY path",
        )
        .fetch_all(self.pool())
        .await?)
    }

    pub async fn root_by_id(&self, id: i64) -> Result<Option<Root>, StoreError> {
        Ok(sqlx::query_as(
            "SELECT id, path, label, enabled, created_at FROM allowed_roots WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(self.pool())
        .await?)
    }

    pub async fn create_root(&self, path: &str, label: &str) -> Result<Root, StoreError> {
        sqlx::query_as(
            "INSERT INTO allowed_roots (path, label, created_at) VALUES (?, ?, ?) \
             RETURNING id, path, label, enabled, created_at",
        )
        .bind(path)
        .bind(label)
        .bind(now())
        .fetch_one(self.pool())
        .await
        .map_err(map_conflict)
    }

    pub async fn update_root(
        &self,
        id: i64,
        label: Option<&str>,
        enabled: Option<bool>,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE allowed_roots SET label = COALESCE(?, label), \
             enabled = COALESCE(?, enabled) WHERE id = ?",
        )
        .bind(label)
        .bind(enabled)
        .bind(id)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Delete a root and (cascading) its projects and their assignments.
    pub async fn delete_root(&self, id: i64) -> Result<bool, StoreError> {
        let r = sqlx::query("DELETE FROM allowed_roots WHERE id = ?")
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(r.rows_affected() == 1)
    }

    pub async fn list_projects(&self) -> Result<Vec<Project>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {PROJECT_COLS} FROM projects p ORDER BY p.path"
        )))
        .fetch_all(self.pool())
        .await?)
    }

    pub async fn project_by_id(&self, id: i64) -> Result<Option<Project>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {PROJECT_COLS} FROM projects p WHERE p.id = ?"
        )))
        .bind(id)
        .fetch_optional(self.pool())
        .await?)
    }

    pub async fn create_project(
        &self,
        root_id: i64,
        path: &str,
        name: &str,
    ) -> Result<Project, StoreError> {
        sqlx::query_as(
            "INSERT INTO projects (root_id, path, name, created_at) VALUES (?, ?, ?, ?) \
             RETURNING id, root_id, path, name, created_at",
        )
        .bind(root_id)
        .bind(path)
        .bind(name)
        .bind(now())
        .fetch_one(self.pool())
        .await
        .map_err(map_conflict)
    }

    pub async fn delete_project(&self, id: i64) -> Result<bool, StoreError> {
        let r = sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(r.rows_affected() == 1)
    }

    /// Projects assigned to a workspace (only those under enabled roots).
    pub async fn workspace_projects(&self, workspace_id: i64) -> Result<Vec<Project>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {PROJECT_COLS} FROM projects p \
             JOIN workspace_projects wp ON wp.project_id = p.id \
             JOIN allowed_roots r ON r.id = p.root_id \
             WHERE wp.workspace_id = ? AND r.enabled = 1 ORDER BY p.name"
        )))
        .bind(workspace_id)
        .fetch_all(self.pool())
        .await?)
    }

    pub async fn assign_project(
        &self,
        workspace_id: i64,
        project_id: i64,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO workspace_projects (workspace_id, project_id, created_at) \
             VALUES (?, ?, ?) ON CONFLICT DO NOTHING",
        )
        .bind(workspace_id)
        .bind(project_id)
        .bind(now())
        .execute(self.pool())
        .await
        .map_err(map_conflict)?;
        Ok(())
    }

    pub async fn unassign_project(
        &self,
        workspace_id: i64,
        project_id: i64,
    ) -> Result<bool, StoreError> {
        let r =
            sqlx::query("DELETE FROM workspace_projects WHERE workspace_id = ? AND project_id = ?")
                .bind(workspace_id)
                .bind(project_id)
                .execute(self.pool())
                .await?;
        Ok(r.rows_affected() == 1)
    }

    /// Every project a user can reach through their workspaces (enabled roots only).
    pub async fn user_projects(&self, user_id: i64) -> Result<Vec<Project>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT DISTINCT {PROJECT_COLS} FROM projects p \
             JOIN workspace_projects wp ON wp.project_id = p.id \
             JOIN workspace_members m ON m.workspace_id = wp.workspace_id \
             JOIN allowed_roots r ON r.id = p.root_id \
             WHERE m.user_id = ? AND r.enabled = 1 ORDER BY p.path"
        )))
        .bind(user_id)
        .fetch_all(self.pool())
        .await?)
    }
}
