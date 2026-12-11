//! Daemon configuration, read from environment variables.
//! Every variable is documented in `.env.example`.

use std::{env, fmt, net::SocketAddr, path::PathBuf};

/// Log output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    /// Human-readable, for development.
    Pretty,
    /// One JSON object per line, for production.
    Json,
}

/// How the instance is exposed (DESIGN §3.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessMode {
    /// Localhost or a trusted LAN. Plain HTTP; 2FA optional.
    Local,
    /// Behind a VPN (Tailscale, WireGuard). 2FA required for admins.
    Private,
    /// On the internet behind Cloudflare. HTTPS, secure cookies, 2FA for everyone.
    Public,
}

impl AccessMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Private => "private",
            Self::Public => "public",
        }
    }
}

/// Which proxy header carries the real client IP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustProxy {
    /// Use no header: the peer address (the web container) is the client.
    None,
    /// `CF-Connecting-IP`, set by Cloudflare. Only safe when all traffic comes through it.
    Cloudflare,
    /// The first entry of `X-Forwarded-For`, for another reverse proxy you control.
    XForwardedFor,
}

/// Cloudflare Access verification (optional).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CfAccessConfig {
    pub team_domain: String,
    pub aud: String,
}

/// Runtime configuration for the daemon.
#[derive(Clone)]
pub struct Config {
    /// Address to listen on (`CODEPORT_BIND`). The daemon is only reachable on the
    /// internal Docker network; it is never published on a host port.
    pub bind: SocketAddr,
    /// Log format (`CODEPORT_LOG_FORMAT`: `pretty` or `json`).
    pub log_format: LogFormat,
    /// Directory holding the SQLite database (`CODEPORT_DATA_DIR`).
    pub data_dir: PathBuf,
    /// `ACCESS_MODE`: local | private | public.
    pub access_mode: AccessMode,
    /// `PUBLIC_URL` origin, e.g. `https://codeport.example.com` (no trailing slash).
    pub public_origin: Option<String>,
    /// `TRUST_PROXY`: none | cloudflare | xff. Default: cloudflare in public mode, else none.
    pub trust_proxy: TrustProxy,
    /// Idle timeout of a login session (`CODEPORT_SESSION_IDLE_MINUTES`, default 720 = 12 h).
    pub session_idle_secs: i64,
    /// Absolute lifetime of a login session (`CODEPORT_SESSION_MAX_DAYS`, default 14).
    pub session_max_secs: i64,
    /// `CODEPORT_SECRET_KEY`: base64 32-byte key for secrets at rest. Default: a key
    /// file `secret.key` created in the data directory.
    pub secret_key: Option<String>,
    /// First admin, created on first start when there are no users
    /// (`CODEPORT_ADMIN_USERNAME`, `CODEPORT_ADMIN_PASSWORD`).
    pub admin_username: Option<String>,
    pub admin_password: Option<String>,
    /// `CF_ACCESS_TEAM_DOMAIN` + `CF_ACCESS_AUD`.
    pub cf_access: Option<CfAccessConfig>,
    /// Folder holding Claude's config and transcripts (`CLAUDE_CONFIG_DIR`, default
    /// `$HOME/.claude`); never allowed as (or inside) a project root.
    pub claude_config_dir: Option<PathBuf>,
    /// How often the transcript indexer rescans (`CODEPORT_INDEX_INTERVAL_SECS`, default 3).
    pub index_interval_secs: i64,
    /// The Claude Code CLI (`CODEPORT_CLAUDE_BIN`, default `claude` on PATH).
    pub claude_bin: PathBuf,
    /// Most `claude` processes at once (`CODEPORT_MAX_LIVE_SESSIONS`, default 8).
    pub max_live_sessions: i64,
    /// Stop an idle `claude` process after this long (`CODEPORT_CLAUDE_IDLE_MINUTES`, default 15).
    pub claude_idle_minutes: i64,
    /// Hours between database backups (`CODEPORT_BACKUP_INTERVAL_HOURS`, default 24; 0 = off).
    pub backup_interval_hours: i64,
    /// Backups kept in `<data dir>/backups` (`CODEPORT_BACKUP_KEEP`, default 7).
    pub backup_keep: i64,
    /// Web Push notifications (`CODEPORT_PUSH`: `on` or `off`, default on).
    pub push_enabled: bool,
    /// VAPID contact sent to push services (`CODEPORT_PUSH_SUBJECT`, a `mailto:`
    /// or `https:` URL). Default: `PUBLIC_URL` when it is HTTPS.
    pub push_subject: String,
    /// Extra push service hosts to allow (`CODEPORT_PUSH_HOSTS`, comma-separated).
    pub push_hosts: Vec<String>,
    /// Push a finished reply only if the turn took at least this long
    /// (`CODEPORT_PUSH_REPLY_AFTER_SECS`, default 60; 0 = every reply).
    pub push_reply_after_secs: i64,
    /// Push a permission prompt still unanswered after this long
    /// (`CODEPORT_PUSH_PERMISSION_AFTER_SECS`, default 20; 0 = at once).
    pub push_permission_after_secs: i64,
    /// Who may open web terminals (`CODEPORT_TERMINAL`: `off`, `admins`
    /// (default) or `editors`).
    pub terminal: crate::terminal::Policy,
    /// Most terminals open at once (`CODEPORT_MAX_TERMINALS`, default 8).
    pub max_terminals: i64,
    /// End a terminal nobody has open for this long
    /// (`CODEPORT_TERMINAL_IDLE_MINUTES`, default 60; 0 = never).
    pub terminal_idle_minutes: i64,
    /// The shell a terminal runs (`CODEPORT_TERMINAL_SHELL`, default `/bin/bash`).
    pub terminal_shell: PathBuf,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("bind", &self.bind)
            .field("data_dir", &self.data_dir)
            .field("access_mode", &self.access_mode)
            .field("public_origin", &self.public_origin)
            .field("trust_proxy", &self.trust_proxy)
            .field("cf_access", &self.cf_access)
            .finish_non_exhaustive() // never print secrets
    }
}

/// A configuration value that could not be parsed.
#[derive(Debug, PartialEq, Eq)]
pub struct ConfigError {
    pub var: &'static str,
    pub value: String,
    pub reason: &'static str,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid {}={:?}: {}", self.var, self.value, self.reason)
    }
}

impl std::error::Error for ConfigError {}

pub const DEFAULT_BIND: &str = "0.0.0.0:8787";
/// Matches the daemon image; compose bind-mounts `CODEPORT_HOME` over its parent.
pub const DEFAULT_DATA_DIR: &str = "/var/lib/codeport/data";

fn err(var: &'static str, value: impl Into<String>, reason: &'static str) -> ConfigError {
    ConfigError {
        var,
        value: value.into(),
        reason,
    }
}

impl Config {
    /// Load the configuration from the process environment.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|key| env::var(key).ok())
    }

    /// Load the configuration from any key lookup (used by tests).
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        // Empty values count as unset (compose passes `VAR: ${VAR:-}`).
        let get = |k: &str| get(k).filter(|v| !v.trim().is_empty());

        let bind_raw = get("CODEPORT_BIND").unwrap_or_else(|| DEFAULT_BIND.to_owned());
        let bind = bind_raw.parse().map_err(|_| {
            err(
                "CODEPORT_BIND",
                &bind_raw,
                "expected host:port, e.g. 0.0.0.0:8787",
            )
        })?;

        let log_format = match get("CODEPORT_LOG_FORMAT").as_deref() {
            None | Some("pretty") => LogFormat::Pretty,
            Some("json") => LogFormat::Json,
            Some(other) => {
                return Err(err(
                    "CODEPORT_LOG_FORMAT",
                    other,
                    "expected `pretty` or `json`",
                ));
            }
        };

        let data_dir =
            PathBuf::from(get("CODEPORT_DATA_DIR").unwrap_or_else(|| DEFAULT_DATA_DIR.to_owned()));

        let access_mode = match get("ACCESS_MODE").as_deref() {
            None | Some("local") => AccessMode::Local,
            Some("private") => AccessMode::Private,
            Some("public") => AccessMode::Public,
            Some(other) => {
                return Err(err(
                    "ACCESS_MODE",
                    other,
                    "expected `local`, `private` or `public`",
                ));
            }
        };

        let public_origin = get("PUBLIC_URL")
            .map(|raw| {
                parse_origin(&raw).ok_or_else(|| {
                    err(
                        "PUBLIC_URL",
                        &raw,
                        "expected an http(s) URL like https://codeport.example.com",
                    )
                })
            })
            .transpose()?;
        if access_mode == AccessMode::Public {
            match &public_origin {
                Some(o) if o.starts_with("https://") => {}
                _ => {
                    return Err(err(
                        "PUBLIC_URL",
                        public_origin.unwrap_or_default(),
                        "ACCESS_MODE=public requires an https:// PUBLIC_URL",
                    ));
                }
            }
        }

        let trust_proxy = match get("TRUST_PROXY").as_deref() {
            None if access_mode == AccessMode::Public => TrustProxy::Cloudflare,
            None | Some("none") => TrustProxy::None,
            Some("cloudflare") => TrustProxy::Cloudflare,
            Some("xff") => TrustProxy::XForwardedFor,
            Some(other) => {
                return Err(err(
                    "TRUST_PROXY",
                    other,
                    "expected `none`, `cloudflare` or `xff`",
                ));
            }
        };

        let session_idle_secs = positive(
            "CODEPORT_SESSION_IDLE_MINUTES",
            get("CODEPORT_SESSION_IDLE_MINUTES"),
            720,
        )? * 60;
        let session_max_secs = positive(
            "CODEPORT_SESSION_MAX_DAYS",
            get("CODEPORT_SESSION_MAX_DAYS"),
            14,
        )? * 86_400;

        let cf_access = match (get("CF_ACCESS_TEAM_DOMAIN"), get("CF_ACCESS_AUD")) {
            (Some(team_domain), Some(aud)) => Some(CfAccessConfig { team_domain, aud }),
            (None, None) => None,
            (Some(_), None) => {
                return Err(err(
                    "CF_ACCESS_AUD",
                    "",
                    "set both CF_ACCESS_TEAM_DOMAIN and CF_ACCESS_AUD, or neither",
                ));
            }
            (None, Some(_)) => {
                return Err(err(
                    "CF_ACCESS_TEAM_DOMAIN",
                    "",
                    "set both CF_ACCESS_TEAM_DOMAIN and CF_ACCESS_AUD, or neither",
                ));
            }
        };

        let push_subject = match get("CODEPORT_PUSH_SUBJECT") {
            Some(s) if s.starts_with("mailto:") || s.starts_with("https://") => s,
            Some(s) => {
                return Err(err(
                    "CODEPORT_PUSH_SUBJECT",
                    s,
                    "expected a mailto: or https:// URL",
                ));
            }
            None => public_origin
                .clone()
                .filter(|o| o.starts_with("https://"))
                .unwrap_or_else(|| "mailto:codeport@localhost".to_owned()),
        };

        Ok(Self {
            bind,
            log_format,
            data_dir,
            access_mode,
            public_origin,
            trust_proxy,
            session_idle_secs,
            session_max_secs,
            secret_key: get("CODEPORT_SECRET_KEY"),
            admin_username: get("CODEPORT_ADMIN_USERNAME"),
            admin_password: get("CODEPORT_ADMIN_PASSWORD"),
            cf_access,
            claude_config_dir: get("CLAUDE_CONFIG_DIR")
                .map(PathBuf::from)
                .or_else(|| get("HOME").map(|h| PathBuf::from(h).join(".claude"))),
            index_interval_secs: positive(
                "CODEPORT_INDEX_INTERVAL_SECS",
                get("CODEPORT_INDEX_INTERVAL_SECS"),
                3,
            )?,
            claude_bin: get("CODEPORT_CLAUDE_BIN")
                .map_or_else(|| PathBuf::from("claude"), PathBuf::from),
            max_live_sessions: positive(
                "CODEPORT_MAX_LIVE_SESSIONS",
                get("CODEPORT_MAX_LIVE_SESSIONS"),
                8,
            )?,
            claude_idle_minutes: positive(
                "CODEPORT_CLAUDE_IDLE_MINUTES",
                get("CODEPORT_CLAUDE_IDLE_MINUTES"),
                15,
            )?,
            backup_interval_hours: match get("CODEPORT_BACKUP_INTERVAL_HOURS") {
                Some(v) if v.trim() == "0" => 0,
                v => positive("CODEPORT_BACKUP_INTERVAL_HOURS", v, 24)?,
            },
            backup_keep: positive("CODEPORT_BACKUP_KEEP", get("CODEPORT_BACKUP_KEEP"), 7)?,
            push_enabled: match get("CODEPORT_PUSH").as_deref().map(str::trim) {
                None | Some("on" | "true" | "1") => true,
                Some("off" | "false" | "0") => false,
                Some(other) => return Err(err("CODEPORT_PUSH", other, "expected `on` or `off`")),
            },
            push_subject,
            push_hosts: get("CODEPORT_PUSH_HOSTS")
                .map(|v| {
                    v.split(',')
                        .map(|h| h.trim().to_ascii_lowercase())
                        .filter(|h| !h.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
            push_reply_after_secs: zero_or_positive(
                "CODEPORT_PUSH_REPLY_AFTER_SECS",
                get("CODEPORT_PUSH_REPLY_AFTER_SECS"),
                60,
            )?,
            push_permission_after_secs: zero_or_positive(
                "CODEPORT_PUSH_PERMISSION_AFTER_SECS",
                get("CODEPORT_PUSH_PERMISSION_AFTER_SECS"),
                20,
            )?,
            terminal: {
                let raw = get("CODEPORT_TERMINAL");
                crate::terminal::Policy::parse(raw.as_deref()).ok_or_else(|| {
                    err(
                        "CODEPORT_TERMINAL",
                        raw.unwrap_or_default(),
                        "expected `off`, `admins` or `editors`",
                    )
                })?
            },
            max_terminals: positive("CODEPORT_MAX_TERMINALS", get("CODEPORT_MAX_TERMINALS"), 8)?,
            terminal_idle_minutes: zero_or_positive(
                "CODEPORT_TERMINAL_IDLE_MINUTES",
                get("CODEPORT_TERMINAL_IDLE_MINUTES"),
                60,
            )?,
            terminal_shell: get("CODEPORT_TERMINAL_SHELL")
                .map_or_else(|| PathBuf::from("/bin/bash"), PathBuf::from),
        })
    }

    /// Cookies get `Secure` (and the `__Host-` prefix) when served over HTTPS.
    pub fn secure_cookies(&self) -> bool {
        self.access_mode == AccessMode::Public
            || self
                .public_origin
                .as_deref()
                .is_some_and(|o| o.starts_with("https://"))
    }
}

fn zero_or_positive(
    var: &'static str,
    raw: Option<String>,
    default: i64,
) -> Result<i64, ConfigError> {
    match raw {
        Some(v) if v.trim() == "0" => Ok(0),
        v => positive(var, v, default),
    }
}

fn positive(var: &'static str, raw: Option<String>, default: i64) -> Result<i64, ConfigError> {
    match raw {
        None => Ok(default),
        Some(v) => match v.trim().parse::<i64>() {
            Ok(n) if (1..=100_000).contains(&n) => Ok(n),
            _ => Err(err(var, v, "expected a positive whole number")),
        },
    }
}

/// `scheme://host[:port]` from a URL, lowercased, without path or trailing slash.
pub fn parse_origin(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return None;
    }
    match url.origin() {
        o @ url::Origin::Tuple(..) => Some(o.ascii_serialization()),
        url::Origin::Opaque(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn load(vars: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Config::from_lookup(|k| map.get(k).cloned())
    }

    #[test]
    fn backup_settings() {
        let c = load(&[]).unwrap();
        assert_eq!((c.backup_interval_hours, c.backup_keep), (24, 7));
        let c = load(&[
            ("CODEPORT_BACKUP_INTERVAL_HOURS", "0"),
            ("CODEPORT_BACKUP_KEEP", "30"),
        ])
        .unwrap();
        assert_eq!((c.backup_interval_hours, c.backup_keep), (0, 30));
        assert!(load(&[("CODEPORT_BACKUP_INTERVAL_HOURS", "-1")]).is_err());
    }

    #[test]
    fn push_settings() {
        let c = load(&[]).unwrap();
        assert!(c.push_enabled);
        assert_eq!(c.push_subject, "mailto:codeport@localhost");
        assert!(c.push_hosts.is_empty());
        assert_eq!(
            (c.push_reply_after_secs, c.push_permission_after_secs),
            (60, 20)
        );

        let c = load(&[("PUBLIC_URL", "https://code.example.com/")]).unwrap();
        assert_eq!(c.push_subject, "https://code.example.com");

        let c = load(&[
            ("CODEPORT_PUSH", "off"),
            ("CODEPORT_PUSH_SUBJECT", "mailto:ops@example.com"),
            ("CODEPORT_PUSH_HOSTS", " Push.Example.org , ,other.example "),
            ("CODEPORT_PUSH_REPLY_AFTER_SECS", "0"),
            ("CODEPORT_PUSH_PERMISSION_AFTER_SECS", "5"),
        ])
        .unwrap();
        assert!(!c.push_enabled);
        assert_eq!(c.push_subject, "mailto:ops@example.com");
        assert_eq!(c.push_hosts, ["push.example.org", "other.example"]);
        assert_eq!(
            (c.push_reply_after_secs, c.push_permission_after_secs),
            (0, 5)
        );

        assert!(load(&[("CODEPORT_PUSH", "maybe")]).is_err());
        assert!(load(&[("CODEPORT_PUSH_SUBJECT", "ops@example.com")]).is_err());
    }

    #[test]
    fn defaults() {
        let c = load(&[]).unwrap();
        assert_eq!(c.bind, DEFAULT_BIND.parse().unwrap());
        assert_eq!(c.log_format, LogFormat::Pretty);
        assert_eq!(c.data_dir, PathBuf::from(DEFAULT_DATA_DIR));
        assert_eq!(c.access_mode, AccessMode::Local);
        assert_eq!(c.trust_proxy, TrustProxy::None);
        assert_eq!(c.session_idle_secs, 720 * 60);
        assert_eq!(c.session_max_secs, 14 * 86_400);
        assert!(!c.secure_cookies());
        assert!(c.cf_access.is_none());
    }

    #[test]
    fn overrides() {
        let c = load(&[
            ("CODEPORT_BIND", "127.0.0.1:9000"),
            ("CODEPORT_LOG_FORMAT", "json"),
            ("CODEPORT_DATA_DIR", "/tmp/cp"),
            ("ACCESS_MODE", "public"),
            ("PUBLIC_URL", "https://Codeport.Example.com/some/path"),
            ("CODEPORT_SESSION_IDLE_MINUTES", "30"),
            ("CF_ACCESS_TEAM_DOMAIN", "team.cloudflareaccess.com"),
            ("CF_ACCESS_AUD", "abc"),
            ("CODEPORT_ADMIN_PASSWORD", ""),
        ])
        .unwrap();
        assert_eq!(c.bind, "127.0.0.1:9000".parse().unwrap());
        assert_eq!(c.log_format, LogFormat::Json);
        assert_eq!(c.data_dir, PathBuf::from("/tmp/cp"));
        assert_eq!(
            c.public_origin.as_deref(),
            Some("https://codeport.example.com")
        );
        assert_eq!(c.trust_proxy, TrustProxy::Cloudflare);
        assert_eq!(c.session_idle_secs, 1800);
        assert!(c.secure_cookies());
        assert_eq!(c.cf_access.unwrap().aud, "abc");
        assert_eq!(c.admin_password, None, "empty counts as unset");
    }

    #[test]
    fn rejects_bad_values() {
        let var = |vars: &[(&str, &str)]| load(vars).unwrap_err().var;
        assert_eq!(var(&[("CODEPORT_BIND", "nope")]), "CODEPORT_BIND");
        assert_eq!(
            var(&[("CODEPORT_LOG_FORMAT", "xml")]),
            "CODEPORT_LOG_FORMAT"
        );
        assert_eq!(var(&[("ACCESS_MODE", "open")]), "ACCESS_MODE");
        assert_eq!(var(&[("ACCESS_MODE", "public")]), "PUBLIC_URL");
        assert_eq!(
            var(&[
                ("ACCESS_MODE", "public"),
                ("PUBLIC_URL", "http://x.example")
            ]),
            "PUBLIC_URL"
        );
        assert_eq!(var(&[("PUBLIC_URL", "ftp://x")]), "PUBLIC_URL");
        assert_eq!(var(&[("TRUST_PROXY", "all")]), "TRUST_PROXY");
        assert_eq!(
            var(&[("CODEPORT_SESSION_MAX_DAYS", "0")]),
            "CODEPORT_SESSION_MAX_DAYS"
        );
        assert_eq!(var(&[("CF_ACCESS_AUD", "x")]), "CF_ACCESS_TEAM_DOMAIN");
    }

    #[test]
    fn origins() {
        assert_eq!(
            parse_origin("http://localhost:3000/").as_deref(),
            Some("http://localhost:3000")
        );
        assert_eq!(
            parse_origin("https://a.example:443").as_deref(),
            Some("https://a.example")
        );
        assert_eq!(parse_origin("not a url"), None);
    }
}
