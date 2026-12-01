//! Gives the sync service its hub from the replica config and the key
//! store, and reloads it when either changes.

use std::{path::PathBuf, sync::Arc};

use zealot_api::hub_client::{HttpHub, ReplicaConfig};

/// Gives the sync service its hub, and keeps it current (Z-E17-013 R4a).
/// The daemon starts even when the hub keys can't be read (the keychain is
/// locked at login, say): local clients carry on, and the keys are tried
/// again before each sync. `replica add-key` and `replica keep-all-media`
/// rewrite `replica.json`, so a change to it reloads the hub too.
pub struct HubLoader {
    path: PathBuf,
    seen: Option<std::time::SystemTime>,
    /// The last load read every key it could (no keychain error).
    complete: bool,
    /// Keys were unavailable last time, for logging the change once.
    unavailable: bool,
}

impl HubLoader {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            seen: None,
            complete: false,
            unavailable: false,
        }
    }

    /// Before each sync: (re)load the hub when needed. Whether a sync can run.
    pub fn refresh(&mut self, sync: &zealot_app::services::sync::SyncService) -> bool {
        let mtime = std::fs::metadata(&self.path)
            .and_then(|m| m.modified())
            .ok();
        if self.complete && mtime == self.seen {
            return true;
        }
        self.seen = mtime;
        self.complete = false;
        let replica = match ReplicaConfig::load(&self.path) {
            Ok(Some(r)) => r,
            Ok(None) => return false,
            Err(err) => {
                tracing::warn!(%err, "can't read the replica config");
                return false;
            }
        };
        sync.set_keep_all_media(replica.keep_all_media);
        let mut keys = Vec::new();
        let mut error = None;
        match replica.keys(&self.path) {
            Ok(store) => {
                for user in &replica.users {
                    match store.get(user.account_id) {
                        Ok(Some(key)) => keys.push((user.account_id, key)),
                        Ok(None) => tracing::warn!(
                            user = %user.username,
                            "no hub key stored for this user; their edits stay pending"
                        ),
                        Err(err) => error = Some(err),
                    }
                }
            }
            Err(err) => error = Some(err),
        }
        if keys.is_empty() {
            let reason = error.unwrap_or_else(|| "no hub key is stored".into());
            if !self.unavailable {
                tracing::warn!(%reason, "hub keys unavailable; serving locally and retrying before each sync");
            }
            self.unavailable = true;
            sync.set_hub_unavailable(&replica.hub_url, &reason);
            return false;
        }
        match HttpHub::new(&replica.hub_url, keys) {
            Ok(hub) => sync.set_hub(&replica.hub_url, Arc::new(hub)),
            Err(err) => {
                sync.set_hub_unavailable(&replica.hub_url, &err);
                return false;
            }
        }
        if self.unavailable {
            tracing::info!("hub keys read; syncing");
        }
        self.unavailable = false;
        self.complete = error.is_none();
        true
    }
}
