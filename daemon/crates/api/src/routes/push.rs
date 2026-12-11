//! The signed-in user's push notification devices and preferences.

use crate::{
    error::{ApiError, ApiResult, JsonBody, PathParams},
    push::{self, Payload, Pref},
    session::Authed,
    state::AppState,
};
use axum::{Json, extract::State, http::StatusCode};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use codeport_auth::webpush::Urgency;
use codeport_store::{NewPushSubscription, PushPrefs};
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Serialize)]
pub struct Device {
    id: i64,
    label: String,
    created_at: i64,
    last_ok_at: Option<i64>,
    failures: i64,
    /// Subscribed from the session making this request.
    current: bool,
}

#[derive(Serialize)]
pub struct PushInfo {
    /// Push is running on the server.
    available: bool,
    /// VAPID key for `pushManager.subscribe`.
    public_key: Option<String>,
    prefs: PushPrefs,
    devices: Vec<Device>,
}

pub async fn get(State(state): State<AppState>, a: Authed) -> ApiResult<Json<PushInfo>> {
    let devices = state
        .store
        .user_push_subscriptions(a.user.id)
        .await?
        .into_iter()
        .map(|s| Device {
            id: s.id,
            label: s.label,
            created_at: s.created_at,
            last_ok_at: s.last_ok_at,
            failures: s.failures,
            current: s.auth_session_id == Some(a.session.id),
        })
        .collect();
    let public_key = state.push.public_key().map(str::to_owned);
    Ok(Json(PushInfo {
        available: public_key.is_some(),
        public_key,
        prefs: state.store.push_prefs(a.user.id).await?,
        devices,
    }))
}

#[derive(Deserialize)]
pub struct Keys {
    p256dh: String,
    auth: String,
}

/// The browser's `PushSubscription.toJSON()`, plus a device label.
#[derive(Deserialize)]
pub struct SubscribeBody {
    endpoint: String,
    keys: Keys,
    #[serde(default)]
    label: String,
}

fn decoded_len(b64: &str) -> Option<usize> {
    URL_SAFE_NO_PAD
        .decode(b64.trim_end_matches('='))
        .ok()
        .map(|v| v.len())
}

pub async fn subscribe(
    State(state): State<AppState>,
    a: Authed,
    JsonBody(b): JsonBody<SubscribeBody>,
) -> ApiResult<StatusCode> {
    if state.push.public_key().is_none() {
        return Err(ApiError::conflict(
            "push_unavailable",
            "Push notifications are turned off on this server.",
        ));
    }
    if b.endpoint.len() > 2048 || !state.push.endpoint_allowed(&b.endpoint) {
        return Err(ApiError::bad_request(
            "push_service_not_allowed",
            "This browser's push service is not allowed. An admin can add it with CODEPORT_PUSH_HOSTS.",
        ));
    }
    if decoded_len(&b.keys.p256dh) != Some(65) || decoded_len(&b.keys.auth) != Some(16) {
        return Err(ApiError::bad_request(
            "invalid_subscription",
            "The browser sent an invalid push subscription.",
        ));
    }
    let label: String = b.label.trim().chars().take(60).collect();
    let label = if label.is_empty() {
        "Browser".to_owned()
    } else {
        label
    };
    let sub = state
        .store
        .upsert_push_subscription(&NewPushSubscription {
            user_id: a.user.id,
            auth_session_id: a.session.id,
            endpoint: &b.endpoint,
            p256dh: &b.keys.p256dh,
            auth: &b.keys.auth,
            label: &label,
        })
        .await?;
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "push.subscribe",
            Some(&sub.id.to_string()),
            Some(serde_json::json!({ "label": label })),
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct UnsubscribeBody {
    endpoint: String,
}

/// Forget this browser's subscription (the client unsubscribes it too).
pub async fn unsubscribe(
    State(state): State<AppState>,
    a: Authed,
    JsonBody(b): JsonBody<UnsubscribeBody>,
) -> ApiResult<StatusCode> {
    if state
        .store
        .delete_push_endpoint(a.user.id, &b.endpoint)
        .await?
    {
        state
            .audit(
                Some(a.user.id),
                a.ip.as_deref(),
                "push.unsubscribe",
                None,
                None,
            )
            .await;
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove_device(
    State(state): State<AppState>,
    a: Authed,
    PathParams(id): PathParams<i64>,
) -> ApiResult<StatusCode> {
    if !state.store.delete_push_subscription(a.user.id, id).await? {
        return Err(ApiError::not_found());
    }
    state
        .audit(
            Some(a.user.id),
            a.ip.as_deref(),
            "push.device_remove",
            Some(&id.to_string()),
            None,
        )
        .await;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn set_prefs(
    State(state): State<AppState>,
    a: Authed,
    JsonBody(p): JsonBody<PushPrefs>,
) -> ApiResult<Json<PushPrefs>> {
    state.store.set_push_prefs(a.user.id, p).await?;
    Ok(Json(p))
}

/// Send a test notification to all of the caller's devices.
pub async fn test(State(state): State<AppState>, a: Authed) -> ApiResult<Json<push::Delivery>> {
    if state.push.public_key().is_none() {
        return Err(ApiError::conflict(
            "push_unavailable",
            "Push notifications are turned off on this server.",
        ));
    }
    let payload = Payload {
        title: "Codeport".into(),
        body: "Notifications work on this device.".into(),
        url: "/account".into(),
        tag: "test".into(),
    };
    let d = push::notify_user(
        &state,
        a.user.id,
        Pref::Test,
        &payload,
        Urgency::Normal,
        Duration::from_secs(300),
    )
    .await?;
    Ok(Json(d))
}
