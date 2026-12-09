//! Daemon configuration, read from environment variables.

use std::{env, fmt, net::SocketAddr, path::PathBuf};

/// Log output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    /// Human-readable, for development.
    Pretty,
    /// One JSON object per line, for production.
    Json,
}

/// Runtime configuration for the daemon.
#[derive(Debug, Clone)]
pub struct Config {
    /// Address to listen on (`CODEPORT_BIND`). The daemon is only reachable on the
    /// internal Docker network; it is never published on a host port.
    pub bind: SocketAddr,
    /// Log format (`CODEPORT_LOG_FORMAT`: `pretty` or `json`).
    pub log_format: LogFormat,
    /// Directory holding the SQLite database (`CODEPORT_DATA_DIR`).
    pub data_dir: PathBuf,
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

impl Config {
    /// Load the configuration from the process environment.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|key| env::var(key).ok())
    }

    /// Load the configuration from any key lookup (used by tests).
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let bind_raw = get("CODEPORT_BIND").unwrap_or_else(|| DEFAULT_BIND.to_owned());
        let bind = bind_raw.parse().map_err(|_| ConfigError {
            var: "CODEPORT_BIND",
            value: bind_raw.clone(),
            reason: "expected host:port, e.g. 0.0.0.0:8787",
        })?;

        let log_format = match get("CODEPORT_LOG_FORMAT").as_deref() {
            None | Some("pretty") => LogFormat::Pretty,
            Some("json") => LogFormat::Json,
            Some(other) => {
                return Err(ConfigError {
                    var: "CODEPORT_LOG_FORMAT",
                    value: other.to_owned(),
                    reason: "expected `pretty` or `json`",
                });
            }
        };

        let data_dir = match get("CODEPORT_DATA_DIR") {
            None => PathBuf::from(DEFAULT_DATA_DIR),
            Some(v) if v.is_empty() => {
                return Err(ConfigError {
                    var: "CODEPORT_DATA_DIR",
                    value: v,
                    reason: "must not be empty",
                });
            }
            Some(v) => PathBuf::from(v),
        };

        Ok(Self {
            bind,
            log_format,
            data_dir,
        })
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
    fn defaults() {
        let c = load(&[]).unwrap();
        assert_eq!(c.bind, DEFAULT_BIND.parse().unwrap());
        assert_eq!(c.log_format, LogFormat::Pretty);
        assert_eq!(c.data_dir, PathBuf::from(DEFAULT_DATA_DIR));
    }

    #[test]
    fn overrides() {
        let c = load(&[
            ("CODEPORT_BIND", "127.0.0.1:9000"),
            ("CODEPORT_LOG_FORMAT", "json"),
            ("CODEPORT_DATA_DIR", "/tmp/cp"),
        ])
        .unwrap();
        assert_eq!(c.data_dir, PathBuf::from("/tmp/cp"));
        assert_eq!(c.bind, "127.0.0.1:9000".parse().unwrap());
        assert_eq!(c.log_format, LogFormat::Json);
    }

    #[test]
    fn rejects_bad_values() {
        assert_eq!(
            load(&[("CODEPORT_BIND", "nope")]).unwrap_err().var,
            "CODEPORT_BIND"
        );
        assert_eq!(
            load(&[("CODEPORT_LOG_FORMAT", "xml")]).unwrap_err().var,
            "CODEPORT_LOG_FORMAT"
        );
        assert_eq!(
            load(&[("CODEPORT_DATA_DIR", "")]).unwrap_err().var,
            "CODEPORT_DATA_DIR"
        );
    }
}
