-- Background tasks: a prompt queued for a project, run unattended as a Codeport
-- session (origin 'task'), optionally in its own git worktree.
CREATE TABLE tasks (
    id               INTEGER PRIMARY KEY,
    workspace_id     INTEGER NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    project_id       INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    created_by       INTEGER REFERENCES users (id) ON DELETE SET NULL,
    title            TEXT    NOT NULL,
    prompt           TEXT    NOT NULL,
    -- Resolved when queued (workspace defaults applied, permissions checked).
    model            TEXT,
    permission_mode  TEXT    NOT NULL,
    budget_usd       REAL,
    use_worktree     INTEGER NOT NULL DEFAULT 0,
    -- Filled when the task starts.
    worktree         TEXT,
    branch           TEXT,
    session_id       TEXT,
    status           TEXT    NOT NULL DEFAULT 'queued'
                     CHECK (status IN ('queued', 'running', 'succeeded', 'failed', 'cancelled')),
    created_at       INTEGER NOT NULL,
    started_at       INTEGER,
    finished_at      INTEGER,
    -- From the CLI's result message.
    cost_usd         REAL,
    duration_ms      INTEGER,
    num_turns        INTEGER,
    result           TEXT,
    error            TEXT
) STRICT;
CREATE INDEX tasks_workspace ON tasks (workspace_id, id);
CREATE INDEX tasks_status ON tasks (status, id);
CREATE INDEX tasks_creator ON tasks (created_by, finished_at);

-- Token usage per session, summed from the transcript's assistant messages.
ALTER TABLE sessions_index ADD COLUMN input_tokens INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions_index ADD COLUMN output_tokens INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions_index ADD COLUMN cache_read_tokens INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions_index ADD COLUMN cache_write_tokens INTEGER NOT NULL DEFAULT 0;
-- Make the indexer read every transcript again to fill them.
UPDATE sessions_index SET file_size = -1;

-- Cost of Codeport sessions, added up from the CLI's per-turn results
-- (transcripts don't always record it).
CREATE TABLE session_costs (
    session_id  TEXT    PRIMARY KEY,
    cost_usd    REAL    NOT NULL,
    updated_at  INTEGER NOT NULL
) STRICT;
