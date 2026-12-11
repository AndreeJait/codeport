//! Shared application state.

use crate::{
    config::{AccessMode, Config},
    error::{ApiError, ApiResult},
    indexer::Indexer,
    live::{ManagerConfig, SessionManager},
};
use codeport_auth::{cf_access::CfAccess, secretbox::SecretBox};
use codeport_store::{NewAudit, Store, User, settings};
use governor::{DefaultKeyedRateLimiter, Quota, RateLimiter, clock::Clock};
use std::{num::NonZeroU32, sync::Arc};

/// Rate limits per client IP.
#[derive(Debug, Clone, Copy)]
pub struct LimitConfig {
    /// Login and 2FA attempts per minute.
    pub auth_per_minute: u32,
    /// All other API requests per minute.
    pub api_per_minute: u32,
}

impl Default for LimitConfig {
    fn default() -> Self {
        Self {
            auth_per_minute: 10,
            api_per_minute: 600,
        }
    }
}

pub struct Limits {
    auth: DefaultKeyedRateLimiter<String>,
    api: DefaultKeyedRateLimiter<String>,
}

impl std::fmt::Debug for Limits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Limits(..)")
    }
}

fn quota(per_minute: u32) -> Quota {
    Quota::per_minute(NonZeroU32::new(per_minute.max(1)).unwrap_or(NonZeroU32::MIN))
}

fn check(limiter: &DefaultKeyedRateLimiter<String>, ip: Option<&str>) -> ApiResult<()> {
    let key = ip.unwrap_or("unknown").to_owned();
    limiter.check_key(&key).map_err(|not_until| {
        let wait = not_until.wait_time_from(governor::clock::DefaultClock::default().now());
        ApiError::too_many(
            "rate_limited",
            i64::try_from(wait.as_secs()).unwrap_or(60) + 1,
        )
    })
}

impl Limits {
    pub fn new(c: LimitConfig) -> Self {
        Self {
            auth: RateLimiter::keyed(quota(c.auth_per_minute)),
            api: RateLimiter::keyed(quota(c.api_per_minute)),
        }
    }
    pub fn check_auth(&self, ip: Option<&str>) -> ApiResult<()> {
        check(&self.auth, ip)
    }
    pub fn check_api(&self, ip: Option<&str>) -> ApiResult<()> {
        check(&self.api, ip)
    }
    /// Forget idle keys (housekeeping).
    pub fn shrink(&self) {
        self.auth.retain_recent();
        self.api.retain_recent();
        self.auth.shrink_to_fit();
        self.api.shrink_to_fit();
    }
}

/// Shared state for all handlers. Cheap to clone.
#[derive(Debug, Clone)]
pub struct AppState {
    pub store: Store,
    pub config: Arc<Config>,
    pub secrets: SecretBox,
    pub limits: Arc<Limits>,
    pub cf_access: Option<Arc<CfAccess>>,
    /// Transcript indexer; `None` when no Claude config folder is configured.
    pub indexer: Option<Arc<Indexer>>,
    /// Running `claude` processes.
    pub live: Arc<SessionManager>,
    /// Wakes the background task runner.
    pub tasks: Arc<crate::tasks::TaskQueue>,
    /// Web Push notifications (inert until `push::start`).
    pub push: Arc<crate::push::Push>,
    /// Open web terminals.
    pub terminals: Arc<crate::terminal::TerminalManager>,
}

impl AppState {
    pub fn new(store: Store, config: Config, secrets: SecretBox, limits: LimitConfig) -> Self {
        let cf_access = config
            .cf_access
            .as_ref()
            .map(|c| Arc::new(CfAccess::new(&c.team_domain, &c.aud)));
        let indexer = config
            .claude_config_dir
            .as_deref()
            .map(|dir| Arc::new(Indexer::new(dir, store.clone())));
        let push = Arc::new(crate::push::Push::new(&config));
        let live = Arc::new(
            SessionManager::new(
                ManagerConfig {
                    program: config.claude_bin.clone(),
                    idle_timeout: std::time::Duration::from_secs(
                        config.claude_idle_minutes.unsigned_abs() * 60,
                    ),
                    max_live: usize::try_from(config.max_live_sessions).unwrap_or(8),
                    ..ManagerConfig::default()
                },
                indexer.clone(),
            )
            .with_cost_hook({
                let store = store.clone();
                Arc::new(move |session_id, usd| {
                    let (store, sid) = (store.clone(), session_id.to_owned());
                    tokio::spawn(async move {
                        if let Err(e) = store.add_session_cost(&sid, usd).await {
                            tracing::warn!(error = %e, "could not record session cost");
                        }
                    });
                })
            })
            .with_notice_hook(push.hook())
            .with_echo_hook({
                let store = store.clone();
                Arc::new(move |prompt_id, uuid| {
                    let store = store.clone();
                    tokio::spawn(async move {
                        if let Err(e) = store.link_prompt(prompt_id, &uuid).await {
                            tracing::warn!(error = %e, "could not link prompt to transcript");
                        }
                    });
                })
            }),
        );
        let terminals = Arc::new(crate::terminal::TerminalManager::new(
            crate::terminal::TerminalConfig {
                max_total: usize::try_from(config.max_terminals).unwrap_or(8),
                detached_timeout: (config.terminal_idle_minutes > 0).then(|| {
                    std::time::Duration::from_secs(config.terminal_idle_minutes.unsigned_abs() * 60)
                }),
                ..crate::terminal::TerminalConfig::default()
            },
        ));
        Self {
            live,
            push,
            terminals,
            tasks: Arc::default(),
            indexer,
            store,
            config: Arc::new(config),
            secrets,
            limits: Arc::new(Limits::new(limits)),
            cf_access,
        }
    }

    /// Record an audit event. Failures are logged, never surfaced: the action
    /// itself already happened.
    pub async fn audit(
        &self,
        user_id: Option<i64>,
        ip: Option<&str>,
        action: &str,
        target: Option<&str>,
        payload: Option<serde_json::Value>,
    ) {
        let entry = NewAudit {
            user_id,
            ip,
            action,
            target,
            payload,
        };
        if let Err(e) = self.store.audit(&entry).await {
            tracing::error!(error = %e, action, "could not write audit log");
        }
        tracing::info!(target: "audit", action, user_id, ip, target, "audit");
    }

    /// Whether this user must have 2FA (DESIGN §3.3/§3.4, decision D17):
    /// everyone in `public` mode; admins in `private` mode; otherwise when the
    /// global setting or one of the user's workspaces requires it.
    pub async fn two_factor_required(&self, user: &User) -> ApiResult<bool> {
        Ok(match self.config.access_mode {
            AccessMode::Public => true,
            AccessMode::Private if user.is_admin => true,
            _ => {
                self.store
                    .setting::<bool>(settings::REQUIRE_2FA)
                    .await?
                    .unwrap_or(false)
                    || self.store.workspace_requires_2fa(user.id).await?
            }
        })
    }
}
