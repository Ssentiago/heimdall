mod assets;
mod routes;

use tokio::net::TcpListener;

/// Runs the HTTP subsystem until the listener stops. The binary crate owns
/// the process: it binds the socket and starts every subsystem.
pub async fn serve(listener: TcpListener) -> std::io::Result<()> {
    axum::serve(listener, routes::router()).await
}
