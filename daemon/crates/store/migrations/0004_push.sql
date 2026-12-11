-- Web Push: one subscription per browser/device, owned by a user and tied to
-- the sign-in session that created it.

CREATE TABLE push_subscriptions (
    id               INTEGER PRIMARY KEY,
    user_id          INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- The sign-in session that subscribed. Revoking it (sign out, "sign out
    -- other devices", password change) deletes the subscription (trigger
    -- below). A session that only expires is purged later; the subscription
    -- then stays, so a phone keeps getting notifications between visits.
    auth_session_id  INTEGER REFERENCES auth_sessions (id) ON DELETE SET NULL,
    endpoint         TEXT    NOT NULL UNIQUE,
    p256dh           TEXT    NOT NULL,   -- browser's public key, base64url
    auth             TEXT    NOT NULL,   -- browser's auth secret, base64url
    label            TEXT    NOT NULL DEFAULT '',
    created_at       INTEGER NOT NULL,
    last_ok_at       INTEGER,
    failures         INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX push_subscriptions_user ON push_subscriptions (user_id);
CREATE INDEX push_subscriptions_session ON push_subscriptions (auth_session_id);

CREATE TRIGGER push_subscriptions_revoke
AFTER UPDATE OF revoked_at ON auth_sessions
WHEN NEW.revoked_at IS NOT NULL
BEGIN
    DELETE FROM push_subscriptions WHERE auth_session_id = NEW.id;
END;

-- Which events a user wants pushed. No row = the defaults (all on).
CREATE TABLE push_prefs (
    user_id      INTEGER PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    tasks        INTEGER NOT NULL DEFAULT 1 CHECK (tasks IN (0, 1)),
    permissions  INTEGER NOT NULL DEFAULT 1 CHECK (permissions IN (0, 1)),
    replies      INTEGER NOT NULL DEFAULT 1 CHECK (replies IN (0, 1)),
    updated_at   INTEGER NOT NULL
) STRICT;
