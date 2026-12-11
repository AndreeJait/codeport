//! Codeport's own data in SQLite: users, sessions, workspaces, folder access,
//! settings and audit log. Claude transcripts are not stored here.

pub mod audit;
pub mod automation;
pub mod claude_sessions;
pub mod folders;
pub mod push;
pub mod sessions;
pub mod settings;
pub mod tasks;
pub mod usage;
pub mod users;
pub mod workspaces;

pub use audit::{AuditEntry, AuditQuery, NewAudit};
pub use automation::{Preset, Schedule, Webhook};
pub use claude_sessions::{ClaudeSession, FileStamp, IndexedSession, WorkspaceSession};
pub use folders::{Project, Root};
pub use push::{NewPushSubscription, PushPrefs, PushSubscription};
pub use sessions::{AuthSession, NewSession};
pub use tasks::{NewTask, Task, TaskOutcome};
pub use usage::{UsageBy, UsageQuery, UsageRow};
pub use users::{NewUser, User};
pub use workspaces::{Member, Role, Workspace, WorkspacePatch};

use std::{path::Path, str::FromStr, time::Duration};

use sqlx::{
    SqlitePool,
    migrate::Migrator,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};

/// Schema migrations, embedded in the binary and applied on startup.
pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// File name of the database inside the data directory.
pub const DB_FILE: &str = "codeport.db";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("migration error: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    /// A unique or foreign-key constraint failed (duplicate name, missing parent).
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("invalid value: {0}")]
    Invalid(String),
    #[error("i/o error on {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
}

/// Map constraint violations to [`StoreError::Conflict`].
pub(crate) fn map_conflict(e: sqlx::Error) -> StoreError {
    if let sqlx::Error::Database(db) = &e
        && (db.is_unique_violation() || db.is_foreign_key_violation())
    {
        return StoreError::Conflict(db.message().to_owned());
    }
    StoreError::Db(e)
}

/// Handle to the database. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Store {
    pool: SqlitePool,
}

impl Store {
    /// Open (creating if needed) `codeport.db` in `data_dir` and apply pending migrations.
    pub async fn open(data_dir: &Path) -> Result<Self, StoreError> {
        let path = data_dir.join(DB_FILE);
        prepare_files(data_dir, &path).await?;
        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true);
        Self::connect(options, 8).await
    }

    /// Open a private in-memory database (tests and tooling).
    pub async fn open_in_memory() -> Result<Self, StoreError> {
        // One connection: every in-memory connection would otherwise be its own database.
        let options = SqliteConnectOptions::from_str("sqlite::memory:")?;
        Self::connect(options, 1).await
    }

    async fn connect(options: SqliteConnectOptions, max: u32) -> Result<Self, StoreError> {
        let options = options
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(max)
            .connect_with(options)
            .await?;
        MIGRATOR.run(&pool).await?;
        Ok(Self { pool })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Cheap readiness check.
    pub async fn ping(&self) -> Result<(), StoreError> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    /// Write a consistent copy of the whole database to `dest`, which must not
    /// exist yet, while the daemon keeps running (`VACUUM INTO`). The copy is
    /// owner-only, like the database itself.
    pub async fn backup_to(&self, dest: &Path) -> Result<(), StoreError> {
        let io = |source| StoreError::Io {
            path: dest.display().to_string(),
            source,
        };
        let d = dest.to_str().ok_or_else(|| {
            io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "path is not UTF-8",
            ))
        })?;
        sqlx::query("VACUUM INTO ?")
            .bind(d)
            .execute(&self.pool)
            .await?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tokio::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o600))
                .await
                .map_err(io)?;
        }
        Ok(())
    }

    /// Flush and close all connections.
    pub async fn close(&self) {
        self.pool.close().await;
    }
}

/// The database holds password hashes and session tokens: owner-only access.
/// The file is created 0600 before SQLite opens it, so SQLite gives the -wal and
/// -shm files the same mode; modes left by older versions are tightened too.
async fn prepare_files(data_dir: &Path, db: &Path) -> Result<(), StoreError> {
    let io = |p: &Path| {
        let path = p.display().to_string();
        move |source| StoreError::Io { path, source }
    };
    tokio::fs::create_dir_all(data_dir)
        .await
        .map_err(io(data_dir))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mode = |m| std::fs::Permissions::from_mode(m);
        tokio::fs::set_permissions(data_dir, mode(0o700))
            .await
            .map_err(io(data_dir))?;
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(db)
            .map_err(io(db))?;
        for suffix in ["", "-wal", "-shm"] {
            let p = std::path::PathBuf::from(format!("{}{suffix}", db.display()));
            match tokio::fs::set_permissions(&p, mode(0o600)).await {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                r => r.map_err(io(&p))?,
            }
        }
    }
    #[cfg(not(unix))]
    let _ = db;
    Ok(())
}

/// Current time as unix seconds, the timestamp format used in every table.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::Row;

    const TABLES: &[&str] = &[
        "allowed_roots",
        "audit_log",
        "auth_sessions",
        "projects",
        "push_prefs",
        "push_subscriptions",
        "recovery_codes",
        "schedules",
        "session_costs",
        "session_origins",
        "session_prompts",
        "sessions_index",
        "settings",
        "tasks",
        "users",
        "webhooks",
        "workspace_members",
        "workspace_projects",
        "workspaces",
    ];

    async fn tables(store: &Store) -> Vec<String> {
        sqlx::query(
            "SELECT name FROM sqlite_master WHERE type = 'table' \
             AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_sqlx_%' ORDER BY name",
        )
        .fetch_all(store.pool())
        .await
        .unwrap()
        .iter()
        .map(|r| r.get::<String, _>("name"))
        .collect()
    }

    async fn insert_user(store: &Store, name: &str) -> Result<i64, sqlx::Error> {
        let t = now();
        let row = sqlx::query(
            "INSERT INTO users (username, password_hash, created_at, updated_at) \
             VALUES (?, 'x', ?, ?) RETURNING id",
        )
        .bind(name)
        .bind(t)
        .bind(t)
        .fetch_one(store.pool())
        .await?;
        Ok(row.get("id"))
    }

    #[tokio::test]
    async fn migrations_create_all_tables() {
        let store = Store::open_in_memory().await.unwrap();
        assert_eq!(tables(&store).await, TABLES);
    }

    #[tokio::test]
    async fn open_creates_file_reopens_and_is_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("nested/data");
        let store = Store::open(&data).await.unwrap();
        insert_user(&store, "alice").await.unwrap();
        store.close().await;

        // Reopening applies no new migrations and keeps the data.
        let store = Store::open(&data).await.unwrap();
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(n, 1);
        store.ping().await.unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&data), 0o700);
            for f in [DB_FILE, "codeport.db-wal", "codeport.db-shm"] {
                assert_eq!(mode(&data.join(f)), 0o600, "{f}");
            }
        }
    }

    #[tokio::test]
    async fn wal_and_foreign_keys_are_on() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(mode, "wal");
        let fk: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(fk, 1);
    }

    #[tokio::test]
    async fn usernames_are_unique_ignoring_case() {
        let store = Store::open_in_memory().await.unwrap();
        insert_user(&store, "Alice").await.unwrap();
        assert!(insert_user(&store, "alice").await.is_err());
    }

    #[tokio::test]
    async fn constraints_reject_bad_values() {
        let store = Store::open_in_memory().await.unwrap();
        let uid = insert_user(&store, "bob").await.unwrap();
        let t = now();
        let ws: i64 = sqlx::query_scalar(
            "INSERT INTO workspaces (name, slug, created_at, updated_at) \
             VALUES ('Team', 'team', ?, ?) RETURNING id",
        )
        .bind(t)
        .bind(t)
        .fetch_one(store.pool())
        .await
        .unwrap();

        // Unknown workspace role.
        let bad_role = sqlx::query(
            "INSERT INTO workspace_members (workspace_id, user_id, role, created_at) \
             VALUES (?, ?, 'superuser', ?)",
        )
        .bind(ws)
        .bind(uid)
        .bind(t)
        .execute(store.pool())
        .await;
        assert!(bad_role.is_err());

        // Membership pointing at a missing user (foreign keys enforced).
        let dangling = sqlx::query(
            "INSERT INTO workspace_members (workspace_id, user_id, role, created_at) \
             VALUES (?, 9999, 'viewer', ?)",
        )
        .bind(ws)
        .bind(t)
        .execute(store.pool())
        .await;
        assert!(dangling.is_err());

        // Invalid JSON in settings.
        let bad_json =
            sqlx::query("INSERT INTO settings (key, value_json, updated_at) VALUES ('k', '{', ?)")
                .bind(t)
                .execute(store.pool())
                .await;
        assert!(bad_json.is_err());

        // STRICT: text in an integer column.
        let bad_type = sqlx::query(
            "INSERT INTO users (username, password_hash, created_at, updated_at) \
             VALUES ('carol', 'x', 'yesterday', 0)",
        )
        .execute(store.pool())
        .await;
        assert!(bad_type.is_err());
    }

    #[tokio::test]
    async fn workspace_defaults() {
        let store = Store::open_in_memory().await.unwrap();
        let t = now();
        let row = sqlx::query(
            "INSERT INTO workspaces (name, slug, created_at, updated_at) VALUES ('W', 'w', ?, ?) \
             RETURNING default_permission_mode, ask_rules_json",
        )
        .bind(t)
        .bind(t)
        .fetch_one(store.pool())
        .await
        .unwrap();
        assert_eq!(row.get::<String, _>(0), "acceptEdits");
        let rules: String = row.get(1);
        assert!(rules.contains("Bash(rm *)") && rules.contains("Bash(git push *)"));
    }

    #[tokio::test]
    async fn deleting_a_user_cascades_and_keeps_audit() {
        let store = Store::open_in_memory().await.unwrap();
        let uid = insert_user(&store, "dave").await.unwrap();
        let t = now();
        sqlx::query(
            "INSERT INTO auth_sessions (user_id, token_hash, created_at, last_seen_at, expires_at) \
             VALUES (?, x'00', ?, ?, ?)",
        )
        .bind(uid)
        .bind(t)
        .bind(t)
        .bind(t + 60)
        .execute(store.pool())
        .await
        .unwrap();
        sqlx::query("INSERT INTO audit_log (user_id, action, at) VALUES (?, 'auth.login.ok', ?)")
            .bind(uid)
            .bind(t)
            .execute(store.pool())
            .await
            .unwrap();

        sqlx::query("DELETE FROM users WHERE id = ?")
            .bind(uid)
            .execute(store.pool())
            .await
            .unwrap();

        let sessions: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM auth_sessions")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(sessions, 0);
        let audit_user: Option<i64> = sqlx::query_scalar("SELECT user_id FROM audit_log")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(audit_user, None);
    }
}
