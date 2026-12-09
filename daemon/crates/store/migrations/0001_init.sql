-- Codeport core schema: users, auth sessions, workspaces, folder access, settings, audit.
--
-- Conventions
--   * Timestamps are INTEGER unix seconds (UTC).
--   * Booleans are INTEGER 0/1 with a CHECK.
--   * Tables are STRICT so SQLite enforces column types.
--   * Claude transcripts are NOT stored here: ~/.claude is the source of truth.

-- Accounts. Only admins create users (no self-signup).
CREATE TABLE users (
    id                    INTEGER PRIMARY KEY,
    username              TEXT    NOT NULL UNIQUE COLLATE NOCASE,
    display_name          TEXT    NOT NULL DEFAULT '',
    password_hash         TEXT    NOT NULL,                 -- argon2id PHC string
    is_admin              INTEGER NOT NULL DEFAULT 0 CHECK (is_admin IN (0, 1)),
    must_change_password  INTEGER NOT NULL DEFAULT 0 CHECK (must_change_password IN (0, 1)),
    totp_secret_enc       BLOB,                             -- encrypted at rest; NULL = not set up
    totp_enabled          INTEGER NOT NULL DEFAULT 0 CHECK (totp_enabled IN (0, 1)),
    totp_last_step        INTEGER,                          -- last accepted TOTP step (replay guard)
    failed_logins         INTEGER NOT NULL DEFAULT 0,
    locked_until          INTEGER,
    disabled_at           INTEGER,
    created_at            INTEGER NOT NULL,
    updated_at            INTEGER NOT NULL
) STRICT;

-- One-time 2FA recovery codes (hashed).
CREATE TABLE recovery_codes (
    id          INTEGER PRIMARY KEY,
    user_id     INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    code_hash   BLOB    NOT NULL,
    used_at     INTEGER,
    created_at  INTEGER NOT NULL
) STRICT;
CREATE INDEX recovery_codes_user ON recovery_codes (user_id);

-- Server-side login sessions. The cookie holds a random 256-bit token; only its hash is stored.
CREATE TABLE auth_sessions (
    id            INTEGER PRIMARY KEY,
    user_id       INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    token_hash    BLOB    NOT NULL UNIQUE,
    mfa_pending   INTEGER NOT NULL DEFAULT 0 CHECK (mfa_pending IN (0, 1)), -- password ok, 2FA not yet
    ip            TEXT,
    user_agent    TEXT,
    created_at    INTEGER NOT NULL,
    last_seen_at  INTEGER NOT NULL,
    expires_at    INTEGER NOT NULL,                          -- absolute lifetime
    revoked_at    INTEGER
) STRICT;
CREATE INDEX auth_sessions_user ON auth_sessions (user_id);
CREATE INDEX auth_sessions_expires ON auth_sessions (expires_at);

-- Workspaces (teams) and their defaults for Claude sessions.
CREATE TABLE workspaces (
    id                       INTEGER PRIMARY KEY,
    name                     TEXT    NOT NULL,
    slug                     TEXT    NOT NULL UNIQUE COLLATE NOCASE,
    default_model            TEXT,
    default_permission_mode  TEXT    NOT NULL DEFAULT 'acceptEdits'
        CHECK (default_permission_mode IN ('default', 'acceptEdits', 'plan', 'bypassPermissions')),
    allow_bash               INTEGER NOT NULL DEFAULT 1 CHECK (allow_bash IN (0, 1)),
    -- acceptEdits auto-approves simple file commands, so these always ask (see docs/SPIKE.md).
    ask_rules_json           TEXT    NOT NULL DEFAULT '["Bash(rm *)","Bash(mv *)","Bash(git push *)"]'
        CHECK (json_valid(ask_rules_json)),
    deny_rules_json          TEXT    NOT NULL DEFAULT '[]' CHECK (json_valid(deny_rules_json)),
    attribution_enabled      INTEGER NOT NULL DEFAULT 0 CHECK (attribution_enabled IN (0, 1)),
    budget_usd_per_task      REAL,
    max_concurrent           INTEGER,
    require_2fa              INTEGER NOT NULL DEFAULT 0 CHECK (require_2fa IN (0, 1)),
    created_at               INTEGER NOT NULL,
    updated_at               INTEGER NOT NULL
) STRICT;

CREATE TABLE workspace_members (
    workspace_id  INTEGER NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    user_id       INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    role          TEXT    NOT NULL CHECK (role IN ('owner', 'editor', 'viewer')),
    created_at    INTEGER NOT NULL,
    PRIMARY KEY (workspace_id, user_id)
) STRICT;
CREATE INDEX workspace_members_user ON workspace_members (user_id);

-- Level 1 folder access: admin allowlist of host folders. Mounted at the same
-- absolute path in the container (D7), so one path serves both sides.
CREATE TABLE allowed_roots (
    id          INTEGER PRIMARY KEY,
    path        TEXT    NOT NULL UNIQUE,                    -- canonical absolute path
    label       TEXT    NOT NULL DEFAULT '',
    enabled     INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at  INTEGER NOT NULL
) STRICT;

-- A project is a folder inside an allowed root.
CREATE TABLE projects (
    id          INTEGER PRIMARY KEY,
    root_id     INTEGER NOT NULL REFERENCES allowed_roots (id) ON DELETE CASCADE,
    path        TEXT    NOT NULL UNIQUE,                    -- canonical absolute path
    name        TEXT    NOT NULL,
    created_at  INTEGER NOT NULL
) STRICT;
CREATE INDEX projects_root ON projects (root_id);

-- Level 2 folder access: projects assigned to workspaces (many-to-many).
CREATE TABLE workspace_projects (
    workspace_id  INTEGER NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    project_id    INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    created_at    INTEGER NOT NULL,
    PRIMARY KEY (workspace_id, project_id)
) STRICT;
CREATE INDEX workspace_projects_project ON workspace_projects (project_id);

-- Global settings as JSON values.
CREATE TABLE settings (
    key         TEXT    PRIMARY KEY,
    value_json  TEXT    NOT NULL CHECK (json_valid(value_json)),
    updated_at  INTEGER NOT NULL
) STRICT;

-- Append-only audit trail. user_id is NULL for unknown users (e.g. failed login).
CREATE TABLE audit_log (
    id            INTEGER PRIMARY KEY,
    user_id       INTEGER REFERENCES users (id) ON DELETE SET NULL,
    ip            TEXT,
    action        TEXT    NOT NULL,                         -- e.g. auth.login.ok, user.create
    target        TEXT,
    payload_json  TEXT    CHECK (payload_json IS NULL OR json_valid(payload_json)),
    at            INTEGER NOT NULL
) STRICT;
CREATE INDEX audit_log_at ON audit_log (at);
CREATE INDEX audit_log_user ON audit_log (user_id, at);
