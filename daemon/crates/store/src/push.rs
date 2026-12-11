//! Web Push subscriptions and per-user notification preferences
//! (tables `push_subscriptions`, `push_prefs`).

use crate::{Store, StoreError, now};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

/// The settings key holding the sealed VAPID private key.
pub const VAPID_KEY: &str = "push.vapid_key";

/// Stop sending to a subscription after this many failures in a row.
pub const MAX_FAILURES: i64 = 5;

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct PushSubscription {
    pub id: i64,
    pub user_id: i64,
    pub auth_session_id: Option<i64>,
    #[serde(skip)]
    pub endpoint: String,
    #[serde(skip)]
    pub p256dh: String,
    #[serde(skip)]
    pub auth: String,
    pub label: String,
    pub created_at: i64,
    pub last_ok_at: Option<i64>,
    pub failures: i64,
}

pub struct NewPushSubscription<'a> {
    pub user_id: i64,
    pub auth_session_id: i64,
    pub endpoint: &'a str,
    pub p256dh: &'a str,
    pub auth: &'a str,
    pub label: &'a str,
}

/// Which events a user wants pushed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, FromRow, Serialize, Deserialize)]
pub struct PushPrefs {
    /// A background task finished, failed or was cancelled.
    pub tasks: bool,
    /// Claude is waiting for a permission answer.
    pub permissions: bool,
    /// A long reply in a session finished.
    pub replies: bool,
}

impl Default for PushPrefs {
    fn default() -> Self {
        Self {
            tasks: true,
            permissions: true,
            replies: true,
        }
    }
}

const COLS: &str = "id, user_id, auth_session_id, endpoint, p256dh, auth, label, \
    created_at, last_ok_at, failures";

impl Store {
    /// Add or take over a subscription. A browser has one endpoint per site, so
    /// an endpoint seen before (e.g. another account signed in on the same
    /// browser) moves to the new user and session with the new keys.
    pub async fn upsert_push_subscription(
        &self,
        s: &NewPushSubscription<'_>,
    ) -> Result<PushSubscription, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "INSERT INTO push_subscriptions \
               (user_id, auth_session_id, endpoint, p256dh, auth, label, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT (endpoint) DO UPDATE SET \
               user_id = excluded.user_id, auth_session_id = excluded.auth_session_id, \
               p256dh = excluded.p256dh, auth = excluded.auth, label = excluded.label, \
               failures = 0 \
             RETURNING {COLS}"
        )))
        .bind(s.user_id)
        .bind(s.auth_session_id)
        .bind(s.endpoint)
        .bind(s.p256dh)
        .bind(s.auth)
        .bind(s.label)
        .bind(now())
        .fetch_one(self.pool())
        .await?)
    }

    pub async fn user_push_subscriptions(
        &self,
        user_id: i64,
    ) -> Result<Vec<PushSubscription>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLS} FROM push_subscriptions WHERE user_id = ? ORDER BY created_at DESC"
        )))
        .bind(user_id)
        .fetch_all(self.pool())
        .await?)
    }

    /// Subscriptions to notify: the user is active and the device has not
    /// failed too often.
    pub async fn push_targets(&self, user_id: i64) -> Result<Vec<PushSubscription>, StoreError> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLS} FROM push_subscriptions \
             WHERE user_id = ? AND failures < ? \
               AND EXISTS (SELECT 1 FROM users u WHERE u.id = user_id AND u.disabled_at IS NULL)"
        )))
        .bind(user_id)
        .bind(MAX_FAILURES)
        .fetch_all(self.pool())
        .await?)
    }

    /// Delete one of a user's subscriptions. False if it is not theirs.
    pub async fn delete_push_subscription(
        &self,
        user_id: i64,
        id: i64,
    ) -> Result<bool, StoreError> {
        let r = sqlx::query("DELETE FROM push_subscriptions WHERE id = ? AND user_id = ?")
            .bind(id)
            .bind(user_id)
            .execute(self.pool())
            .await?;
        Ok(r.rows_affected() == 1)
    }

    /// Delete the user's subscription with this endpoint (this device).
    pub async fn delete_push_endpoint(
        &self,
        user_id: i64,
        endpoint: &str,
    ) -> Result<bool, StoreError> {
        let r = sqlx::query("DELETE FROM push_subscriptions WHERE endpoint = ? AND user_id = ?")
            .bind(endpoint)
            .bind(user_id)
            .execute(self.pool())
            .await?;
        Ok(r.rows_affected() == 1)
    }

    /// The push service says the subscription is gone (404/410).
    pub async fn drop_push_subscription(&self, id: i64) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM push_subscriptions WHERE id = ?")
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    pub async fn record_push_result(&self, id: i64, ok: bool) -> Result<(), StoreError> {
        let q = if ok {
            sqlx::query("UPDATE push_subscriptions SET last_ok_at = ?, failures = 0 WHERE id = ?")
                .bind(now())
                .bind(id)
        } else {
            sqlx::query("UPDATE push_subscriptions SET failures = failures + 1 WHERE id = ?")
                .bind(id)
        };
        q.execute(self.pool()).await?;
        Ok(())
    }

    pub async fn push_prefs(&self, user_id: i64) -> Result<PushPrefs, StoreError> {
        let row: Option<PushPrefs> =
            sqlx::query_as("SELECT tasks, permissions, replies FROM push_prefs WHERE user_id = ?")
                .bind(user_id)
                .fetch_optional(self.pool())
                .await?;
        Ok(row.unwrap_or_default())
    }

    pub async fn set_push_prefs(&self, user_id: i64, p: PushPrefs) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO push_prefs (user_id, tasks, permissions, replies, updated_at) \
             VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT (user_id) DO UPDATE SET tasks = excluded.tasks, \
               permissions = excluded.permissions, replies = excluded.replies, \
               updated_at = excluded.updated_at",
        )
        .bind(user_id)
        .bind(p.tasks)
        .bind(p.permissions)
        .bind(p.replies)
        .bind(now())
        .execute(self.pool())
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NewSession, NewUser};

    async fn user(store: &Store, name: &str) -> i64 {
        store
            .create_user(&NewUser {
                username: name,
                display_name: "",
                password_hash: "x",
                is_admin: false,
                must_change_password: false,
            })
            .await
            .unwrap()
            .id
    }

    async fn login(store: &Store, user_id: i64, token: &[u8]) -> i64 {
        store
            .create_session(&NewSession {
                user_id,
                token_hash: token,
                mfa_pending: false,
                ip: None,
                user_agent: None,
                expires_at: now() + 3600,
            })
            .await
            .unwrap()
            .id
    }

    fn sub(user_id: i64, auth_session_id: i64, endpoint: &str) -> NewPushSubscription<'_> {
        NewPushSubscription {
            user_id,
            auth_session_id,
            endpoint,
            p256dh: "k",
            auth: "a",
            label: "Phone",
        }
    }

    #[tokio::test]
    async fn subscriptions_follow_users_and_sign_in_sessions() {
        let store = Store::open_in_memory().await.unwrap();
        let (alice, bob) = (user(&store, "alice").await, user(&store, "bob").await);
        let a1 = login(&store, alice, b"a1").await;
        let a2 = login(&store, alice, b"a2").await;
        let b1 = login(&store, bob, b"b1").await;

        let s1 = store
            .upsert_push_subscription(&sub(alice, a1, "https://p/1"))
            .await
            .unwrap();
        store
            .upsert_push_subscription(&sub(alice, a2, "https://p/2"))
            .await
            .unwrap();
        assert_eq!(store.push_targets(alice).await.unwrap().len(), 2);

        // Same browser, other account: the endpoint moves to bob.
        let moved = store
            .upsert_push_subscription(&sub(bob, b1, "https://p/1"))
            .await
            .unwrap();
        assert_eq!((moved.id, moved.user_id), (s1.id, bob));
        assert_eq!(store.push_targets(alice).await.unwrap().len(), 1);
        assert!(
            !store.delete_push_subscription(alice, s1.id).await.unwrap(),
            "not alice's"
        );

        // Revoking the sign-in session removes its subscription.
        store.revoke_user_sessions(alice, None).await.unwrap();
        assert!(
            store
                .user_push_subscriptions(alice)
                .await
                .unwrap()
                .is_empty()
        );

        // Failures stop delivery after MAX_FAILURES; a success resets them.
        for _ in 0..MAX_FAILURES {
            store.record_push_result(s1.id, false).await.unwrap();
        }
        assert!(store.push_targets(bob).await.unwrap().is_empty());
        store.record_push_result(s1.id, true).await.unwrap();
        assert_eq!(store.push_targets(bob).await.unwrap().len(), 1);

        // Disabled users get nothing.
        store.set_disabled(bob, true).await.unwrap();
        assert!(store.push_targets(bob).await.unwrap().is_empty());
        assert!(
            store
                .delete_push_endpoint(bob, "https://p/1")
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn expired_sessions_keep_the_subscription() {
        let store = Store::open_in_memory().await.unwrap();
        let alice = user(&store, "alice").await;
        let a1 = login(&store, alice, b"a1").await;
        store
            .upsert_push_subscription(&sub(alice, a1, "https://p/1"))
            .await
            .unwrap();
        sqlx::query("UPDATE auth_sessions SET expires_at = 1")
            .execute(store.pool())
            .await
            .unwrap();
        store.purge_sessions(60, 0).await.unwrap();
        let left = store.user_push_subscriptions(alice).await.unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].auth_session_id, None);
    }

    #[tokio::test]
    async fn prefs_default_on_and_persist() {
        let store = Store::open_in_memory().await.unwrap();
        let alice = user(&store, "alice").await;
        assert_eq!(store.push_prefs(alice).await.unwrap(), PushPrefs::default());
        let p = PushPrefs {
            tasks: true,
            permissions: false,
            replies: false,
        };
        store.set_push_prefs(alice, p).await.unwrap();
        assert_eq!(store.push_prefs(alice).await.unwrap(), p);
    }
}
