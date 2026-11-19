//! Provides services for a user. For login, registration, etc. see AuthService.

use std::sync::Arc;

use uuid::Uuid;
use zealot_domain::{
    account::{Account, AgentUserDto, ApiKeyRecord, KeyIssue},
    common::id::Id,
};

use crate::{
    repos::{account::AccountRepo, common::RepoError},
    services::{auth::AuthService, common::ServiceError},
};

/// Access to user specific settings.
#[derive(Debug, Clone)]
pub struct AccountService {
    repo: Arc<dyn AccountRepo>,
}

impl AccountService {
    pub fn new(repo: &Arc<dyn AccountRepo>) -> Self {
        Self { repo: repo.clone() }
    }

    /// Merges `patch` into the account's settings, one top-level key at a time.
    ///
    /// Keys absent from `patch` are kept, so a client that only knows some settings (the
    /// `timezone` key, for one, is read by the server and never sent by the UI) cannot erase the
    /// rest. A non-object `patch` is rejected.
    pub fn update_settings(
        &self,
        account_id: &Id,
        patch: serde_json::Value,
    ) -> Result<(), RepoError> {
        let serde_json::Value::Object(patch) = patch else {
            return Err(RepoError::DatabaseError {
                err: "settings must be a JSON object".to_string(),
            });
        };
        let current = self
            .repo
            .get_account_by_id(account_id)?
            .ok_or(RepoError::NotFound)?
            .settings;
        let merged = merge_settings(current, patch);
        self.repo.update_settings(account_id, &merged)
    }

    /// Generates a key for the user on the named device, stores its hash, and
    /// returns the record plus the raw key (shown once). `issue` says what
    /// happens when the user already has a key on that device.
    pub fn generate_api_key(
        &self,
        account_id: &Id,
        device: &str,
        issue: KeyIssue,
    ) -> Result<(ApiKeyRecord, String), ServiceError<AccountError>> {
        let device = device.trim();
        if device.is_empty() {
            return Err(AccountError::Invalid("a device name is required".into()).into());
        }
        let raw = Uuid::new_v4().simple().to_string();
        let hash = AuthService::hash_token(&raw);
        let record = self
            .repo
            .insert_api_key(account_id, &hash, device, issue)
            .map_err(|e| {
                tracing::error!(account_id = ?account_id, %e, "failed to insert api key");
                server_error()
            })?;
        tracing::info!(account_id = ?account_id, api_key_id = ?record.api_key_id, device = %record.device, ?issue, "api key created");
        Ok((record, raw))
    }

    /// Issues a key for `user_id` on a named device, by an owner: for
    /// themselves or for an agent in a scope they own. An older key for that
    /// user and device is revoked.
    pub fn issue_key(
        &self,
        owner_id: &Id,
        user_id: &Id,
        device: &str,
    ) -> Result<(ApiKeyRecord, String), ServiceError<AccountError>> {
        let allowed = self.repo.can_issue_for(owner_id, user_id).map_err(|e| {
            tracing::error!(?owner_id, ?user_id, %e, "failed to check key issue");
            server_error()
        })?;
        if !allowed {
            return Err(AccountError::Forbidden.into());
        }
        self.generate_api_key(user_id, device, KeyIssue::Replace)
    }

    pub fn list_api_keys(
        &self,
        account_id: &Id,
    ) -> Result<Vec<ApiKeyRecord>, ServiceError<AccountError>> {
        self.repo
            .list_api_keys(account_id)
            .map_err(|_| server_error())
    }

    /// The Devices list: the user's keys and those of users in scopes they own.
    pub fn list_devices(
        &self,
        owner_id: &Id,
    ) -> Result<Vec<ApiKeyRecord>, ServiceError<AccountError>> {
        self.repo.list_devices(owner_id).map_err(|e| {
            tracing::error!(?owner_id, %e, "failed to list devices");
            server_error()
        })
    }

    /// Revokes one of the user's keys, or a key of a user in a scope they
    /// own. The key stops working at once.
    pub fn revoke_api_key(
        &self,
        api_key_id: &Id,
        account_id: &Id,
    ) -> Result<(), ServiceError<AccountError>> {
        let revoked = self
            .repo
            .delete_api_key_by_id(api_key_id, account_id)
            .map_err(|e| {
                tracing::error!(account_id = ?account_id, ?api_key_id, %e, "failed to revoke api key");
                server_error()
            })?;
        if !revoked {
            return Err(AccountError::NotFound.into());
        }
        tracing::info!(account_id = ?account_id, ?api_key_id, "api key revoked");
        Ok(())
    }

    /// Creates an agent user (no password, keys only) as an editor of the
    /// owner's home scope.
    pub fn create_agent(
        &self,
        owner_id: &Id,
        username: &str,
    ) -> Result<Account, ServiceError<AccountError>> {
        let username = username.trim();
        if username.is_empty() || username.chars().count() > 30 {
            return Err(AccountError::Invalid("an agent name is 1 to 30 characters".into()).into());
        }
        let taken = self
            .repo
            .get_account_by_username(username)
            .map_err(|_| server_error())?
            .is_some();
        if taken {
            return Err(AccountError::Invalid(format!("the name {username} is taken")).into());
        }
        let agent = self.repo.create_agent(owner_id, username).map_err(|e| match e {
            RepoError::NotFound => ServiceError::from(AccountError::Forbidden),
            e => {
                tracing::error!(?owner_id, %e, "failed to create agent");
                server_error()
            }
        })?;
        tracing::info!(?owner_id, agent_id = ?agent.account_id, %username, "agent created");
        Ok(agent)
    }

    pub fn list_agents(
        &self,
        owner_id: &Id,
    ) -> Result<Vec<AgentUserDto>, ServiceError<AccountError>> {
        self.repo.list_agents(owner_id).map_err(|_| server_error())
    }
}

fn server_error() -> ServiceError<AccountError> {
    ServiceError::DomainError {
        err: AccountError::ServerError,
    }
}

fn merge_settings(
    current: serde_json::Value,
    patch: serde_json::Map<String, serde_json::Value>,
) -> serde_json::Value {
    let mut merged = match current {
        serde_json::Value::Object(map) => map,
        _ => serde_json::Map::new(),
    };
    merged.extend(patch);
    serde_json::Value::Object(merged)
}

#[derive(Debug, thiserror::Error)]
pub enum AccountError {
    #[error("server error")]
    ServerError,
    #[error("not found")]
    NotFound,
    #[error("only an owner of the scope can do that")]
    Forbidden,
    #[error("{0}")]
    Invalid(String),
}

impl From<AccountError> for ServiceError<AccountError> {
    fn from(err: AccountError) -> Self {
        ServiceError::DomainError { err }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::merge_settings;

    fn patch(value: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        value.as_object().cloned().unwrap()
    }

    #[test]
    fn merge_keeps_keys_the_patch_does_not_mention() {
        let merged = merge_settings(
            json!({"timezone": "Europe/London", "theme": "light"}),
            patch(json!({"theme": "dark", "item_actions": "menu"})),
        );
        assert_eq!(
            merged,
            json!({"timezone": "Europe/London", "theme": "dark", "item_actions": "menu"})
        );
    }

    #[test]
    fn merge_replaces_a_non_object_current_value() {
        let merged = merge_settings(json!(null), patch(json!({"theme": "dark"})));
        assert_eq!(merged, json!({"theme": "dark"}));
    }
}
