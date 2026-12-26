mod config;

use tokio::net::TcpListener;

use crate::config::Config;

/// Composition root: every subsystem of heimdall runs here in one process.
#[tokio::main]
async fn main() {
    let config = Config::from_env();
    let addr = format!("0.0.0.0:{}", config.port);

    let listener = TcpListener::bind(&addr)
        .await
        .unwrap_or_else(|err| panic!("failed to bind {addr}: {err}"));

    println!("heimdall listening on http://{addr}");

    heimdall_server::serve(listener).await.expect("server error");
}