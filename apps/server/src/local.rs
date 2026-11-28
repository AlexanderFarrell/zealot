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
use zealot_app::ports::password::PasswordPort;
use zealot_app::{
    config::ZealotConfig,
    ports::{ZealotPorts, events::NoopEventPort, rule_runner::NoopRuleRunner},
    services::{ZealotServices, sync::HubPort},
};
use zealot_domain::account::KeyIssue;
use zealot_infra::{
    ports::{
        media::filesystem::MediaFilesystemPort, password::bcrypt_password::BcryptPasswordPort,
    },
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

/// Services on the database, without rules or events: for the setup
/// commands, which don't serve.
pub(crate) async fn services(config: &ZealotConfig) -> Result<ZealotServices, String> {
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
    println!(
        "standalone notebook for {username} in {}",
        config.db_filename
    );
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
        return Err(format!(
            "{} exists: this is already a replica",
            path.display()
        ));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let password = match std::env::var("ZEALOT_HUB_PASSWORD") {
        Ok(p) if !p.is_empty() => p,
        _ => {
            rpassword::prompt_password(format!("Password for {} on {}: ", args.username, args.hub))
                .map_err(|e| e.to_string())?
        }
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
        println!(
            "holding scope {} ({}) as {}",
            scope.scope_id, scope.name, scope.role
        );
    }
    println!(
        "replica of {} as device {:?}",
        replica.hub_url, replica.device
    );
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
        .ok_or_else(|| {
            format!("no user {username:?} here; they arrive with the scope from the hub")
        })?;
    let account_id = i64::from(account.account_id);
    let owner = hub_client::whoami(&replica.hub_url, key).await?;
    if owner != account_id {
        return Err(format!(
            "that key belongs to user {owner} on the hub, not {username}"
        ));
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

/// Turn "keep all media" on or off for this device. A running daemon picks
/// it up before its next sync.
pub fn keep_all_media(config: &ZealotConfig, keep: bool) -> Result<(), String> {
    let (path, mut replica) = replica_config(config)?.ok_or("this server is not a replica")?;
    replica.keep_all_media = keep;
    replica.save(&path)?;
    println!(
        "keep all media: {}; a running daemon picks it up on its next sync",
        if keep { "on" } else { "off" }
    );
    Ok(())
}

pub struct Join {
    pub hub: String,
    pub username: String,
    pub device: String,
    pub key_store: String,
    /// `local=hub` pairs: a local user who is an existing hub user.
    pub maps: Vec<String>,
    /// The local person signing in, when the notebook has more than one.
    pub local_user: Option<String>,
}

/// Sibling files of a SQLite database: itself, its WAL and shared memory.
fn db_files(db: &Path) -> Vec<(PathBuf, String)> {
    ["", "-wal", "-shm"]
        .iter()
        .map(|s| (PathBuf::from(format!("{}{s}", db.display())), s.to_string()))
        .collect()
}

fn move_db(from: &Path, to: &Path) -> Result<(), String> {
    for (src, suffix) in db_files(from) {
        if src.exists() {
            let dst = PathBuf::from(format!("{}{suffix}", to.display()));
            std::fs::rename(&src, &dst)
                .map_err(|e| format!("moving {} to {}: {e}", src.display(), dst.display()))?;
        }
    }
    Ok(())
}

/// A standalone notebook joins a hub (Spec R19a, S6). Each local scope
/// uploads as a new scope the hub user owns, renumbered into the hub's IDs.
/// This folder then becomes an ordinary replica of the hub: the old database
/// stays beside it as `zealot.db.pre-join`, and its history is copied over,
/// renumbered and by the hub users the local users became.
pub async fn join(config: &ZealotConfig, args: Join) -> Result<(), String> {
    let path = ReplicaConfig::path_for(&config.db_filename);
    if path.exists() {
        return Err(format!(
            "{} exists: this is already a replica",
            path.display()
        ));
    }
    let db = PathBuf::from(&config.db_filename);
    let kept = PathBuf::from(format!("{}.pre-join", db.display()));
    let joining = PathBuf::from(format!("{}.joining", db.display()));
    for p in [&kept, &joining] {
        if p.exists() {
            return Err(format!(
                "{} exists from an earlier join; move it away first",
                p.display()
            ));
        }
    }
    let mut maps = std::collections::HashMap::new();
    for pair in &args.maps {
        let (local, hub) = pair
            .split_once('=')
            .ok_or_else(|| format!("--map takes local=hub, got {pair:?}"))?;
        maps.insert(local.to_string(), hub.to_string());
    }

    // The notebook as it stands.
    let old = services(config).await?;
    let person = local_person(&old, args.local_user.as_deref())?;
    let requests = tokio::task::block_in_place(|| old.sync.join_requests(&person, &maps))
        .map_err(|e| e.to_string())?;
    if requests.is_empty() {
        return Err(format!("{} belongs to no scope here", person.username));
    }

    let password = match std::env::var("ZEALOT_HUB_PASSWORD") {
        Ok(p) if !p.is_empty() => p,
        _ => {
            rpassword::prompt_password(format!("Password for {} on {}: ", args.username, args.hub))
                .map_err(|e| e.to_string())?
        }
    };
    let (account_id, key) =
        hub_client::sign_in(&args.hub, &args.username, &password, &args.device).await?;
    let hub_url = args.hub.trim_end_matches('/').to_string();
    let hub = HttpHub::new(&hub_url, vec![(account_id, key.clone())])?;

    let mut joined = Vec::new();
    for (scope, request) in requests {
        let rows = request.rows.len();
        let response = tokio::task::block_in_place(|| hub.join(&request))
            .map_err(|e| format!("the hub refused the join: {e}"))?;
        println!(
            "scope {:?}: {rows} rows are scope {} on the hub",
            request.name, response.scope.scope_id
        );
        joined.push((scope, response));
    }

    // Rebuild this folder as a replica, beside the old database.
    let mut new_config = config.clone();
    new_config.db_filename = joining.to_string_lossy().into_owned();
    let rebuilt = services(&new_config).await?;
    let failed = |e: String| {
        format!(
            "{e}\nThe hub has the notebook now; {} is untouched. Set up this device again with \
             `zealot-server replica init` into an empty folder.",
            db.display()
        )
    };
    tokio::task::block_in_place(|| -> Result<(), String> {
        rebuilt.sync.bootstrap(&hub).map_err(|e| e.to_string())?;
        for (scope, response) in &joined {
            let kept = rebuilt
                .sync
                .adopt_history(&old.sync, scope, response)
                .map_err(|e| e.to_string())?;
            println!("kept {kept} revisions of history");
            if !response.flagged_rules.is_empty() {
                println!(
                    "{} rule(s) name old IDs; they are listed in Conflicts to check",
                    response.flagged_rules.len()
                );
            }
        }
        Ok(())
    })
    .map_err(failed)?;

    // Media: files live under the user's name, which may change.
    let media = PathBuf::from(&config.media_path);
    if person.username != args.username {
        let (from, to) = (media.join(&person.username), media.join(&args.username));
        if from.exists() && !to.exists() {
            std::fs::rename(&from, &to).map_err(|e| e.to_string())?;
        }
    }
    let sent = tokio::task::block_in_place(|| rebuilt.sync.send_media(&hub))
        .map_err(|e| failed(e.to_string()))?;
    if sent > 0 {
        println!("sent {sent} media files to the hub");
    }

    let mut replica = ReplicaConfig {
        hub_url,
        device: args.device.clone(),
        key_store: args.key_store,
        users: Vec::new(),
        keep_all_media: false,
    };
    replica.add_user(account_id, &args.username);
    replica.keys(&path)?.set(account_id, &key)?;
    let token = local_token(&rebuilt, &args.username, "local")?;
    drop(old);
    drop(rebuilt);
    move_db(&db, &kept)?;
    move_db(&joining, &db)?;
    replica.save(&path)?;

    for (_, response) in &joined {
        for (local, hub_user) in &response.accounts {
            if *local != i64::from(person.account_id) && *hub_user != account_id {
                println!(
                    "local user {local} is hub user {hub_user}; give them a key here with `replica add-key`"
                );
            }
        }
    }
    println!("the old database is kept as {}", kept.display());
    println!(
        "replica of {} as device {:?}",
        replica.hub_url, replica.device
    );
    println!("local token for {}: {token}", args.username);
    Ok(())
}

/// The local person who joins: the one named, or the person who owns a
/// scope here when there is just one.
pub(crate) fn local_person(
    services: &ZealotServices,
    named: Option<&str>,
) -> Result<zealot_domain::account::Account, String> {
    let accounts = &services.repos.account;
    if let Some(name) = named {
        return accounts
            .get_account_by_username(name)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no user {name:?} here"));
    }
    let mut owners = Vec::new();
    for scope in services
        .repos
        .sync
        .list_scope_ids()
        .map_err(|e| e.to_string())?
    {
        let scope = zealot_domain::common::id::Id::try_from(scope).map_err(|e| e.to_string())?;
        for m in services
            .repos
            .scope
            .list_members(&scope)
            .map_err(|e| e.to_string())?
        {
            if m.role == zealot_domain::scope::ScopeRole::Owner
                && m.kind == zealot_domain::scope::UserKind::Person
                && !owners.contains(&m.username)
            {
                owners.push(m.username);
            }
        }
    }
    match owners.as_slice() {
        [one] => accounts
            .get_account_by_username(one)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no user {one:?} here")),
        [] => Err("this notebook has no owner to join as; run `local init` first".into()),
        many => Err(format!(
            "several people here ({}); pick one with --local-user",
            many.join(", ")
        )),
    }
}

/// A password from ZEALOT_HUB_PASSWORD, or asked for twice.
fn new_password(prompt: &str) -> Result<String, String> {
    if let Ok(p) = std::env::var("ZEALOT_HUB_PASSWORD")
        && !p.is_empty()
    {
        return Ok(p);
    }
    let first = rpassword::prompt_password(prompt).map_err(|e| e.to_string())?;
    let again = rpassword::prompt_password("Again: ").map_err(|e| e.to_string())?;
    if first != again {
        return Err("the passwords differ".into());
    }
    if first.len() < 8 {
        return Err("use at least 8 characters".into());
    }
    Ok(first)
}

fn set_password(services: &ZealotServices, username: &str, password: &str) -> Result<(), String> {
    let account = services
        .repos
        .account
        .get_account_by_username(username)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no user {username:?} here"))?;
    let hash = BcryptPasswordPort::new()
        .hash_password(password)
        .map_err(|e| format!("{e:?}"))?;
    services
        .repos
        .account
        .set_password_hash(&account.account_id, &hash)
        .map_err(|e| e.to_string())
}

/// Make this replica the hub, after its hub was lost (Spec R19, S4). Run it
/// on a copy of the replica's data folder on the new server. The ID counter
/// jumps past anything the dead hub could have issued, what this copy never
/// pushed becomes the hub's record, and `username` gets a password to sign
/// in with. Every device signs in again (`replica repoint`).
pub async fn promote(config: &ZealotConfig, username: &str) -> Result<(), String> {
    let (path, replica) = replica_config(config)?.ok_or("this data folder is not a replica")?;
    let services = services(config).await?;
    let account = services
        .repos
        .account
        .get_account_by_username(username)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no user {username:?} here"))?;
    let missing = tokio::task::block_in_place(|| services.sync.missing_media(&account))
        .map_err(|e| e.to_string())?;
    if !missing.is_empty() {
        println!(
            "warning: {} media file(s) were never downloaded here and are not on this copy; \
             turn on `replica keep-all-media` on devices that may be promoted",
            missing.len()
        );
    }
    let password = new_password(&format!("New hub password for {username}: "))?;
    let floor = services.sync.promote().map_err(|e| e.to_string())?;
    set_password(&services, username, &password)?;
    let retired = path.with_file_name("replica.json.promoted");
    std::fs::rename(&path, &retired).map_err(|e| e.to_string())?;
    println!("this copy is now the hub in place of {}", replica.hub_url);
    println!("new IDs start at {floor}; {username} can sign in with the new password");
    println!(
        "serve it: DATABASE=sqlite DB_FILENAME={} MEDIA_PATH={} PORT=8456 zealot-server",
        config.db_filename, config.media_path
    );
    println!("then on each device: zealot-server replica repoint --hub <new hub URL>");
    println!("other people need a password: zealot-server user set-password --username <them>");
    Ok(())
}

/// Move this replica to a promoted hub (Spec R19, S4): sign in again, claim
/// the ID ranges the dead hub gave it, take a lease from the new hub, queue
/// what it pulled from the dead hub that the new hub lacks, then sync.
pub async fn repoint(config: &ZealotConfig, hub_url: &str) -> Result<(), String> {
    let (path, mut replica) = replica_config(config)?.ok_or("this server is not a replica")?;
    let person = replica
        .users
        .first()
        .cloned()
        .ok_or("this replica has no user")?;
    let password = match std::env::var("ZEALOT_HUB_PASSWORD") {
        Ok(p) if !p.is_empty() => p,
        _ => rpassword::prompt_password(format!("Password for {} on {hub_url}: ", person.username))
            .map_err(|e| e.to_string())?,
    };
    let (account_id, key) =
        hub_client::sign_in(hub_url, &person.username, &password, &replica.device).await?;
    if account_id != person.account_id {
        return Err(format!(
            "{} is user {account_id} on {hub_url} but {} here; is that hub a copy of this one?",
            person.username, person.account_id
        ));
    }
    let hub = HttpHub::new(hub_url, vec![(account_id, key.clone())])?;
    let services = services(config).await?;
    let account = zealot_domain::common::id::Id::try_from(account_id).map_err(|e| e.to_string())?;
    let report =
        tokio::task::block_in_place(|| services.sync.repoint(&hub, &account, &replica.device))
            .map_err(|e| e.to_string())?;

    let old_store = replica.keys(&path)?;
    for user in &replica.users {
        old_store.remove(user.account_id)?;
    }
    let others: Vec<String> = replica
        .users
        .iter()
        .skip(1)
        .map(|u| u.username.clone())
        .collect();
    replica.hub_url = hub_url.trim_end_matches('/').to_string();
    replica.users.truncate(1);
    replica.keys(&path)?.set(account_id, &key)?;
    replica.save(&path)?;

    services.sync.set_hub(&replica.hub_url, Arc::new(hub));
    let sync = tokio::task::block_in_place(|| services.sync.sync_configured())
        .map_err(|e| e.to_string())?;
    println!(
        "now a replica of {}: claimed {} ID range(s), re-sent {} row(s) the new hub lacked, \
         pushed {}, pulled {}",
        replica.hub_url, report.claimed, report.resent_rows, sync.pushed, sync.pulled
    );
    for name in others {
        println!(
            "{name} needs a new key from the new hub: replica add-key --username {name} --key <key>"
        );
    }
    Ok(())
}

/// Give a person a new password, printed once (an operator command, for a
/// promoted hub's other people).
pub async fn user_set_password(config: &ZealotConfig, username: &str) -> Result<(), String> {
    let services = services(config).await?;
    let password = uuid::Uuid::new_v4().simple().to_string()[..16].to_string();
    set_password(&services, username, &password)?;
    println!("one-time password for {username}: {password}");
    println!("they can change it after signing in");
    Ok(())
}
