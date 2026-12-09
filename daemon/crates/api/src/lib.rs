//! Codeport daemon: HTTP API.

pub mod config;

use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use codeport_store::Store;
use serde::Serialize;
use tower_http::trace::TraceLayer;

/// Shared state for all handlers.
#[derive(Debug, Clone)]
pub struct AppState {
    pub store: Store,
}

/// Build the HTTP router.
pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

#[derive(Debug, Serialize)]
struct Health {
    status: &'static str,
    version: &'static str,
}

/// Liveness probe. Unauthenticated; reveals nothing but the version.
async fn healthz() -> Json<Health> {
    Json(Health {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
    })
}

/// Readiness probe: the database answers. Unauthenticated; reveals no details.
async fn readyz(State(state): State<AppState>) -> StatusCode {
    match state.store.ping().await {
        Ok(()) => StatusCode::NO_CONTENT,
        Err(e) => {
            tracing::error!(error = %e, "readiness check failed");
            StatusCode::SERVICE_UNAVAILABLE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request, http::StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    async fn test_app() -> Router {
        let store = Store::open_in_memory().await.unwrap();
        app(AppState { store })
    }

    #[tokio::test]
    async fn healthz_returns_ok_and_version() {
        let res = test_app()
            .await
            .oneshot(Request::get("/healthz").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = res.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["status"], "ok");
        assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
    }

    #[tokio::test]
    async fn unknown_route_is_404() {
        let res = test_app()
            .await
            .oneshot(Request::get("/nope").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn readyz_checks_the_database() {
        let store = Store::open_in_memory().await.unwrap();
        let app = app(AppState {
            store: store.clone(),
        });
        let req = || Request::get("/readyz").body(Body::empty()).unwrap();
        assert_eq!(
            app.clone().oneshot(req()).await.unwrap().status(),
            StatusCode::NO_CONTENT
        );
        store.close().await;
        assert_eq!(
            app.oneshot(req()).await.unwrap().status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}
