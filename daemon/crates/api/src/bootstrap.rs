//! First start: secret key and the first admin account.

use crate::config::Config;
use codeport_auth::{password, secretbox::SecretBox, token};
use codeport_store::{NewAudit, NewUser, Store, users::valid_username};

/// The key for secrets at rest: `CODEPORT_SECRET_KEY`, else `secret.key` in
/// the data directory (created on first start).
pub fn load_secrets(config: &Config) -> Result<SecretBox, String> {
    match &config.secret_key {
        Some(k) => SecretBox::from_base64(k).map_err(|e| format!("CODEPORT_SECRET_KEY: {e}")),
        None => SecretBox::load_or_create(&config.data_dir.join("secret.key"))
            .map_err(|e| e.to_string()),
    }
}

/// Outcome of [`bootstrap_admin`].
#[derive(Debug, PartialEq, Eq)]
pub enum Bootstrap {
    /// Users exist already; nothing done.
    Skipped,
    /// Created from `CODEPORT_ADMIN_USERNAME` / `CODEPORT_ADMIN_PASSWORD`.
    FromEnv { username: String },
    /// Created with a generated password that must be changed at first sign-in.
    Generated { username: String, password: String },
}

/// Create the first admin when the database has no users.
pub async fn bootstrap_admin(store: &Store, config: &Config) -> Result<Bootstrap, String> {
    if store.count_users().await.map_err(|e| e.to_string())? > 0 {
        if config.admin_password.is_some() {
            tracing::info!(
                "CODEPORT_ADMIN_PASSWORD is ignored because users exist; remove it from the environment"
            );
        }
        return Ok(Bootstrap::Skipped);
    }
    let username = config
        .admin_username
        .as_deref()
        .unwrap_or("admin")
        .trim()
        .to_lowercase();
    if !valid_username(&username) {
        return Err(format!(
            "CODEPORT_ADMIN_USERNAME {username:?} is not a valid username"
        ));
    }
    let (pw, generated) = match &config.admin_password {
        Some(p) => {
            password::check_policy(p, &username)
                .map_err(|e| format!("CODEPORT_ADMIN_PASSWORD: {e}"))?;
            (p.clone(), false)
        }
        None => (token::temporary_password(), true),
    };
    let to_hash = pw.clone();
    let hash = tokio::task::spawn_blocking(move || password::hash(&to_hash))
        .await
        .map_err(|e| e.to_string())?;
    let user = store
        .create_user(&NewUser {
            username: &username,
            display_name: "Administrator",
            password_hash: &hash,
            is_admin: true,
            must_change_password: generated,
        })
        .await
        .map_err(|e| e.to_string())?;
    let _ = store
        .audit(&NewAudit {
            user_id: Some(user.id),
            action: "admin.bootstrap",
            target: Some(&username),
            payload: Some(serde_json::json!({"generated_password": generated})),
            ..Default::default()
        })
        .await;
    Ok(if generated {
        Bootstrap::Generated {
            username,
            password: pw,
        }
    } else {
        Bootstrap::FromEnv { username }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(vars: &[(&str, &str)]) -> Config {
        let map: std::collections::HashMap<_, _> = vars.iter().copied().collect();
        Config::from_lookup(|k| map.get(k).map(|v| (*v).to_owned())).unwrap()
    }

    #[tokio::test]
    async fn generates_admin_once() {
        let store = Store::open_in_memory().await.unwrap();
        let b = bootstrap_admin(&store, &config(&[])).await.unwrap();
        let Bootstrap::Generated { username, password } = b else {
            panic!("{b:?}")
        };
        assert_eq!(username, "admin");
        let u = store.user_by_username("admin").await.unwrap().unwrap();
        assert!(u.is_admin && u.must_change_password);
        assert!(codeport_auth::password::verify(&password, &u.password_hash));
        assert_eq!(
            bootstrap_admin(&store, &config(&[])).await.unwrap(),
            Bootstrap::Skipped
        );
    }

    #[tokio::test]
    async fn from_env_and_policy() {
        let store = Store::open_in_memory().await.unwrap();
        let weak = config(&[
            ("CODEPORT_ADMIN_USERNAME", "root-user"),
            ("CODEPORT_ADMIN_PASSWORD", "short"),
        ]);
        assert!(bootstrap_admin(&store, &weak).await.is_err());
        let ok = config(&[
            ("CODEPORT_ADMIN_USERNAME", "Ops"),
            ("CODEPORT_ADMIN_PASSWORD", "river stone lantern 9"),
        ]);
        assert_eq!(
            bootstrap_admin(&store, &ok).await.unwrap(),
            Bootstrap::FromEnv {
                username: "ops".into()
            }
        );
        let u = store.user_by_username("ops").await.unwrap().unwrap();
        assert!(!u.must_change_password);
    }
}
