use clap::Parser;
use codeport_daemon::{
    AppState, LimitConfig,
    bootstrap::{self, Bootstrap},
    cli::{Cli, Command},
    config::{Config, LogFormat},
};
use codeport_store::Store;
use std::net::SocketAddr;
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let config = Config::from_env()?;
    match cli.command {
        None | Some(Command::Serve) => serve(config).await,
        Some(Command::Backup { to }) => {
            init_tracing(LogFormat::Pretty, "warn");
            let store = Store::open(&config.data_dir).await?;
            let result = match to {
                Some(path) => store
                    .backup_to(&path)
                    .await
                    .map(|()| path)
                    .map_err(|e| e.to_string()),
                None => {
                    let keep = usize::try_from(config.backup_keep).unwrap_or(7);
                    codeport_daemon::backup::create(&store, &config.data_dir, keep).await
                }
            };
            store.close().await;
            match result {
                Ok(path) => {
                    println!("{}", path.display());
                    Ok(())
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(1);
                }
            }
        }
        Some(Command::Admin { command }) => {
            init_tracing(LogFormat::Pretty, "warn");
            let store = Store::open(&config.data_dir).await?;
            let result = codeport_daemon::cli::run_admin(&store, command).await;
            store.close().await;
            match result {
                Ok(out) => {
                    println!("{out}");
                    Ok(())
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(1);
                }
            }
        }
    }
}

async fn serve(config: Config) -> Result<(), Box<dyn std::error::Error>> {
    init_tracing(config.log_format, "info,tower_http=info");
    tracing::info!(config = ?config, "starting");

    let store = Store::open(&config.data_dir).await?;
    tracing::info!(dir = %config.data_dir.display(), "database ready");
    let secrets = bootstrap::load_secrets(&config)?;

    match bootstrap::bootstrap_admin(&store, &config).await? {
        Bootstrap::Skipped => {}
        Bootstrap::FromEnv { username } => tracing::warn!(
            username,
            "created the first admin from CODEPORT_ADMIN_*; remove CODEPORT_ADMIN_PASSWORD from the environment"
        ),
        Bootstrap::Generated { username, password } => tracing::warn!(
            username,
            password,
            "created the first admin with a temporary password; sign in and change it now (it is only shown once)"
        ),
    }

    let state = AppState::new(
        store.clone(),
        config.clone(),
        secrets,
        LimitConfig::default(),
    );
    if let Err(e) = codeport_daemon::push::start(&state).await {
        tracing::error!(error = %e, "push notifications are unavailable");
    }
    codeport_daemon::spawn_housekeeping(state.clone());
    codeport_daemon::backup::spawn(
        store.clone(),
        config.data_dir.clone(),
        config.backup_interval_hours.unsigned_abs(),
        usize::try_from(config.backup_keep).unwrap_or(7),
    );
    state.live.clone().spawn_reaper();
    codeport_daemon::tasks::spawn(state.clone());
    codeport_daemon::automation::spawn(state.clone());
    codeport_daemon::routes::terminal::spawn(state.clone());
    if let Some(indexer) = state.indexer.clone() {
        let every = std::time::Duration::from_secs(config.index_interval_secs.unsigned_abs());
        indexer.spawn(every);
    } else {
        tracing::warn!("no CLAUDE_CONFIG_DIR or HOME: session history is not indexed");
    }

    let listener = TcpListener::bind(config.bind).await?;
    tracing::info!(addr = %listener.local_addr()?, version = env!("CARGO_PKG_VERSION"), mode = config.access_mode.as_str(), "codeport daemon listening");

    let state_for_shutdown = state.clone();
    axum::serve(
        listener,
        codeport_daemon::app(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;

    state_for_shutdown.live.stop_all();
    state_for_shutdown.terminals.stop_all();
    store.close().await;
    tracing::info!("codeport daemon stopped");
    Ok(())
}

fn init_tracing(format: LogFormat, default: &str) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default));
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr);
    match format {
        LogFormat::Json => builder.json().init(),
        LogFormat::Pretty => builder.init(),
    }
}

/// Resolve on Ctrl-C or SIGTERM (sent by `docker stop`).
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    tracing::info!("shutdown signal received");
}
