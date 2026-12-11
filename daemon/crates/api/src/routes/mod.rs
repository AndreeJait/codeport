//! HTTP routes. Every `/api` route runs behind [`crate::net::api_guard`].

pub mod admin;
pub mod auth;
pub mod automation;
pub mod files;
pub mod folders;
pub mod live;
pub mod me;
pub mod push;
pub mod sessions;
pub mod tasks;
pub mod terminal;
pub mod workspaces;

use crate::state::AppState;
use axum::{
    Router,
    routing::{delete, get, post, put},
};

pub fn api() -> Router<AppState> {
    Router::new()
        // Sign-in
        .route("/auth/config", get(auth::config))
        .route("/auth/login", post(auth::login))
        .route("/auth/2fa", post(auth::two_factor))
        .route("/auth/logout", post(auth::logout))
        // Own account
        .route("/me", get(me::get).patch(me::update))
        .route("/me/password", post(me::change_password))
        .route("/me/2fa/setup", post(me::totp_setup))
        .route("/me/2fa/enable", post(me::totp_enable))
        .route("/me/2fa/disable", post(me::totp_disable))
        .route("/me/2fa/recovery-codes", post(me::regenerate_codes))
        .route("/me/sessions", get(me::sessions))
        .route(
            "/me/sessions/revoke-others",
            post(me::revoke_other_sessions),
        )
        .route("/me/sessions/{id}", delete(me::revoke_session))
        .route("/me/push", get(push::get))
        .route("/me/push/subscribe", post(push::subscribe))
        .route("/me/push/unsubscribe", post(push::unsubscribe))
        .route("/me/push/devices/{id}", delete(push::remove_device))
        .route("/me/push/prefs", put(push::set_prefs))
        .route("/me/push/test", post(push::test))
        // Admin
        .route(
            "/admin/users",
            get(admin::list_users).post(admin::create_user),
        )
        .route(
            "/admin/users/{id}",
            get(admin::get_user).patch(admin::update_user),
        )
        .route(
            "/admin/users/{id}/reset-password",
            post(admin::reset_password),
        )
        .route("/admin/users/{id}/reset-2fa", post(admin::reset_2fa))
        .route("/admin/users/{id}/unlock", post(admin::unlock))
        .route(
            "/admin/users/{id}/revoke-sessions",
            post(admin::revoke_sessions),
        )
        .route(
            "/admin/settings",
            get(admin::get_settings).put(admin::put_settings),
        )
        .route("/admin/audit", get(admin::audit))
        .route(
            "/admin/roots",
            get(folders::list_roots).post(folders::create_root),
        )
        .route(
            "/admin/roots/{id}",
            axum::routing::patch(folders::update_root).delete(folders::delete_root),
        )
        .route("/admin/roots/{id}/browse", get(folders::browse_root))
        .route(
            "/admin/projects",
            get(folders::list_projects).post(folders::create_project),
        )
        .route("/admin/projects/{id}", delete(folders::delete_project))
        // Workspaces
        .route(
            "/workspaces",
            get(workspaces::list).post(workspaces::create),
        )
        .route(
            "/workspaces/{slug}",
            get(workspaces::get)
                .patch(workspaces::update)
                .delete(workspaces::delete),
        )
        .route(
            "/workspaces/{slug}/members",
            get(workspaces::members).post(workspaces::add_member),
        )
        .route(
            "/workspaces/{slug}/members/{user_id}",
            put(workspaces::change_member).delete(workspaces::remove_member),
        )
        .route(
            "/workspaces/{slug}/projects",
            get(folders::workspace_projects),
        )
        .route("/workspaces/{slug}/sessions", get(sessions::list))
        // Claude sessions
        .route("/sessions/{sid}", get(sessions::get))
        .route(
            "/sessions/{sid}/messages",
            get(sessions::history).post(live::send),
        )
        .route("/sessions", post(live::create))
        .route("/sessions/{sid}/events", get(live::events))
        .route("/sessions/{sid}/interrupt", post(live::interrupt))
        .route("/sessions/{sid}/stop", post(live::stop))
        .route(
            "/sessions/{sid}/permissions/{request_id}",
            post(live::answer),
        )
        .route(
            "/workspaces/{slug}/projects/{project_id}",
            put(folders::assign_project).delete(folders::unassign_project),
        )
        // files & changes (read-only)
        .route(
            "/workspaces/{slug}/projects/{project_id}/tree",
            get(files::tree),
        )
        .route(
            "/workspaces/{slug}/projects/{project_id}/file",
            get(files::file),
        )
        .route(
            "/workspaces/{slug}/projects/{project_id}/git/status",
            get(files::git_status),
        )
        .route(
            "/workspaces/{slug}/projects/{project_id}/git/diff",
            get(files::git_diff),
        )
        // tasks & usage
        .route(
            "/workspaces/{slug}/tasks",
            get(tasks::list).post(tasks::create),
        )
        // Automation: schedules and webhooks
        .route(
            "/workspaces/{slug}/schedules",
            get(automation::list_schedules).post(automation::create_schedule),
        )
        .route("/schedules/preview", get(automation::preview))
        .route(
            "/schedules/{id}",
            put(automation::update_schedule).delete(automation::delete_schedule),
        )
        .route("/schedules/{id}/run", post(automation::run_schedule))
        .route(
            "/workspaces/{slug}/webhooks",
            get(automation::list_webhooks).post(automation::create_webhook),
        )
        .route(
            "/webhooks/{id}",
            put(automation::update_webhook).delete(automation::delete_webhook),
        )
        .route("/webhooks/{id}/rotate", post(automation::rotate_webhook))
        // Public trigger (bearer token, no cookies): see net::api_guard.
        .route("/hooks/{id}", post(automation::trigger))
        .route("/hooks/{id}/tasks/{task_id}", get(automation::task_status))
        // web terminals (owner-only)
        .route(
            "/workspaces/{slug}/projects/{project_id}/terminals",
            get(terminal::list).post(terminal::create),
        )
        .route("/terminals", get(terminal::mine))
        .route("/terminals/{id}", delete(terminal::delete))
        .route("/terminals/{id}/events", get(terminal::events))
        .route("/terminals/{id}/input", post(terminal::input))
        .route("/terminals/{id}/resize", post(terminal::resize))
        .route("/tasks/{id}", get(tasks::get))
        .route("/tasks/{id}/cancel", post(tasks::cancel))
        .route("/tasks/{id}/worktree", delete(tasks::remove_worktree))
        .route("/me/tasks/finished", get(tasks::finished))
        .route("/workspaces/{slug}/usage", get(tasks::workspace_usage))
        .route("/admin/usage", get(tasks::admin_usage))
}
