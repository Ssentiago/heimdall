mod assets;
mod routes;

use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

/// Binds the HTTP subsystem to its port and serves until the token is
/// cancelled, draining in-flight requests first.
pub async fn run(port: u16, token: CancellationToken) -> std::io::Result<()> {
    let addr = format!("0.0.0.0:{port}");
    let listener = TcpListener::bind(&addr).await?;
    tracing::info!("http listening on {addr}");

    axum::serve(listener, routes::router())
        .with_graceful_shutdown(token.cancelled_owned())
        .await
}
