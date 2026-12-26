mod assets;
mod config;
mod routes;

use tokio::net::TcpListener;

#[tokio::main]
async fn main() {
    let config = config::Config::from_env();
    let addr = format!("0.0.0.0:{}", config.port);

    let listener = TcpListener::bind(&addr)
        .await
        .unwrap_or_else(|err| panic!("failed to bind {addr}: {err}"));

    println!("heimdall server listening on http://{addr}");

    axum::serve(listener, routes::router())
        .await
        .expect("server error");
}
