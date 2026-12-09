-- Index of Claude Code sessions, rebuilt from the transcripts in
-- $CLAUDE_CONFIG_DIR/projects (the source of truth) by the TranscriptIndexer.
-- Only `origin` and `started_by_user_id` are Codeport's own data: the indexer
-- never overwrites them.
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
    origin              TEXT    NOT NULL DEFAULT 'cli' CHECK (origin IN ('cli', 'web', 'task')),
    started_by_user_id  INTEGER REFERENCES users (id) ON DELETE SET NULL,
    file_size           INTEGER NOT NULL,
    file_mtime_ms       INTEGER NOT NULL,
    indexed_at          INTEGER NOT NULL
) STRICT;
CREATE INDEX sessions_index_cwd ON sessions_index (cwd);
CREATE INDEX sessions_index_activity ON sessions_index (last_activity);

