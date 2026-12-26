mod config;

use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::config::Config;

/// Composition root: every subsystem of heimdall runs here in one process.
/// A subsystem that exits stops the whole process, so a supervisor such as
/// systemd or Docker can restart it as one unit.
#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();

    let config = Config::from_env();
    let token = CancellationToken::new();

    let mut tasks = JoinSet::new();
    tasks.spawn(heimdall_server::run(config.port, token.clone()));

    let failed = tokio::select! {
        _ = shutdown_signal() => {
            tracing::info!("shutdown signal received");
            false
        }
        Some(res) = tasks.join_next() => {
            tracing::error!(?res, "subsystem task exited");
            true
        }
    };

    token.cancel();
    while tasks.join_next().await.is_some() {}
    tracing::info!("all subsystems stopped");

    if failed {
        std::process::exit(1);
    }
}

/// Resolves on SIGTERM (systemd, docker stop) and on Ctrl+C.
async fn shutdown_signal() {
    let ctrl_c = tokio::signal::ctrl_c();

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
