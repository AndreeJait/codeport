//! Web Push notifications: decides who hears about what, and delivers it to
//! their subscribed devices.
//!
//! Events:
//! - a background task ends (to the user who queued it);
//! - Claude asks for permission and nobody answers within
//!   `CODEPORT_PUSH_PERMISSION_AFTER_SECS` (to the user who sent the prompt);
//! - a reply that took at least `CODEPORT_PUSH_REPLY_AFTER_SECS` finishes.
//!
//! The delays keep quiet whoever is watching the chat. Payloads name the
//! event, the project and the tool, never prompts, commands or output: they
//! show on lock screens.

use crate::{
    config::Config,
    live::{Notice, NoticeHook, NoticeKind},
    state::AppState,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use codeport_auth::webpush::{self, Message, Outcome, Sender, Target, Urgency, VapidKey};
use codeport_store::{PushSubscription, StoreError, Task, push::VAPID_KEY};
use serde::Serialize;
use std::{
    path::Path,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::sync::mpsc;

/// What the service worker shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Payload {
    pub title: String,
    pub body: String,
    /// A path in the web app to open on click.
    pub url: String,
    /// Notifications with the same tag replace each other.
    pub tag: String,
}

/// Which preference gates a notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pref {
    Tasks,
    Permissions,
    Replies,
    /// "Send a test": always delivered.
    Test,
}

/// Messages captured instead of sent (tests): (subscription id, payload).
pub type Recorded = Arc<Mutex<Vec<(i64, Payload)>>>;

#[derive(Debug)]
enum Transport {
    Web(Sender),
    Memory(Recorded),
}

/// Push state shared by handlers. Inert until [`start`] loads the VAPID key.
#[derive(Debug)]
pub struct Push {
    enabled: bool,
    subject: String,
    hosts: Vec<String>,
    reply_after: Duration,
    permission_after: Duration,
    transport: OnceLock<Transport>,
    public_key: OnceLock<String>,
    tx: mpsc::UnboundedSender<Notice>,
    rx: Mutex<Option<mpsc::UnboundedReceiver<Notice>>>,
}

impl Push {
    pub fn new(config: &Config) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            enabled: config.push_enabled,
            subject: config.push_subject.clone(),
            hosts: config.push_hosts.clone(),
            reply_after: Duration::from_secs(config.push_reply_after_secs.unsigned_abs()),
            permission_after: Duration::from_secs(config.push_permission_after_secs.unsigned_abs()),
            transport: OnceLock::new(),
            public_key: OnceLock::new(),
            tx,
            rx: Mutex::new(Some(rx)),
        }
    }

    /// For the session manager: queue notices for the worker.
    pub fn hook(&self) -> NoticeHook {
        let tx = self.tx.clone();
        Arc::new(move |n| {
            let _ = tx.send(n); // worker gone (shutdown): drop
        })
    }

    /// The VAPID public key, once push is running.
    pub fn public_key(&self) -> Option<&str> {
        self.public_key.get().map(String::as_str)
    }

    /// Whether a browser's endpoint may be stored (and later POSTed to).
    pub fn endpoint_allowed(&self, endpoint: &str) -> bool {
        match self.transport.get() {
            Some(Transport::Memory(_)) => endpoint.starts_with("https://"),
            _ => webpush::endpoint_allowed(endpoint, &self.hosts),
        }
    }

    fn take_rx(&self) -> Option<mpsc::UnboundedReceiver<Notice>> {
        self.rx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

/// Load (or create) the VAPID key and start the notice worker. Does nothing
/// when push is turned off.
pub async fn start(state: &AppState) -> Result<(), StoreError> {
    if !state.push.enabled {
        tracing::info!("push notifications are off (CODEPORT_PUSH=off)");
        return Ok(());
    }
    let key = vapid_key(state).await?;
    let push = &state.push;
    let _ = push.public_key.set(key.public_key());
    let _ = push
        .transport
        .set(Transport::Web(Sender::new(key, push.subject.clone())));
    spawn_worker(state);
    Ok(())
}

/// Like [`start`], but messages are recorded instead of sent.
pub fn start_recording(state: &AppState) -> Recorded {
    let recorded = Recorded::default();
    let _ = state.push.public_key.set(VapidKey::generate().public_key());
    let _ = state
        .push
        .transport
        .set(Transport::Memory(recorded.clone()));
    spawn_worker(state);
    recorded
}

fn spawn_worker(state: &AppState) {
    let Some(mut rx) = state.push.take_rx() else {
        return; // already running
    };
    let state = state.clone();
    tokio::spawn(async move {
        while let Some(n) = rx.recv().await {
            tokio::spawn(on_notice(state.clone(), n));
        }
    });
}

const KEY_CONTEXT: &str = "push:vapid";

async fn vapid_key(state: &AppState) -> Result<VapidKey, StoreError> {
    if let Some(sealed) = state.store.setting::<String>(VAPID_KEY).await? {
        let opened = STANDARD
            .decode(sealed)
            .ok()
            .and_then(|b| state.secrets.open(&b, KEY_CONTEXT).ok())
            .and_then(|raw| VapidKey::from_bytes(&raw).ok());
        match opened {
            Some(k) => return Ok(k),
            None => tracing::warn!(
                "the stored push key cannot be read (was the secret key replaced?); \
                 creating a new one: every device must turn notifications on again"
            ),
        }
    }
    let key = VapidKey::generate();
    let sealed = state.secrets.seal(&key.to_bytes(), KEY_CONTEXT);
    state
        .store
        .set_setting(VAPID_KEY, &STANDARD.encode(sealed))
        .await?;
    tracing::info!("created the push notification key");
    Ok(key)
}

/// Delivery counts for one notification.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Delivery {
    pub sent: usize,
    pub failed: usize,
}

/// Send to every device of a user who wants this kind of notification.
pub async fn notify_user(
    state: &AppState,
    user_id: i64,
    pref: Pref,
    payload: &Payload,
    urgency: Urgency,
    ttl: Duration,
) -> Result<Delivery, StoreError> {
    let Some(transport) = state.push.transport.get() else {
        return Ok(Delivery::default());
    };
    let prefs = state.store.push_prefs(user_id).await?;
    let wanted = match pref {
        Pref::Tasks => prefs.tasks,
        Pref::Permissions => prefs.permissions,
        Pref::Replies => prefs.replies,
        Pref::Test => true,
    };
    if !wanted {
        return Ok(Delivery::default());
    }
    let json = serde_json::to_vec(payload).unwrap_or_default();
    let topic = topic(&payload.tag);
    let msg = Message {
        payload: &json,
        ttl,
        urgency,
        topic: Some(&topic),
    };
    let mut d = Delivery::default();
    for sub in state.store.push_targets(user_id).await? {
        match deliver(transport, &sub, &msg, payload).await {
            Outcome::Delivered => {
                d.sent += 1;
                state.store.record_push_result(sub.id, true).await?;
            }
            Outcome::Gone => {
                d.failed += 1;
                tracing::info!(subscription = sub.id, "push subscription expired; removed");
                state.store.drop_push_subscription(sub.id).await?;
            }
            Outcome::Failed(why) => {
                d.failed += 1;
                tracing::warn!(subscription = sub.id, error = why, "push failed");
                state.store.record_push_result(sub.id, false).await?;
            }
        }
    }
    Ok(d)
}

async fn deliver(
    transport: &Transport,
    sub: &PushSubscription,
    msg: &Message<'_>,
    payload: &Payload,
) -> Outcome {
    match transport {
        Transport::Web(sender) => {
            let to = Target {
                endpoint: &sub.endpoint,
                p256dh: &sub.p256dh,
                auth: &sub.auth,
            };
            sender.send(to, msg).await
        }
        Transport::Memory(rec) => {
            rec.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((sub.id, payload.clone()));
            Outcome::Delivered
        }
    }
}

/// A push service `Topic` (≤ 32 base64url characters) from a tag, so a newer
/// undelivered notice replaces an older one for the same thing.
fn topic(tag: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(tag.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(hash)[..32].to_owned()
}

/// May this user still see the workspace? (Removed members hear nothing.)
async fn still_allowed(state: &AppState, user_id: i64, workspace_id: i64) -> bool {
    let Ok(Some(user)) = state.store.user_by_id(user_id).await else {
        return false;
    };
    if user.disabled_at.is_some() {
        return false;
    }
    user.is_admin
        || matches!(
            state.store.member_role(workspace_id, user_id).await,
            Ok(Some(_))
        )
}

/// The project a folder belongs to, for the notification text.
async fn project_label(state: &AppState, workspace_id: i64, cwd: &Path) -> String {
    let projects = state
        .store
        .workspace_projects(workspace_id)
        .await
        .unwrap_or_default();
    projects
        .iter()
        .filter(|p| cwd.starts_with(&p.path))
        .max_by_key(|p| p.path.len())
        .map(|p| p.name.clone())
        .or_else(|| cwd.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "a project".to_owned())
}

fn minutes(d: Duration) -> String {
    let m = d.as_secs() / 60;
    match m {
        0 => format!("{}s", d.as_secs()),
        1..=59 => format!("{m} min"),
        _ => format!("{} h {} min", m / 60, m % 60),
    }
}

async fn on_notice(state: AppState, n: Notice) {
    let push = &state.push;
    let (pref, payload, urgency, ttl) = match &n.kind {
        NoticeKind::Permission { request_id, tool } => {
            tokio::time::sleep(push.permission_after).await;
            let still_pending = state
                .live
                .get(&n.session_id)
                .is_some_and(|l| l.pending_permission(request_id).is_some());
            if !still_pending {
                return;
            }
            let project = project_label(&state, n.workspace_id, &n.cwd).await;
            (
                Pref::Permissions,
                Payload {
                    title: "Claude is waiting for you".into(),
                    body: format!("Allow {tool}? · {project}"),
                    url: format!("/s/{}", n.session_id),
                    tag: format!("perm-{}", n.session_id),
                },
                Urgency::High,
                Duration::from_secs(3600),
            )
        }
        NoticeKind::TurnDone { elapsed, ok } => {
            if *elapsed < push.reply_after {
                return;
            }
            let project = project_label(&state, n.workspace_id, &n.cwd).await;
            (
                Pref::Replies,
                Payload {
                    title: if *ok {
                        "Claude finished".into()
                    } else {
                        "Claude stopped with an error".into()
                    },
                    body: format!("{project} · after {}", minutes(*elapsed)),
                    url: format!("/s/{}", n.session_id),
                    tag: format!("reply-{}", n.session_id),
                },
                Urgency::Normal,
                Duration::from_secs(6 * 3600),
            )
        }
    };
    if !still_allowed(&state, n.user_id, n.workspace_id).await {
        return;
    }
    if let Err(e) = notify_user(&state, n.user_id, pref, &payload, urgency, ttl).await {
        tracing::warn!(error = %e, "could not send a push notification");
    }
}

/// A task reached a final status (called by the runner).
pub async fn task_ended(state: &AppState, task_id: i64) {
    let Ok(Some(task)) = state.store.task(task_id).await else {
        return;
    };
    let Some(user_id) = task.created_by else {
        return;
    };
    if !still_allowed(&state.clone(), user_id, task.workspace_id).await {
        return;
    }
    let payload = task_payload(state, &task).await;
    if let Err(e) = notify_user(
        state,
        user_id,
        Pref::Tasks,
        &payload,
        Urgency::Normal,
        Duration::from_secs(24 * 3600),
    )
    .await
    {
        tracing::warn!(error = %e, task = task_id, "could not send a push notification");
    }
}

async fn task_payload(state: &AppState, t: &Task) -> Payload {
    let title = match t.status.as_str() {
        "succeeded" => "Task finished",
        "cancelled" => "Task cancelled",
        _ => "Task failed",
    };
    let url = match &t.session_id {
        Some(s) => format!("/s/{s}"),
        None => match state.store.workspace_by_id(t.workspace_id).await {
            Ok(Some(w)) => format!("/w/{}/tasks", w.slug),
            _ => "/".to_owned(),
        },
    };
    let mut name: String = t.title.chars().take(80).collect();
    if name.len() < t.title.len() {
        name.push('…');
    }
    Payload {
        title: title.into(),
        body: format!("#{} {name} · {}", t.id, t.project_name),
        url,
        tag: format!("task-{}", t.id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_are_short_and_stable() {
        let t = topic("perm-0b6c3f0e-1111-4222-8333-944455556666");
        assert_eq!(t.len(), 32);
        assert!(
            t.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        );
        assert_eq!(t, topic("perm-0b6c3f0e-1111-4222-8333-944455556666"));
        assert_ne!(t, topic("reply-0b6c3f0e-1111-4222-8333-944455556666"));
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(minutes(Duration::from_secs(42)), "42s");
        assert_eq!(minutes(Duration::from_secs(5 * 60 + 9)), "5 min");
        assert_eq!(minutes(Duration::from_secs(2 * 3600 + 7 * 60)), "2 h 7 min");
    }
}
