//! Command line: `codeport-daemon [serve]` and admin recovery commands, e.g.
//! `docker compose exec daemon codeport admin reset-password alice`.

use clap::{Parser, Subcommand};
use codeport_auth::{password, token};
use codeport_store::{NewAudit, NewUser, Store, users::valid_username};
use std::io::BufRead;

#[derive(Debug, Parser)]
#[command(name = "codeport", version, about = "Codeport daemon and admin tools")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the HTTP daemon (default).
    Serve,
    /// Write a database backup now (works while the daemon runs). Without
    /// --to it goes to `<data dir>/backups` and old backups are pruned.
    Backup {
        /// Write the backup to this file instead (it must not exist).
        #[arg(long)]
        to: Option<std::path::PathBuf>,
    },
    /// Manage accounts directly in the database (works while the daemon runs).
    Admin {
        #[command(subcommand)]
        command: AdminCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum AdminCommand {
    /// Create an account (admin by default). Prints a temporary password
    /// unless --password-stdin is given.
    Create {
        username: String,
        #[arg(long, default_value = "")]
        display_name: String,
        /// Create a regular user instead of an admin.
        #[arg(long)]
        user: bool,
        /// Read the password from the first line of stdin.
        #[arg(long)]
        password_stdin: bool,
    },
    /// Set a new temporary password and sign the user out everywhere.
    ResetPassword { username: String },
    /// Turn off 2FA so the user can set it up again.
    Reset2fa { username: String },
    /// Clear a lockout after failed sign-ins.
    Unlock { username: String },
    /// Re-enable a disabled account.
    Enable { username: String },
    /// List accounts.
    List,
}

async fn find(store: &Store, username: &str) -> Result<codeport_store::User, String> {
    store
        .user_by_username(username.trim())
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no user named {username:?}"))
}

async fn audit(store: &Store, action: &str, target: &str) {
    let _ = store
        .audit(&NewAudit {
            action,
            target: Some(target),
            ip: Some("cli"),
            ..Default::default()
        })
        .await;
}

/// Run an admin command; returns the text to print.
pub async fn run_admin(store: &Store, cmd: AdminCommand) -> Result<String, String> {
    let e = |e: codeport_store::StoreError| e.to_string();
    match cmd {
        AdminCommand::Create {
            username,
            display_name,
            user,
            password_stdin,
        } => {
            let username = username.trim().to_lowercase();
            if !valid_username(&username) {
                return Err("username: 2–32 characters of a–z, 0–9, '.', '_' or '-'".into());
            }
            let (pw, temporary) = if password_stdin {
                let mut line = String::new();
                std::io::stdin()
                    .lock()
                    .read_line(&mut line)
                    .map_err(|e| e.to_string())?;
                let pw = line.trim_end_matches(['\r', '\n']).to_owned();
                password::check_policy(&pw, &username).map_err(|e| e.to_string())?;
                (pw, false)
            } else {
                (token::temporary_password(), true)
            };
            let hash = password::hash(&pw);
            store
                .create_user(&NewUser {
                    username: &username,
                    display_name: display_name.trim(),
                    password_hash: &hash,
                    is_admin: !user,
                    must_change_password: temporary,
                })
                .await
                .map_err(|err| match err {
                    codeport_store::StoreError::Conflict(_) => {
                        format!("user {username:?} already exists")
                    }
                    other => other.to_string(),
                })?;
            audit(store, "cli.user.create", &username).await;
            let kind = if user { "user" } else { "admin" };
            Ok(if temporary {
                format!(
                    "Created {kind} {username}.\nTemporary password (must be changed at first sign-in): {pw}"
                )
            } else {
                format!("Created {kind} {username}.")
            })
        }
        AdminCommand::ResetPassword { username } => {
            let u = find(store, &username).await?;
            let pw = token::temporary_password();
            store
                .set_password(u.id, &password::hash(&pw), true)
                .await
                .map_err(e)?;
            store.revoke_user_sessions(u.id, None).await.map_err(e)?;
            audit(store, "cli.user.reset_password", &u.username).await;
            Ok(format!(
                "Password of {} reset; all sessions signed out.\nTemporary password (must be changed at first sign-in): {pw}",
                u.username
            ))
        }
        AdminCommand::Reset2fa { username } => {
            let u = find(store, &username).await?;
            store.disable_totp(u.id).await.map_err(e)?;
            store.revoke_user_sessions(u.id, None).await.map_err(e)?;
            audit(store, "cli.user.reset_2fa", &u.username).await;
            Ok(format!(
                "2FA of {} turned off; all sessions signed out.",
                u.username
            ))
        }
        AdminCommand::Unlock { username } => {
            let u = find(store, &username).await?;
            store.unlock_user(u.id).await.map_err(e)?;
            audit(store, "cli.user.unlock", &u.username).await;
            Ok(format!("{} unlocked.", u.username))
        }
        AdminCommand::Enable { username } => {
            let u = find(store, &username).await?;
            store.set_disabled(u.id, false).await.map_err(e)?;
            audit(store, "cli.user.enable", &u.username).await;
            Ok(format!("{} enabled.", u.username))
        }
        AdminCommand::List => {
            let now = codeport_store::now();
            let rows: Vec<String> = store
                .list_users()
                .await
                .map_err(e)?
                .iter()
                .map(|u| {
                    let mut flags = vec![if u.is_admin { "admin" } else { "user" }];
                    if u.totp_enabled {
                        flags.push("2fa");
                    }
                    if u.is_disabled() {
                        flags.push("disabled");
                    }
                    if u.is_locked(now) {
                        flags.push("locked");
                    }
                    if u.must_change_password {
                        flags.push("must-change-password");
                    }
                    format!("{:<32} {}", u.username, flags.join(", "))
                })
                .collect();
            Ok(if rows.is_empty() {
                "No users.".into()
            } else {
                rows.join("\n")
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn create_reset_unlock_list() {
        let store = Store::open_in_memory().await.unwrap();
        let out = run_admin(
            &store,
            AdminCommand::Create {
                username: "Alice".into(),
                display_name: "A".into(),
                user: false,
                password_stdin: false,
            },
        )
        .await
        .unwrap();
        assert!(out.contains("Created admin alice"));
        let u = store.user_by_username("alice").await.unwrap().unwrap();
        assert!(u.is_admin && u.must_change_password);

        assert!(
            run_admin(
                &store,
                AdminCommand::Create {
                    username: "alice".into(),
                    display_name: String::new(),
                    user: true,
                    password_stdin: false
                }
            )
            .await
            .is_err()
        );
        assert!(
            run_admin(
                &store,
                AdminCommand::Create {
                    username: "-bad".into(),
                    display_name: String::new(),
                    user: true,
                    password_stdin: false
                }
            )
            .await
            .is_err()
        );

        store.record_login_failure(u.id, 1, 60, 60).await.unwrap();
        run_admin(
            &store,
            AdminCommand::Unlock {
                username: "alice".into(),
            },
        )
        .await
        .unwrap();
        assert!(
            !store
                .user_by_id(u.id)
                .await
                .unwrap()
                .unwrap()
                .is_locked(codeport_store::now())
        );

        let out = run_admin(
            &store,
            AdminCommand::ResetPassword {
                username: "alice".into(),
            },
        )
        .await
        .unwrap();
        let pw = out.rsplit(": ").next().unwrap();
        let u = store.user_by_id(u.id).await.unwrap().unwrap();
        assert!(password::verify(pw, &u.password_hash));

        assert!(
            run_admin(&store, AdminCommand::List)
                .await
                .unwrap()
                .contains("alice")
        );
        assert!(
            run_admin(
                &store,
                AdminCommand::Reset2fa {
                    username: "nobody".into()
                }
            )
            .await
            .is_err()
        );
    }
}
