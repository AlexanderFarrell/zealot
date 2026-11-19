//! Item history, restore, and rollback by user (Z-E17-003).

use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    middleware,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::Value;
use zealot_app::{
    app::AppState,
    services::{history::HistoryError, item::ItemServiceError},
};
use zealot_domain::{auth::Actor, common::id::Id};

use crate::http::{
    common::HttpError,
    middleware::{auth_middleware, csrf_middleware},
};

pub fn routes(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/item/{item_id}", get(item_history))
        .route("/revision/{revision_id}/restore", post(restore))
        .route("/rollback", get(rollback_preview).post(rollback_apply))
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

fn history_err(err: HistoryError) -> HttpError {
    match err {
        HistoryError::NotFound => HttpError::NotFound,
        HistoryError::Forbidden(message) => HttpError::Forbidden { message },
        HistoryError::Invalid(err) => HttpError::UserError { err },
        HistoryError::Item(ItemServiceError::NotFound) => HttpError::NotFound,
        other => {
            tracing::error!("history error: {other}");
            HttpError::Internal
        }
    }
}

fn parse_since(raw: &str) -> Result<i64, HttpError> {
    zealot_app::services::history::parse_since(raw).map_err(history_err)
}

async fn item_history(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(item_id): Path<i64>,
) -> Result<Json<Value>, HttpError> {
    let account = require_account(&actor)?;
    let item_id = Id::try_from(item_id).map_err(|e| HttpError::UserError { err: e.to_string() })?;
    let entries = state
        .services
        .history
        .item_history(&item_id, &account)
        .map_err(history_err)?;
    Ok(Json(serde_json::json!({ "item_id": i64::from(item_id), "entries": entries })))
}

#[derive(Deserialize)]
struct RestoreBody {
    /// `version` (the row as it was right after this change) or `field`
    /// (only this field, as it was before this change).
    mode: String,
}

async fn restore(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(revision_id): Path<i64>,
    Json(body): Json<RestoreBody>,
) -> Result<Json<Value>, HttpError> {
    let account = require_account(&actor)?;
    let history = &state.services.history;
    let fields = match body.mode.as_str() {
        "version" => history.restore_version(revision_id, &account),
        "field" => history.revert_field(revision_id, &account),
        other => {
            return Err(HttpError::UserError {
                err: format!("mode must be version or field, got {other}"),
            });
        }
    }
    .map_err(history_err)?;
    Ok(Json(serde_json::json!({ "revision_id": revision_id, "fields": fields })))
}

#[derive(Deserialize)]
struct RollbackParams {
    user: String,
    since: String,
}

async fn rollback_preview(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Query(params): Query<RollbackParams>,
) -> Result<Json<Value>, HttpError> {
    let account = require_account(&actor)?;
    let since = parse_since(&params.since)?;
    let plan = state
        .services
        .history
        .rollback_preview(&params.user, since, &account)
        .map_err(history_err)?;
    Ok(Json(serde_json::to_value(plan).map_err(|_| HttpError::Internal)?))
}

async fn rollback_apply(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Json(params): Json<RollbackParams>,
) -> Result<Json<Value>, HttpError> {
    let account = require_account(&actor)?;
    let since = parse_since(&params.since)?;
    let plan = state
        .services
        .history
        .rollback_apply(&params.user, since, &account)
        .map_err(history_err)?;
    Ok(Json(serde_json::to_value(plan).map_err(|_| HttpError::Internal)?))
}
