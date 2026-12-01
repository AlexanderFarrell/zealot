//! Sync v2 between a replica and its hub: ID leases (Z-E17-005), push,
//! pull, sync now and conflicts (Z-E17-006).

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    middleware,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use zealot_app::{
    app::AppState,
    join::{JoinRequest, JoinResponse},
    services::sync::{HubError, PULL_PAGE, SyncError},
    sync::{ClaimRequest, PullPage, PushRequest, PushResponse, ScopeSnapshot},
};
use zealot_domain::auth::Actor;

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
        .route(
            "/join",
            post(join).layer(DefaultBodyLimit::max(512 * 1024 * 1024)),
        )
        .route("/claim", post(claim))
        .route("/pull", get(pull))
        .route("/run", post(run))
        .route("/status", get(status))
        .route("/pause", post(pause))
        .route("/resume", post(resume))
        .route("/scopes", get(scopes))
        .route("/snapshot", get(snapshot))
        .route("/conflicts", get(conflicts))
        .route("/media-missing", get(media_missing))
        .route(
            "/media/{id}",
            get(media_get)
                .put(media_put)
                .layer(DefaultBodyLimit::max(1024 * 1024 * 1024)),
        )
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
        SyncError::NotHub
        | SyncError::NotReplica
        | SyncError::NoHub
        | SyncError::Paused
        | SyncError::NotEmpty
        | SyncError::Join(_) => HttpError::Conflict {
            message: err.to_string(),
        },
        SyncError::NotMember(_) => HttpError::Forbidden {
            message: err.to_string(),
        },
        SyncError::Wire(_) => HttpError::UserError {
            err: err.to_string(),
        },
        SyncError::Hub(
            HubError::Unreachable(_)
            | HubError::Refused(_)
            | HubError::NoKey(_)
            | HubError::Unauthorized(_),
        ) => HttpError::Conflict {
            message: err.to_string(),
        },
        SyncError::MediaMissing(_) => HttpError::NotFound,
        SyncError::MediaHash(_) => HttpError::UserError {
            err: err.to_string(),
        },
        SyncError::Media(_) | SyncError::Config(_) | SyncError::Repo(_) => {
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

/// On the hub: a standalone install's scope, uploaded as a new scope the
/// caller owns, renumbered into this hub's IDs (Spec R19a).
async fn join(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Json(body): Json<JoinRequest>,
) -> Result<Json<JoinResponse>, HttpError> {
    let account = require_account(&actor)?;
    let sync = state.services.sync.clone();
    let device = actor.device.clone();
    let joined = tokio::task::block_in_place(|| sync.join(&account, device.as_deref(), body))
        .map_err(sync_err)?;
    Ok(Json(joined))
}

/// On a promoted hub: ID ranges the dead hub issued to the calling key's
/// device, taken as issued here (Spec R19).
async fn claim(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Json(body): Json<ClaimRequest>,
) -> Result<Json<Value>, HttpError> {
    let account = require_account(&actor)?;
    let claimed = state
        .services
        .sync
        .claim_ids(&account, actor.device.as_deref(), &body.ranges)
        .map_err(sync_err)?;
    Ok(Json(json!({ "claimed": claimed })))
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

/// On a replica: push what's pending, then pull, with the hub this server
/// was set up with (`zealot-server replica init`).
async fn run(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<Value>, HttpError> {
    require_account(&actor)?;
    let sync = state.services.sync.clone();
    let report = tokio::task::block_in_place(|| sync.sync_configured()).map_err(sync_err)?;
    Ok(Json(
        serde_json::to_value(report).map_err(|_| HttpError::Internal)?,
    ))
}

/// On a replica: stop all hub traffic until resumed (Z-E17-024).
async fn pause(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<Value>, HttpError> {
    set_paused(&state, &actor, true)
}

/// On a replica: sync again, at once.
async fn resume(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<Value>, HttpError> {
    set_paused(&state, &actor, false)
}

fn set_paused(state: &AppState, actor: &Actor, paused: bool) -> Result<Json<Value>, HttpError> {
    require_account(actor)?;
    let sync = state.services.sync.clone();
    tokio::task::block_in_place(|| sync.set_paused(paused)).map_err(sync_err)?;
    Ok(Json(json!({ "paused": paused })))
}

/// On a replica: its hub and how the last sync went.
async fn status(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<Value>, HttpError> {
    require_account(&actor)?;
    let counter = state.services.sync.id_counter().map_err(sync_err)?;
    let mut status =
        serde_json::to_value(state.services.sync.status()).map_err(|_| HttpError::Internal)?;
    status["role"] = json!(counter.role.as_str());
    status["ids_left"] = json!(counter.remaining().map(|r| r + counter.queued));
    status["version"] = json!(super::health::build_version());
    status["requests"] = json!(crate::hub_client::requests::counts());
    Ok(Json(status))
}

/// On the hub: the scopes the caller belongs to.
async fn scopes(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<Value>, HttpError> {
    let account = require_account(&actor)?;
    let scopes = state.services.sync.scopes_for(&account).map_err(sync_err)?;
    Ok(Json(json!({ "scopes": scopes })))
}

#[derive(Deserialize)]
struct SnapshotParams {
    scope: i64,
}

/// On the hub: everything in one scope, for a member's new replica.
async fn snapshot(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Query(params): Query<SnapshotParams>,
) -> Result<Json<ScopeSnapshot>, HttpError> {
    let account = require_account(&actor)?;
    let sync = state.services.sync.clone();
    let snapshot =
        tokio::task::block_in_place(|| sync.snapshot(&account, params.scope)).map_err(sync_err)?;
    Ok(Json(snapshot))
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

/// On the hub: a media file's bytes, by manifest row.
async fn media_get(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<i64>,
) -> Result<Vec<u8>, HttpError> {
    let account = require_account(&actor)?;
    let sync = state.services.sync.clone();
    tokio::task::block_in_place(|| sync.media_bytes(&account, id)).map_err(sync_err)
}

/// On the hub: a replica's bytes for a manifest row, checked by hash.
async fn media_put(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<i64>,
    body: axum::body::Bytes,
) -> Result<axum::http::StatusCode, HttpError> {
    let account = require_account(&actor)?;
    let sync = state.services.sync.clone();
    tokio::task::block_in_place(|| sync.store_media_bytes(&account, id, &body))
        .map_err(sync_err)?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

/// On the hub: manifest rows in the caller's scopes with no bytes here.
async fn media_missing(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<Value>, HttpError> {
    let account = require_account(&actor)?;
    let sync = state.services.sync.clone();
    let ids = tokio::task::block_in_place(|| sync.missing_media(&account)).map_err(sync_err)?;
    Ok(Json(json!({ "media_ids": ids })))
}
