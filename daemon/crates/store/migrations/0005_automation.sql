-- Automation: scheduled tasks and inbound webhooks. Both queue ordinary tasks
-- as the user who set them up; that user's role, the project and the run
-- options are checked again every time one fires.

CREATE TABLE schedules (
    id               INTEGER PRIMARY KEY,
    workspace_id     INTEGER NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    project_id       INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    created_by       INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name             TEXT    NOT NULL,
    prompt           TEXT    NOT NULL,
    cron             TEXT    NOT NULL,                 -- 5 fields: minute hour day month weekday
    timezone         TEXT    NOT NULL DEFAULT 'UTC',   -- IANA name
    model            TEXT,                             -- NULL: workspace default at run time
    permission_mode  TEXT,                             -- NULL: workspace default at run time
    budget_usd       REAL,
    use_worktree     INTEGER NOT NULL DEFAULT 0 CHECK (use_worktree IN (0, 1)),
    enabled          INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    next_run_at      INTEGER,                          -- NULL while disabled
    last_run_at      INTEGER,
    last_task_id     INTEGER,
    last_error       TEXT,                             -- why the last run queued nothing
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL
) STRICT;
CREATE INDEX schedules_due ON schedules (enabled, next_run_at);
CREATE INDEX schedules_workspace ON schedules (workspace_id);

CREATE TABLE webhooks (
    id               INTEGER PRIMARY KEY,
    workspace_id     INTEGER NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    project_id       INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    created_by       INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name             TEXT    NOT NULL,
    -- Prompt template. `{{input}}` is replaced by the request's input; without
    -- it the input is appended; an empty template uses the input as the prompt.
    prompt           TEXT    NOT NULL DEFAULT '',
    secret_hash      BLOB    NOT NULL,                 -- SHA-256 of the bearer token
    model            TEXT,
    permission_mode  TEXT,
    budget_usd       REAL,
    use_worktree     INTEGER NOT NULL DEFAULT 0 CHECK (use_worktree IN (0, 1)),
    enabled          INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    max_queued       INTEGER NOT NULL DEFAULT 3,       -- queued + running tasks at once
    last_used_at     INTEGER,
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL
) STRICT;
CREATE INDEX webhooks_workspace ON webhooks (workspace_id);

-- What started a task (NULL: a person, from the web app).
ALTER TABLE tasks ADD COLUMN schedule_id INTEGER REFERENCES schedules (id) ON DELETE SET NULL;
ALTER TABLE tasks ADD COLUMN webhook_id INTEGER REFERENCES webhooks (id) ON DELETE SET NULL;
-- Where to POST the outcome when the task ends (set by the webhook caller).
ALTER TABLE tasks ADD COLUMN callback_url TEXT;
CREATE INDEX tasks_webhook ON tasks (webhook_id, status);
