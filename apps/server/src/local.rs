//! Local mode: the server as this machine's daemon (Sync v2, Design §2 and
//! the diagram). It keeps SQLite and media in one data folder, listens only
//! on localhost, and, once set up as a replica, syncs with its hub.
//!
//! Every client on the machine (desktop app, CLI, MCP, agents) talks to the
//! daemon with a local token: an ordinary key on this database, for one
//! local user. The daemon pushes that user's edits under their own hub key
//! (Spec R20a), which lives in the OS keychain.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use zealot_api::hub_client::{self, HttpHub, ReplicaConfig};
use zealot_app::{
    config::ZealotConfig,
    ports::{ZealotPorts, events::NoopEventPort, rule_runner::NoopRuleRunner},
    services::ZealotServices,
};
use zealot_domain::account::KeyIssue;
use zealot_infra::{
    ports::{media::filesystem::MediaFilesystemPort, password::bcrypt_password::BcryptPasswordPort},
    repos::get_repo_from_config,
};

/// Default port in local mode, beside a hub's 8456.
pub const LOCAL_PORT: i32 = 8457;

/// The default data folder: `~/Library/Application Support/zealot` on
/// macOS, `~/.local/share/zealot` on Linux (docs/desktop-mode-boundaries.md).
pub fn default_data_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("zealot")
}

/// Config for local mode: SQLite, media and backups inside `dir`, localhost
/// only. Other settings (backup schedule, sync interval) still come from the
/// environment.
pub fn local_config(dir: &Path, port: Option<i32>) -> ZealotConfig {
    let mut config = ZealotConfig::load_from_env();
    let at = |name: &str| dir.join(name).to_string_lossy().into_owned();
    config.database = "sqlite".into();
    config.db_filename = at("zealot.db");
    config.media_source = "FILESYSTEM".into();
    config.media_path = at("media");
    config.backup_path = at("backups");
    config.host = "127.0.0.1".into();
    config.port = port.unwrap_or(LOCAL_PORT);
    config
}

/// The replica config of a SQLite server, if it is a replica.
pub fn replica_config(config: &ZealotConfig) -> Result<Option<(PathBuf, ReplicaConfig)>, String> {
    if config.database != "sqlite" {
        return Ok(None);
    }
    let path = ReplicaConfig::path_for(&config.db_filename);
    Ok(ReplicaConfig::load(&path)?.map(|c| (path, c)))
}

/// Services on the database, without rules or events: for the setup
/// commands, which don't serve.
async fn services(config: &ZealotConfig) -> Result<ZealotServices, String> {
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

/// First run without a hub (Spec R1): a local user, their notebook (the
/// home scope the account gets), owned by them. They sign in with local
/// tokens only; the password is random and never shown. Prints a token.
pub async fn init_standalone(config: &ZealotConfig, username: &str) -> Result<(), String> {
    if replica_config(config)?.is_some() {
        return Err("this data folder is a replica; its users come from the hub".into());
    }
    let services = services(config).await?;
    if !services
        .repos
        .sync
        .list_scope_ids()
        .map_err(|e| e.to_string())?
        .is_empty()
    {
        return Err("this data folder is already set up".into());
    }
    let password = uuid::Uuid::new_v4().to_string();
    services
        .auth
        .register_account(&zealot_domain::account::RegisterBasicDto {
            username: username.to_string(),
            password,
            email: format!("{username}@local.invalid"),
            given_name: username.to_string(),
            surname: String::new(),
        })
        .await
        .map_err(|e| format!("could not create the local user: {e}"))?;
    let token = local_token(&services, username, "local")?;
    println!("standalone notebook for {username} in {}", config.db_filename);
    println!("local token for {username}: {token}");
    Ok(())
}

pub struct Init {
    pub hub: String,
    pub username: String,
    pub device: String,
    pub key_store: String,
}

/// Set up an empty data folder as a replica of a hub: sign in as a person,
/// keep the device key in the key store, take a lease and a snapshot of
/// every scope the person belongs to. Prints a local token for them.
pub async fn init(config: &ZealotConfig, args: Init) -> Result<(), String> {
    let path = ReplicaConfig::path_for(&config.db_filename);
    if path.exists() {
        return Err(format!("{} exists: this is already a replica", path.display()));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let password = match std::env::var("ZEALOT_HUB_PASSWORD") {
        Ok(p) if !p.is_empty() => p,
        _ => rpassword::prompt_password(format!("Password for {} on {}: ", args.username, args.hub))
            .map_err(|e| e.to_string())?,
    };
    let (account_id, key) =
        hub_client::sign_in(&args.hub, &args.username, &password, &args.device).await?;

    let mut replica = ReplicaConfig {
        hub_url: args.hub.trim_end_matches('/').to_string(),
        device: args.device.clone(),
        key_store: args.key_store,
        users: Vec::new(),
        keep_all_media: false,
    };
    replica.add_user(account_id, &args.username);
    let store = replica.keys(&path)?;
    store.set(account_id, &key)?;

    let services = services(config).await?;
    let hub = HttpHub::new(&replica.hub_url, vec![(account_id, key)])?;
    let scopes = tokio::task::block_in_place(|| services.sync.bootstrap(&hub))
        .map_err(|e| format!("bootstrap failed: {e}"))?;
    replica.save(&path)?;

    let token = local_token(&services, &args.username, "local")?;
    for scope in &scopes {
        println!("holding scope {} ({}) as {}", scope.scope_id, scope.name, scope.role);
    }
    println!("replica of {} as device {:?}", replica.hub_url, replica.device);
    println!("local token for {}: {token}", args.username);
    Ok(())
}

/// Keep a hub key for another local user (an agent), made on the hub for
/// this device. The key must belong to that user.
pub async fn add_key(config: &ZealotConfig, username: &str, key: &str) -> Result<(), String> {
    let (path, mut replica) = replica_config(config)?.ok_or("this server is not a replica")?;
    let services = services(config).await?;
    let account = services
        .repos
        .account
        .get_account_by_username(username)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no user {username:?} here; they arrive with the scope from the hub"))?;
    let account_id = i64::from(account.account_id);
    let owner = hub_client::whoami(&replica.hub_url, key).await?;
    if owner != account_id {
        return Err(format!("that key belongs to user {owner} on the hub, not {username}"));
    }
    replica.keys(&path)?.set(account_id, key)?;
    replica.add_user(account_id, username);
    replica.save(&path)?;
    println!("{username}'s edits now push under their own key");
    Ok(())
}

/// A new local token for a user of this database.
pub async fn token(config: &ZealotConfig, username: &str, device: &str) -> Result<(), String> {
    let services = services(config).await?;
    println!("{}", local_token(&services, username, device)?);
    Ok(())
}

fn local_token(services: &ZealotServices, username: &str, device: &str) -> Result<String, String> {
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

/// What this replica is set up with, without the keys.
pub fn status(config: &ZealotConfig) -> Result<(), String> {
    let Some((path, replica)) = replica_config(config)? else {
        println!("not a replica: {}", config.db_filename);
        return Ok(());
    };
    let store = replica.keys(&path)?;
    println!("hub: {}", replica.hub_url);
    println!("device: {}", replica.device);
    println!("keys: {}", replica.key_store);
    println!("keep all media: {}", replica.keep_all_media);
    for user in &replica.users {
        let has = store.get(user.account_id)?.is_some();
        println!(
            "  {} ({}): {}",
            user.username,
            user.account_id,
            if has { "key stored" } else { "NO KEY" }
        );
    }
    Ok(())
}

/// Turn "keep all media" on or off for this device. The daemon reads it at
/// start.
pub fn keep_all_media(config: &ZealotConfig, keep: bool) -> Result<(), String> {
    let (path, mut replica) = replica_config(config)?.ok_or("this server is not a replica")?;
    replica.keep_all_media = keep;
    replica.save(&path)?;
    println!(
        "keep all media: {}; restart the daemon to apply",
        if keep { "on" } else { "off" }
    );
    Ok(())
}
