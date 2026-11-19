use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    http::StatusCode,
    middleware,
    routing::{delete, get, patch, post},
};
use serde::Deserialize;
use zealot_app::{
    app::AppState,
    services::{account::AccountError, common::ServiceError},
};
use zealot_domain::{
    account::{
        Account, AgentUserDto, ApiKeyRecord, ApiKeyRecordDto, CreateApiKeyResponseDto, KeyIssue,
    },
    auth::Actor,
    common::id::Id,
};

use crate::http::{
    common::HttpError,
    middleware::{auth_middleware, csrf_middleware},
};

pub fn routes(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/settings", patch(update_settings))
        .route("/api-keys", get(list_api_keys))
        .route("/api-keys", post(create_api_key))
        .route("/api-keys/{id}", delete(revoke_api_key))
        .route("/devices", get(list_devices))
        .route("/devices", post(issue_device_key))
        .route("/devices/{id}", delete(revoke_api_key))
        .route("/agents", get(list_agents))
        .route("/agents", post(create_agent))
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

fn signed_in(actor: Actor) -> Result<Account, HttpError> {
    if !actor.is_authenticated() {
        return Err(HttpError::Unauthorized);
    }
    actor.account.ok_or(HttpError::Unauthorized)
}

fn account_error(e: ServiceError<AccountError>) -> HttpError {
    let ServiceError::DomainError { err } = e;
    match err {
        AccountError::NotFound => HttpError::NotFound,
        AccountError::Forbidden => HttpError::Forbidden {
            message: err.to_string(),
        },
        AccountError::Invalid(err) => HttpError::UserError { err },
        AccountError::ServerError => HttpError::Internal,
    }
}

fn created(record: ApiKeyRecord, key: String) -> Json<CreateApiKeyResponseDto> {
    Json(CreateApiKeyResponseDto {
        key,
        api_key_id: record.api_key_id.into(),
        label: record.device.clone(),
        device: record.device,
        created_at: record.created_at,
    })
}

async fn update_settings(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Json(settings): Json<serde_json::Value>,
) -> Result<StatusCode, HttpError> {
    let account = signed_in(actor)?;
    if !settings.is_object() {
        return Err(HttpError::UserError {
            err: "settings must be a JSON object".to_string(),
        });
    }
    state
        .services
        .account
        .update_settings(&account.account_id, settings)
        .map_err(|e| {
            tracing::error!(account_id = ?account.account_id, %e, "failed to update settings");
            HttpError::Internal
        })?;
    Ok(StatusCode::OK)
}

async fn list_api_keys(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<Vec<ApiKeyRecordDto>>, HttpError> {
    let account = signed_in(actor)?;
    let keys = state
        .services
        .account
        .list_api_keys(&account.account_id)
        .map_err(account_error)?;
    Ok(Json(keys.into_iter().map(ApiKeyRecordDto::from).collect()))
}

#[derive(Deserialize)]
struct CreateApiKeyBody {
    label: Option<String>,
}

/// The older "generate a key" call: the label is the device name, and a taken
/// name gets a number rather than revoking anything.
async fn create_api_key(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Json(body): Json<CreateApiKeyBody>,
) -> Result<Json<CreateApiKeyResponseDto>, HttpError> {
    let account = signed_in(actor)?;
    let label = body.label.unwrap_or_else(|| "Default".to_string());
    let (record, raw_key) = state
        .services
        .account
        .generate_api_key(&account.account_id, &label, KeyIssue::NewDevice)
        .map_err(account_error)?;
    Ok(created(record, raw_key))
}

async fn revoke_api_key(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Path(id): Path<i64>,
) -> Result<StatusCode, HttpError> {
    let account = signed_in(actor)?;
    let api_key_id = Id::try_from(id).map_err(|_| HttpError::UserError {
        err: "Invalid API key id".to_string(),
    })?;
    state
        .services
        .account
        .revoke_api_key(&api_key_id, &account.account_id)
        .map_err(account_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// The Devices list (Spec R22): your keys and those of users in scopes you own.
async fn list_devices(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<Vec<ApiKeyRecordDto>>, HttpError> {
    let account = signed_in(actor)?;
    let keys = state
        .services
        .account
        .list_devices(&account.account_id)
        .map_err(account_error)?;
    Ok(Json(keys.into_iter().map(ApiKeyRecordDto::from).collect()))
}

#[derive(Deserialize)]
struct IssueKeyBody {
    /// The user the key is for; yourself when absent.
    user_id: Option<i64>,
    device: String,
}

/// Issues a key for a user on a named device, replacing the key that user had
/// there. An owner can issue keys for agents in their scopes.
async fn issue_device_key(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Json(body): Json<IssueKeyBody>,
) -> Result<Json<CreateApiKeyResponseDto>, HttpError> {
    let account = signed_in(actor)?;
    let user_id = match body.user_id {
        Some(id) => Id::try_from(id).map_err(|_| HttpError::UserError {
            err: "Invalid user id".to_string(),
        })?,
        None => account.account_id,
    };
    let (record, raw_key) = state
        .services
        .account
        .issue_key(&account.account_id, &user_id, &body.device)
        .map_err(account_error)?;
    Ok(created(record, raw_key))
}

async fn list_agents(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
) -> Result<Json<Vec<AgentUserDto>>, HttpError> {
    let account = signed_in(actor)?;
    let agents = state
        .services
        .account
        .list_agents(&account.account_id)
        .map_err(account_error)?;
    Ok(Json(agents))
}

#[derive(Deserialize)]
struct CreateAgentBody {
    username: String,
}

async fn create_agent(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    Json(body): Json<CreateAgentBody>,
) -> Result<(StatusCode, Json<AgentUserDto>), HttpError> {
    let account = signed_in(actor)?;
    let agent = state
        .services
        .account
        .create_agent(&account.account_id, &body.username)
        .map_err(account_error)?;
    let account_id: i64 = agent.account_id.into();
    let created = state
        .services
        .account
        .list_agents(&account.account_id)
        .map_err(account_error)?
        .into_iter()
        .find(|a| a.account_id == account_id)
        .ok_or(HttpError::Internal)?;
    Ok((StatusCode::CREATED, Json(created)))
}
