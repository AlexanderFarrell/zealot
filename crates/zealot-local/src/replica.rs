//! Setting up a replica of a hub, and local tokens for this device's
//! clients.

use std::sync::Arc;

use zealot_api::hub_client::{self, HttpHub, ReplicaConfig};
use zealot_app::{
    config::ZealotConfig,
    ports::{ZealotPorts, events::NoopEventPort, rule_runner::NoopRuleRunner},
    services::ZealotServices,
    sync::WireScope,
};
use zealot_domain::account::KeyIssue;
use zealot_infra::{
    ports::{
        media::filesystem::MediaFilesystemPort, password::bcrypt_password::BcryptPasswordPort,
    },
    repos::get_repo_from_config,
};

/// Services on the database, without rules or events: for setup, which
/// doesn't serve.
pub async fn services(config: &ZealotConfig) -> Result<ZealotServices, String> {
    let repos = get_repo_from_config(config)
        .await
        .map_err(|e| format!("Failed to open the database: {e}"))?;
    let ports = ZealotPorts {
        media: Arc::new(MediaFilesystemPort::new(config)),
        password: Arc::new(BcryptPasswordPort::new()),
        events: Arc::new(NoopEventPort),
        rule_runner: Arc::new(NoopRuleRunner),
    };
    Ok(ZealotServices::new(ports, repos))
}

/// What a person gives to make this data folder a replica of a hub.
pub struct ReplicaSetup {
    pub hub: String,
    pub username: String,
    pub password: String,
    /// This device's name on the hub's Devices list.
    pub device: String,
    /// Where hub keys are kept: `keychain`, or `file` for tests and demos.
    pub key_store: String,
}

/// A data folder that has just become a replica.
#[derive(Debug)]
pub struct Initialized {
    pub hub_url: String,
    pub device: String,
    /// The scopes it now holds.
    pub scopes: Vec<WireScope>,
    /// A local token for the person, for this device's clients.
    pub local_token: String,
}

/// Set up an empty data folder as a replica of a hub: sign in as a person,
/// keep the device key in the key store, take a lease and a snapshot of
/// every scope the person belongs to, and make them a local token.
///
/// Needs a multi-threaded Tokio runtime (the bootstrap blocks in place).
pub async fn init_replica(
    config: &ZealotConfig,
    setup: ReplicaSetup,
) -> Result<Initialized, String> {
    let path = ReplicaConfig::path_for(&config.db_filename);
    if path.exists() {
        return Err(format!(
            "{} exists: this is already a replica",
            path.display()
        ));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let (account_id, key) =
        hub_client::sign_in(&setup.hub, &setup.username, &setup.password, &setup.device).await?;

    let mut replica = ReplicaConfig {
        hub_url: setup.hub.trim_end_matches('/').to_string(),
        device: setup.device.clone(),
        key_store: setup.key_store,
        users: Vec::new(),
        keep_all_media: false,
        sync_paused: false,
    };
    replica.add_user(account_id, &setup.username);
    let store = replica.keys(&path)?;
    store.set(account_id, &key)?;

    let services = services(config).await?;
    let hub = HttpHub::new(&replica.hub_url, vec![(account_id, key)])?;
    let scopes = tokio::task::block_in_place(|| services.sync.bootstrap(&hub))
        .map_err(|e| format!("bootstrap failed: {e}"))?;
    replica.save(&path)?;
    tracing::info!(hub = %replica.hub_url, device = %replica.device, scopes = scopes.len(), "replica set up");

    let local_token = local_token(&services, &setup.username, "local")?;
    Ok(Initialized {
        hub_url: replica.hub_url,
        device: replica.device,
        scopes,
        local_token,
    })
}

/// A new local token (an API key on this database) for one of its users.
pub fn local_token(
    services: &ZealotServices,
    username: &str,
    device: &str,
) -> Result<String, String> {
    let account = services
        .repos
        .account
        .get_account_by_username(username)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no user {username:?} here"))?;
    let (_, raw) = services
        .account
        .generate_api_key(&account.account_id, device, KeyIssue::NewDevice)
        .map_err(|e| e.to_string())?;
    Ok(raw)
}
