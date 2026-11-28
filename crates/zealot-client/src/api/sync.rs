//! Sync with the hub, and the Conflicts list (`/sync`, Z-E17-006).

use serde_json::{Value, json};

use crate::{ApiError, ZealotClient};

impl ZealotClient {
    /// On a replica: push pending changes to the hub, then pull. Returns the
    /// report: pushed, accepted, merged, lost, rejected, held, pulled.
    pub async fn sync_now(&self) -> Result<Value, ApiError> {
        self.post("/sync/run", &json!({})).await
    }

    /// The local daemon's state: last sync, pending change sets, backoff,
    /// hub requests (`/sync/status`, Z-E17-013 R14).
    pub async fn sync_status(&self) -> Result<Value, ApiError> {
        self.get("/sync/status").await
    }

    /// The server's build: `{version, commit}` (Z-E17-013 R11).
    pub async fn build_version(&self) -> Result<Value, ApiError> {
        self.get("/health/version").await
    }

    /// Lost and rejected edits, newest first: `{entries}`.
    pub async fn sync_conflicts(&self, limit: usize) -> Result<Value, ApiError> {
        self.get(&format!("/sync/conflicts?limit={limit}")).await
    }
}
