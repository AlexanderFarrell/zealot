//! The replica's link to its hub (Sync v2, Z-E17-006 and Z-E17-007).
//!
//! A replica is set up by `zealot-server replica init`, which writes a
//! [`ReplicaConfig`] next to the database: the hub's URL, this device's
//! name, and the local users who hold a hub key. The keys themselves live in
//! a [`KeyStore`]: the OS keychain (Spec R20), or a file for tests and
//! throwaway demos. One key is one user on this device (R20a); each user's
//! change sets are pushed under their own key, and the first user's key
//! pulls and asks for leases.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use zealot_app::{
    join::{JoinRequest, JoinResponse},
    repos::sync::{IdLease, LeaseState},
    services::sync::{HubError, HubPort},
    sync::{
        ClaimRequest, PullPage, PushRequest, PushResponse, PushResult, ScopeSnapshot, WireChangeSet,
        WireScope,
    },
};

/// File name of the replica config, beside the database.
pub const REPLICA_CONFIG: &str = "replica.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplicaUser {
    pub account_id: i64,
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplicaConfig {
    pub hub_url: String,
    /// This device's name on the hub, the same for every user's key.
    pub device: String,
    /// `keychain` or `file`.
    pub key_store: String,
    /// Local users with a hub key here. The first pulls and takes leases.
    pub users: Vec<ReplicaUser>,
    /// Download every media file, not only those opened (Spec R13).
    #[serde(default)]
    pub keep_all_media: bool,
    /// "Pause Sync": no hub traffic until turned off (Z-E17-024).
    #[serde(default)]
    pub sync_paused: bool,
}

impl ReplicaConfig {
    /// The config beside this SQLite database file.
    pub fn path_for(db_filename: &str) -> PathBuf {
        Path::new(db_filename)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .join(REPLICA_CONFIG)
    }

    pub fn load(path: &Path) -> Result<Option<Self>, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Where this replica's hub keys are kept.
    pub fn keys(&self, config_path: &Path) -> Result<Box<dyn KeyStore>, String> {
        match self.key_store.as_str() {
            "keychain" => Ok(Box::new(KeychainStore {
                hub_url: self.hub_url.clone(),
            })),
            "file" => Ok(Box::new(FileStore {
                path: config_path.with_file_name("hub-keys.json"),
            })),
            other => Err(format!("unknown key store {other:?}; use keychain or file")),
        }
    }

    /// Add a user, or keep them where they are.
    pub fn add_user(&mut self, account_id: i64, username: &str) {
        if !self.users.iter().any(|u| u.account_id == account_id) {
            self.users.push(ReplicaUser {
                account_id,
                username: username.to_string(),
            });
        }
    }

    /// The hub client, with the key of every user that has one.
    pub fn hub(&self, config_path: &Path) -> Result<HttpHub, String> {
        let store = self.keys(config_path)?;
        let mut keys = Vec::new();
        for user in &self.users {
            match store.get(user.account_id)? {
                Some(key) => keys.push((user.account_id, key)),
                None => tracing::warn!(
                    account_id = user.account_id,
                    "no hub key stored for this user; their edits stay pending"
                ),
            }
        }
        HttpHub::new(&self.hub_url, keys)
    }
}

/// Hub keys, one per local user.
pub trait KeyStore: Send + Sync {
    fn get(&self, account_id: i64) -> Result<Option<String>, String>;
    fn set(&self, account_id: i64, key: &str) -> Result<(), String>;
    fn remove(&self, account_id: i64) -> Result<(), String>;
}

/// The OS keychain: macOS Keychain, or the Secret Service on Linux.
pub struct KeychainStore {
    hub_url: String,
}

impl KeychainStore {
    const SERVICE: &str = "Zealot hub key";

    fn entry(&self, account_id: i64) -> Result<keyring::Entry, String> {
        keyring::Entry::new(
            Self::SERVICE,
            &format!("{} user {account_id}", self.hub_url),
        )
        .map_err(|e| e.to_string())
    }
}

impl KeyStore for KeychainStore {
    fn get(&self, account_id: i64) -> Result<Option<String>, String> {
        match self.entry(account_id)?.get_password() {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, account_id: i64, key: &str) -> Result<(), String> {
        self.entry(account_id)?
            .set_password(key)
            .map_err(|e| e.to_string())
    }

    fn remove(&self, account_id: i64) -> Result<(), String> {
        match self.entry(account_id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// A JSON file readable only by its owner. For tests and throwaway demos,
/// where the keychain would prompt or isn't there.
pub struct FileStore {
    path: PathBuf,
}

impl FileStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn read(&self) -> Result<HashMap<String, String>, String> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HashMap::new()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn write(&self, keys: &HashMap<String, String>) -> Result<(), String> {
        let text = serde_json::to_string_pretty(keys).map_err(|e| e.to_string())?;
        std::fs::write(&self.path, text).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

impl KeyStore for FileStore {
    fn get(&self, account_id: i64) -> Result<Option<String>, String> {
        Ok(self.read()?.remove(&account_id.to_string()))
    }

    fn set(&self, account_id: i64, key: &str) -> Result<(), String> {
        let mut keys = self.read()?;
        keys.insert(account_id.to_string(), key.to_string());
        self.write(&keys)
    }

    fn remove(&self, account_id: i64) -> Result<(), String> {
        let mut keys = self.read()?;
        keys.remove(&account_id.to_string());
        self.write(&keys)
    }
}

pub struct HttpHub {
    client: reqwest::Client,
    url: String,
    keys: HashMap<i64, String>,
    pull_key: String,
}

impl HttpHub {
    /// `keys` are (account, key) pairs; the first pulls and takes leases.
    pub fn new(url: &str, keys: Vec<(i64, String)>) -> Result<Self, String> {
        let pull_key = keys
            .first()
            .map(|(_, k)| k.clone())
            .ok_or("no hub keys stored for this replica")?;
        Ok(Self {
            client: hub_http_client(),
            url: url.trim_end_matches('/').to_string(),
            keys: keys.into_iter().collect(),
            pull_key,
        })
    }
}

/// The daemon's HTTP client for its hub. A hub behind a firewall that drops
/// packets must fail the sync, not hang it (Z-E17-013 S3): connecting gives
/// up after 10 seconds, and a stalled answer after 30 seconds of silence
/// (per read, so a large media file on a slow link still arrives).
fn hub_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .read_timeout(std::time::Duration::from_secs(30))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// A hub's error answer: a key it won't take (revoked, wrong) is told apart
/// from other refusals (Z-E17-013 R12).
fn refusal(status: reqwest::StatusCode, body: String) -> HubError {
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        HubError::Unauthorized(format!("{status}: {body}"))
    } else {
        HubError::Refused(format!("{status}: {body}"))
    }
}

/// Requests this process has made to its hub since start, by kind
/// (Z-E17-013 R13). One daemon per process, so plain counters do.
pub mod requests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use serde::Serialize;

    pub(super) static PUSH: AtomicU64 = AtomicU64::new(0);
    pub(super) static PULL: AtomicU64 = AtomicU64::new(0);
    pub(super) static LEASE: AtomicU64 = AtomicU64::new(0);
    pub(super) static MEDIA: AtomicU64 = AtomicU64::new(0);
    pub(super) static OTHER: AtomicU64 = AtomicU64::new(0);

    pub(super) fn count(counter: &AtomicU64) {
        counter.fetch_add(1, Ordering::Relaxed);
    }

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
    pub struct Counts {
        pub push: u64,
        pub pull: u64,
        pub lease: u64,
        pub media: u64,
        pub other: u64,
    }

    pub fn counts() -> Counts {
        Counts {
            push: PUSH.load(Ordering::Relaxed),
            pull: PULL.load(Ordering::Relaxed),
            lease: LEASE.load(Ordering::Relaxed),
            media: MEDIA.load(Ordering::Relaxed),
            other: OTHER.load(Ordering::Relaxed),
        }
    }
}

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(f))
}

async fn answer<T: serde::de::DeserializeOwned>(
    sent: Result<reqwest::Response, reqwest::Error>,
) -> Result<T, HubError> {
    let response = sent.map_err(|e| HubError::Unreachable(e.to_string()))?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(refusal(status, body));
    }
    response
        .json()
        .await
        .map_err(|e| HubError::Unreachable(format!("bad answer: {e}")))
}

#[derive(Deserialize)]
struct WireLease {
    lease_id: i64,
    start_id: i64,
    end_id: i64,
}

#[derive(Deserialize)]
struct MissingList {
    media_ids: Vec<i64>,
}

#[derive(Deserialize)]
struct ScopeList {
    scopes: Vec<WireScope>,
}

impl HttpHub {
    fn get<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, i64)],
    ) -> Result<T, HubError> {
        block(async {
            let sent = self
                .client
                .get(format!("{}{path}", self.url))
                .query(query)
                .header("X-API-Key", &self.pull_key)
                .send()
                .await;
            answer(sent).await
        })
    }
}

impl HubPort for HttpHub {
    fn push(
        &self,
        account_id: i64,
        change_sets: &[WireChangeSet],
    ) -> Result<Vec<PushResult>, HubError> {
        let key = self
            .keys
            .get(&account_id)
            .ok_or(HubError::NoKey(account_id))?;
        let body = PushRequest {
            change_sets: change_sets.to_vec(),
        };
        requests::count(&requests::PUSH);
        block(async {
            let sent = self
                .client
                .post(format!("{}/sync/push", self.url))
                .header("X-API-Key", key)
                .json(&body)
                .send()
                .await;
            answer::<PushResponse>(sent).await.map(|r| r.results)
        })
    }

    fn pull(&self, scope_id: i64, after: i64, limit: i64) -> Result<PullPage, HubError> {
        requests::count(&requests::PULL);
        self.get(
            "/sync/pull",
            &[("scope", scope_id), ("after", after), ("limit", limit)],
        )
    }

    fn scopes(&self) -> Result<Vec<WireScope>, HubError> {
        requests::count(&requests::OTHER);
        self.get::<ScopeList>("/sync/scopes", &[]).map(|l| l.scopes)
    }

    fn snapshot(&self, scope_id: i64) -> Result<ScopeSnapshot, HubError> {
        self.get("/sync/snapshot", &[("scope", scope_id)])
    }

    fn media_get(&self, media_id: i64) -> Result<Vec<u8>, HubError> {
        requests::count(&requests::MEDIA);
        block(async {
            let response = self
                .client
                .get(format!("{}/sync/media/{media_id}", self.url))
                .header("X-API-Key", &self.pull_key)
                .send()
                .await
                .map_err(|e| HubError::Unreachable(e.to_string()))?;
            let status = response.status();
            if !status.is_success() {
                let body = response.text().await.unwrap_or_default();
                return Err(refusal(status, body));
            }
            Ok(response
                .bytes()
                .await
                .map_err(|e| HubError::Unreachable(e.to_string()))?
                .to_vec())
        })
    }

    fn media_put(&self, media_id: i64, bytes: &[u8]) -> Result<(), HubError> {
        requests::count(&requests::MEDIA);
        block(async {
            let response = self
                .client
                .put(format!("{}/sync/media/{media_id}", self.url))
                .header("X-API-Key", &self.pull_key)
                .body(bytes.to_vec())
                .send()
                .await
                .map_err(|e| HubError::Unreachable(e.to_string()))?;
            let status = response.status();
            if !status.is_success() {
                let body = response.text().await.unwrap_or_default();
                return Err(refusal(status, body));
            }
            Ok(())
        })
    }

    fn media_missing(&self) -> Result<Vec<i64>, HubError> {
        requests::count(&requests::MEDIA);
        self.get::<MissingList>("/sync/media-missing", &[])
            .map(|l| l.media_ids)
    }

    fn join(&self, request: &JoinRequest) -> Result<JoinResponse, HubError> {
        block(async {
            let sent = self
                .client
                .post(format!("{}/sync/join", self.url))
                .header("X-API-Key", &self.pull_key)
                .json(request)
                .send()
                .await;
            answer(sent).await
        })
    }

    fn claim(&self, ranges: &[(i64, i64)]) -> Result<(), HubError> {
        let body = ClaimRequest {
            ranges: ranges.to_vec(),
        };
        block(async {
            let sent = self
                .client
                .post(format!("{}/sync/claim", self.url))
                .header("X-API-Key", &self.pull_key)
                .json(&body)
                .send()
                .await;
            answer::<serde_json::Value>(sent).await.map(|_| ())
        })
    }

    fn lease(&self) -> Result<IdLease, HubError> {
        requests::count(&requests::LEASE);
        let lease: WireLease = block(async {
            let sent = self
                .client
                .post(format!("{}/sync/lease", self.url))
                .header("X-API-Key", &self.pull_key)
                .send()
                .await;
            answer(sent).await
        })?;
        Ok(IdLease {
            lease_id: lease.lease_id,
            start_id: lease.start_id,
            end_id: lease.end_id,
            account_id: None,
            device: None,
            state: LeaseState::Queued,
            issued_at: 0,
        })
    }
}

/// Sign in to a hub as a person and get a key for this device. Returns
/// the account ID and the key.
pub async fn sign_in(
    hub_url: &str,
    username: &str,
    password: &str,
    device: &str,
) -> Result<(i64, String), String> {
    let client = reqwest::Client::new();
    let url = hub_url.trim_end_matches('/');
    let response = client
        .post(format!("{url}/auth/api_key"))
        .json(&serde_json::json!({"username": username, "password": password, "label": device}))
        .send()
        .await
        .map_err(|e| format!("can't reach the hub: {e}"))?;
    if !response.status().is_success() {
        // Say the status too: a redirect (http:// to https://) turns the POST
        // into a GET, and the hub's 405 for that has no body.
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(format!("the hub refused the sign-in ({status}): {}", body.trim()));
    }
    let created: serde_json::Value = response.json().await.map_err(|e| e.to_string())?;
    let key = created["key"]
        .as_str()
        .ok_or("the hub sent no key")?
        .to_string();
    let account_id = whoami(url, &key).await?;
    Ok((account_id, key))
}

/// The account a hub key belongs to.
pub async fn whoami(hub_url: &str, key: &str) -> Result<i64, String> {
    let response = reqwest::Client::new()
        .get(format!(
            "{}/auth/is_logged_in",
            hub_url.trim_end_matches('/')
        ))
        .header("X-API-Key", key)
        .send()
        .await
        .map_err(|e| format!("can't reach the hub: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("the hub refused the key: {}", response.status()));
    }
    let me: serde_json::Value = response.json().await.map_err(|e| e.to_string())?;
    me["account_id"]
        .as_i64()
        .ok_or_else(|| "the hub sent no account ID".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_store_keeps_keys_private() {
        let dir = std::env::temp_dir().join(format!("zealot-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = FileStore::new(dir.join("hub-keys.json"));
        assert_eq!(store.get(1).unwrap(), None);
        store.set(1, "zk_a").unwrap();
        store.set(7, "zk_b").unwrap();
        assert_eq!(store.get(7).unwrap().as_deref(), Some("zk_b"));
        store.remove(7).unwrap();
        assert_eq!(store.get(7).unwrap(), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("hub-keys.json"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_file(dir.join("hub-keys.json")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn config_sits_beside_the_database() {
        assert_eq!(
            ReplicaConfig::path_for("/data/zealot/zealot.db"),
            PathBuf::from("/data/zealot/replica.json")
        );
        assert_eq!(
            ReplicaConfig::path_for("zealot.db"),
            PathBuf::from("./replica.json")
        );
    }
}
