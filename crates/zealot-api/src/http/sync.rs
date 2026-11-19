//! Sync v2 between a replica and its hub: ID leases (Z-E17-005), push,
//! pull, sync now and conflicts (Z-E17-006).

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Query, State},
    middleware,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use zealot_app::{
    app::AppState,
    services::sync::{HubError, PULL_PAGE, SyncError},
    sync::{PullPage, PushRequest, PushResponse},
};
use zealot_domain::auth::Actor;

use crate::hub_client::HttpHub;

use crate::http::{
    common::HttpError,
    middleware::{auth_middleware, csrf_middleware},
};

pub fn routes(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/lease", post(issue_lease))
        .route("/counter", get(id_counter))
        .route(
            "/push",
            post(push).layer(DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route("/pull", get(pull))
        .route("/run", post(run))
        .route("/conflicts", get(conflicts))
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
        SyncError::NotHub | SyncError::NotReplica => HttpError::Conflict {
            message: err.to_string(),
        },
        SyncError::NotMember(_) => HttpError::Forbidden {
            message: err.to_string(),
        },
        SyncError::Wire(_) => HttpError::UserError {
            err: err.to_string(),
        },
        SyncError::Hub(HubError::Unreachable(_) | HubError::Refused(_) | HubError::NoKey(_)) => {
            HttpError::Conflict {
                message: err.to_string(),
            }
        }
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

/// On the hub: take a replica's change sets, pushed under their author's
/// key. Each comes back accepted (field by field), rejected or refused.
async fn push(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Json(body): Json<PushRequest>,
) -> Result<Json<PushResponse>, HttpError> {
    let account = require_account(&actor)?;
    let results = state
        .services
        .sync
        .push(&account, actor.device.as_deref(), body.change_sets)
        .map_err(sync_err)?;
    Ok(Json(PushResponse { results }))
}

#[derive(Deserialize)]
struct PullParams {
    scope: i64,
    #[serde(default)]
    after: i64,
    limit: Option<i64>,
}

/// On the hub: accepted revisions of a scope after a sequence number.
async fn pull(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Query(params): Query<PullParams>,
) -> Result<Json<PullPage>, HttpError> {
    let account = require_account(&actor)?;
    let page = state
        .services
        .sync
        .pull(
            &account,
            params.scope,
            params.after,
            params.limit.unwrap_or(PULL_PAGE),
        )
        .map_err(sync_err)?;
    Ok(Json(page))
}

/// On a replica: push what's pending, then pull, against the hub in
/// `ZEALOT_HUB_URL` with the keys in `ZEALOT_HUB_KEYS`.
async fn run(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<Value>, HttpError> {
    require_account(&actor)?;
    let hub = HttpHub::from_env().map_err(|err| HttpError::Conflict { message: err })?;
    let report = state.services.sync.sync_now(&hub).map_err(sync_err)?;
    Ok(Json(
        serde_json::to_value(report).map_err(|_| HttpError::Internal)?,
    ))
}

#[derive(Deserialize)]
struct ConflictParams {
    limit: Option<i64>,
}

/// Lost and rejected edits in the caller's scopes, newest first.
async fn conflicts(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Query(params): Query<ConflictParams>,
) -> Result<Json<Value>, HttpError> {
    let account = require_account(&actor)?;
    let entries = state
        .services
        .sync
        .conflicts(&account, params.limit.unwrap_or(200))
        .map_err(sync_err)?;
    Ok(Json(json!({ "entries": entries })))
}
