-- Index of Claude Code sessions, rebuilt from the transcripts in
-- $CLAUDE_CONFIG_DIR/projects (the source of truth) by the TranscriptIndexer.
CREATE TABLE sessions_index (
    session_id          TEXT    PRIMARY KEY,               -- transcript file stem (UUID)
    jsonl_path          TEXT    NOT NULL UNIQUE,
    cwd                 TEXT,                              -- from the records; matched against projects
    title               TEXT,
    first_prompt        TEXT,
    last_prompt         TEXT,
    model               TEXT,
    git_branch          TEXT,
    cli_version         TEXT,
    permission_mode     TEXT,
    started_at          INTEGER,
    last_activity       INTEGER,
    message_count       INTEGER NOT NULL DEFAULT 0,
    cost_usd            REAL,
    file_size           INTEGER NOT NULL,
    file_mtime_ms       INTEGER NOT NULL,
    indexed_at          INTEGER NOT NULL
) STRICT;
CREATE INDEX sessions_index_cwd ON sessions_index (cwd);
CREATE INDEX sessions_index_activity ON sessions_index (last_activity);

-- Sessions started through Codeport (Codeport's own data; the transcript may
-- not exist yet). Sessions without a row were started elsewhere ('cli').
CREATE TABLE session_origins (
    session_id          TEXT    PRIMARY KEY,
    origin              TEXT    NOT NULL CHECK (origin IN ('web', 'task')),
    started_by_user_id  INTEGER REFERENCES users (id) ON DELETE SET NULL,
    workspace_id        INTEGER REFERENCES workspaces (id) ON DELETE SET NULL,
    created_at          INTEGER NOT NULL
) STRICT;

-- Who sent which prompt through Codeport. message_uuid is filled when the CLI
-- echoes the prompt back (--replay-user-messages), linking it to the transcript.
CREATE TABLE session_prompts (
    id               INTEGER PRIMARY KEY,
    session_id       TEXT    NOT NULL,
    user_id          INTEGER REFERENCES users (id) ON DELETE SET NULL,
    message_uuid     TEXT,
    sent_at          INTEGER NOT NULL
) STRICT;
CREATE INDEX session_prompts_session ON session_prompts (session_id, id);
CREATE UNIQUE INDEX session_prompts_uuid ON session_prompts (session_id, message_uuid)
    WHERE message_uuid IS NOT NULL;
