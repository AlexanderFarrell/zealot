use serde_json::json;
use zealot_domain::account::{AgentUserDto, ApiKeyRecordDto, CreateApiKeyResponseDto};

use crate::{ApiError, ZealotClient};

impl ZealotClient {
    pub async fn list_api_keys(&self) -> Result<Vec<ApiKeyRecordDto>, ApiError> {
        self.get("/account/api-keys").await
    }

    pub async fn create_api_key(&self, label: &str) -> Result<CreateApiKeyResponseDto, ApiError> {
        self.post("/account/api-keys", &json!({ "label": label }))
            .await
    }

    pub async fn revoke_api_key(&self, api_key_id: i64) -> Result<(), ApiError> {
        self.delete(&format!("/account/api-keys/{api_key_id}")).await
    }

    /// The Devices list: your keys and those of users in scopes you own.
    pub async fn list_devices(&self) -> Result<Vec<ApiKeyRecordDto>, ApiError> {
        self.get("/account/devices").await
    }

    /// Issues a key for a user (yourself when `user_id` is `None`) on a named
    /// device. The key that user had on that device stops working.
    pub async fn issue_device_key(
        &self,
        user_id: Option<i64>,
        device: &str,
    ) -> Result<CreateApiKeyResponseDto, ApiError> {
        self.post("/account/devices", &json!({ "user_id": user_id, "device": device }))
            .await
    }

    pub async fn revoke_device_key(&self, api_key_id: i64) -> Result<(), ApiError> {
        self.delete(&format!("/account/devices/{api_key_id}")).await
    }

    pub async fn list_agents(&self) -> Result<Vec<AgentUserDto>, ApiError> {
        self.get("/account/agents").await
    }

    pub async fn create_agent(&self, username: &str) -> Result<AgentUserDto, ApiError> {
        self.post("/account/agents", &json!({ "username": username })).await
    }

    pub async fn update_settings(&self, settings: &serde_json::Value) -> Result<(), ApiError> {
        self.patch_no_response("/account/settings", settings).await
    }
}
