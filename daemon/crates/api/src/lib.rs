//! Codeport daemon: HTTP API.

pub mod automation;
pub mod backup;
pub mod bootstrap;
pub mod cli;
pub mod config;
pub mod error;
pub mod git;
pub mod indexer;
pub mod live;
pub mod net;
pub mod paths;
pub mod push;
pub mod routes;
pub mod session;
pub mod state;
pub mod tasks;
pub mod terminal;

pub use state::{AppState, LimitConfig};

use axum::{Json, Router, extract::State, http::StatusCode, middleware, routing::get};
use serde::Serialize;
use std::time::Duration;
use tower_http::trace::TraceLayer;

/// Build the HTTP router.
pub fn app(state: AppState) -> Router {
    let api = routes::api()
        .fallback(net::api_not_found)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            net::api_guard,
        ));
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .nest("/api", api)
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

/// Periodic cleanup: ended login sessions and idle rate-limit keys.
pub fn spawn_housekeeping(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(600));
        loop {
            tick.tick().await;
            match state
                .store
                .purge_sessions(state.config.session_idle_secs, 86_400)
                .await
            {
                Ok(n) if n > 0 => tracing::debug!(purged = n, "purged ended sessions"),
                Ok(_) => {}
                Err(e) => tracing::warn!(error = %e, "session purge failed"),
            }
            state.limits.shrink();
        }
    })
}
