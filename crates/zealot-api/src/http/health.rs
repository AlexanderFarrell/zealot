use std::sync::OnceLock;

use axum::{Json, Router, routing::get};
use serde_json::{Value, json};
use zealot_app::app::AppState;

/// The server's build, set once at start (Z-E17-013 R11).
static BUILD: OnceLock<(String, String)> = OnceLock::new();

/// Record the version (`0.1.0+<commit>`) and commit that `/health/version` reports.
pub fn set_build(version: &str, commit: &str) {
    let _ = BUILD.set((version.to_string(), commit.to_string()));
}

/// The version `/health/version` reports.
pub fn build_version() -> String {
    BUILD
        .get()
        .map(|(v, _)| v.clone())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(health))
        .route("/ready", get(readiness))
        .route("/version", get(version))
}

/// Stays plain `ok`: compose health checks and scripts compare it exactly.
async fn health() -> &'static str {
    "ok"
}

async fn readiness() -> &'static str {
    "ready"
}

async fn version() -> Json<Value> {
    Json(match BUILD.get() {
        Some((version, commit)) => json!({ "version": version, "commit": commit }),
        None => json!({ "version": env!("CARGO_PKG_VERSION"), "commit": null }),
    })
}
