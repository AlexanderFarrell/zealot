mod account;
mod analysis;
mod attribute;
mod auth;
mod comment;
pub mod common;
mod health;
pub use health::set_build;
mod history;
mod item;
mod item_type;
mod media;
mod middleware;
mod planner;
mod repeat;
mod rule;
mod statistic;
mod sync;
mod time_block;
mod view;

use axum::Router;
use axum::http::{HeaderName, HeaderValue, Method};
use tower_http::cors::CorsLayer;
use tower_http::trace::{DefaultMakeSpan, DefaultOnResponse, TraceLayer};
use tracing::Level;
use zealot_app::{app::AppState, config::ZealotConfig};

pub async fn run_http(state: AppState, config: ZealotConfig) -> Result<(), String> {
    let address = config.get_host_port();
    let listener = tokio::net::TcpListener::bind(address.clone())
        .await
        .map_err(|e| format!("Failed to listen at {}: {}", &address, e))?;
    serve(listener, state).await
}

/// Serve on a port already bound: the local daemon binds it itself, after
/// migrations and before it writes `daemon.json` (Z-E17-013 R4).
pub async fn serve(listener: tokio::net::TcpListener, state: AppState) -> Result<(), String> {
    axum::serve(listener, build_router(state))
        .await
        .map_err(|e| format!("Http server failed: {e}"))
}

fn build_router(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin("tauri://localhost".parse::<HeaderValue>().unwrap())
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            HeaderName::from_static("content-type"),
            HeaderName::from_static("x-api-key"),
            HeaderName::from_static("x-csrf-token"),
            HeaderName::from_static("x-zealot-client"),
        ])
        .allow_credentials(true);

    Router::new()
        .nest("/health", health::routes())
        .nest("/account", account::routes(state.clone()))
        .nest("/auth", auth::routes(state.clone()))
        .nest("/comment", comment::routes(state.clone()))
        .nest("/analysis", analysis::routes(state.clone()))
        .nest("/history", history::routes(state.clone()))
        .nest("/sync", sync::routes(state.clone()))
        .nest("/item", item::routes(state.clone()))
        .nest("/item_type", item_type::routes(state.clone()))
        .nest("/attribute", attribute::routes(state.clone()))
        .nest("/media", media::routes(state.clone()))
        .nest("/planner", planner::routes(state.clone()))
        .nest("/repeat", repeat::routes(state.clone()))
        .nest("/rule", rule::routes(state.clone()))
        .nest("/statistic", statistic::routes(state.clone()))
        .nest("/time_block", time_block::routes(state.clone()))
        .nest("/view", view::routes(state.clone()))
        .layer(axum::middleware::from_fn(middleware::request_device_scope))
        .layer(cors)
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(DefaultMakeSpan::new().level(Level::INFO))
                .on_response(DefaultOnResponse::new().level(Level::INFO)),
        )
        .with_state(state)
}
