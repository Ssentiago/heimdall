use axum::{routing::get, Json, Router};
use serde::Serialize;

use crate::assets::static_asset;

#[derive(Serialize)]
struct Health {
    status: &'static str,
}

async fn health() -> Json<Health> {
    Json(Health { status: "ok" })
}

pub fn router() -> Router {
    Router::new()
        .route("/api/health", get(health))
        .fallback(static_asset)
}
