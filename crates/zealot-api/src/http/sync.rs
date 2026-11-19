//! Sync v2 between a replica and its hub (Z-E17-005): ID leases so far.

use axum::{
    Extension, Json, Router,
    extract::State,
    middleware,
    routing::{get, post},
};
use serde_json::{Value, json};
use zealot_app::{app::AppState, services::sync::SyncError};
use zealot_domain::auth::Actor;

use crate::http::{
    common::HttpError,
    middleware::{auth_middleware, csrf_middleware},
};

pub fn routes(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/lease", post(issue_lease))
        .route("/counter", get(id_counter))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            csrf_middleware,
        ))
        .route_layer(middleware::map_request_with_state(
            state.clone(),
            auth_middleware,
        ))
        .with_state(state)
}

fn require_account(actor: &Actor) -> Result<zealot_domain::account::Account, HttpError> {
    if !actor.is_authenticated() {
        return Err(HttpError::Unauthorized);
    }
    actor.account.clone().ok_or(HttpError::Unauthorized)
}

fn sync_err(err: SyncError) -> HttpError {
    match err {
        SyncError::NoDevice => HttpError::UserError {
            err: err.to_string(),
        },
        SyncError::NotHub => HttpError::Conflict {
            message: err.to_string(),
        },
        SyncError::Repo(err) => {
            tracing::error!("sync error: {err}");
            HttpError::Internal
        }
    }
}

/// A block of IDs for the calling key's device: `start_id` up to, not
/// including, `end_id`.
async fn issue_lease(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<Value>, HttpError> {
    let account = require_account(&actor)?;
    let lease = state
        .services
        .sync
        .issue_lease(&account, actor.device.as_deref())
        .map_err(sync_err)?;
    Ok(Json(json!({
        "lease_id": lease.lease_id,
        "start_id": lease.start_id,
        "end_id": lease.end_id,
        "device": lease.device,
    })))
}

/// Where this server's IDs come from: its role and how many are left.
async fn id_counter(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<Value>, HttpError> {
    require_account(&actor)?;
    let counter = state.services.sync.id_counter().map_err(sync_err)?;
    Ok(Json(json!({
        "role": counter.role.as_str(),
        "next_id": counter.next_id,
        "end_id": counter.end_id,
        "remaining": counter.remaining(),
    })))
}
