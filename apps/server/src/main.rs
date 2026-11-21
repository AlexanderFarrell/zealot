mod backup;
mod local;

use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;
use std::sync::Arc;
use zealot_app::{
    app::AppState,
    config::ZealotConfig,
    ports::{
        ZealotPorts,
        events::{NoopEventPort, ZealotEvent},
        rule_runner::NoopRuleRunner,
    },
    services::ZealotServices,
};
use zealot_infra::{
    ports::{
        broadcast_event_port::BroadcastEventPort, media::filesystem::MediaFilesystemPort,
        password::bcrypt_password::BcryptPasswordPort,
    },
    repos::get_repo_from_config,
};
use zealot_lua::runner::LuaRuleRunner;

#[derive(Parser)]
#[command(
    name = "zealot-server",
    about = "Zealot server and operator recovery commands"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}
#[derive(Subcommand)]
enum Command {
    Backup(Backup),
    Restore(Restore),
    /// Serve in local mode: this machine's daemon, on SQLite in a data
    /// folder, listening on localhost only.
    Local(Local),
    /// Set up and manage this machine's replica of a hub.
    Replica(Replica),
    /// Manage people on this server.
    User(User),
}
#[derive(Args)]
struct User {
    /// A local data folder; without it, the server's own database from the
    /// environment (DATABASE, DB_FILENAME...).
    #[arg(long)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: UserCommand,
}
#[derive(Subcommand)]
enum UserCommand {
    /// Give a person a new password, printed once. For a promoted hub,
    /// whose people came from a replica with no passwords.
    SetPassword {
        #[arg(long)]
        username: String,
    },
}
#[derive(Args)]
struct DataDir {
    /// Data folder (default: the OS app data folder, `zealot` inside it).
    #[arg(long)]
    data_dir: Option<PathBuf>,
    #[arg(long)]
    port: Option<i32>,
}
#[derive(Args)]
struct Local {
    #[command(flatten)]
    dir: DataDir,
    #[command(subcommand)]
    command: Option<LocalCommand>,
}
#[derive(Subcommand)]
enum LocalCommand {
    /// First run without a hub: a local user and their notebook, with no
    /// password. Prints a local token.
    Init {
        #[arg(long)]
        username: String,
    },
    /// Join a hub: upload this standalone notebook as a new scope you own
    /// there, renumbered into the hub's IDs, and become a replica of it. The
    /// old database is kept as zealot.db.pre-join. The password comes from
    /// ZEALOT_HUB_PASSWORD or a prompt.
    Join {
        #[arg(long)]
        hub: String,
        /// Your user on the hub.
        #[arg(long)]
        username: String,
        /// This device's name on the hub (default: the host name).
        #[arg(long)]
        device: Option<String>,
        /// Where hub keys are kept: keychain, or file for tests and demos.
        #[arg(long, default_value = "keychain")]
        key_store: String,
        /// A local user who is an existing hub user, as local=hub. Other
        /// local users become new hub users. Repeatable.
        #[arg(long = "map")]
        maps: Vec<String>,
        /// The local person joining, when the notebook has more than one.
        #[arg(long)]
        local_user: Option<String>,
    },
}
#[derive(Args)]
struct Replica {
    #[command(flatten)]
    dir: DataDir,
    #[command(subcommand)]
    command: ReplicaCommand,
}
#[derive(Subcommand)]
enum ReplicaCommand {
    /// Sign in to a hub and copy every scope you belong to into an empty
    /// data folder. The password comes from ZEALOT_HUB_PASSWORD or a prompt.
    Init {
        #[arg(long)]
        hub: String,
        #[arg(long)]
        username: String,
        /// This device's name on the hub (default: the host name).
        #[arg(long)]
        device: Option<String>,
        /// Where hub keys are kept: keychain, or file for tests and demos.
        #[arg(long, default_value = "keychain")]
        key_store: String,
    },
    /// Keep the hub key of another local user (an agent), issued on the hub
    /// for this device, so their edits push under their own key.
    AddKey {
        #[arg(long)]
        username: String,
        #[arg(long)]
        key: String,
    },
    /// Make a local token for a user of this database.
    Token {
        #[arg(long)]
        username: String,
        #[arg(long, default_value = "local")]
        device: String,
    },
    /// Show the hub, device and which users have a key.
    Status,
    /// Download every media file (on), or only files when opened (off).
    KeepAllMedia {
        #[arg(value_parser = ["on", "off"])]
        setting: String,
    },
    /// The hub is lost: make this replica's data the new hub. Run it on a
    /// copy of the data folder on the new server. Sets USERNAME's password
    /// (ZEALOT_HUB_PASSWORD or a prompt).
    Promote {
        #[arg(long)]
        username: String,
    },
    /// Move this replica to a promoted hub: sign in again, keep what it
    /// made offline, and re-send what the new hub lacks. Stop the daemon
    /// first.
    Repoint {
        #[arg(long)]
        hub: String,
    },
}
#[derive(Args)]
struct Backup {
    #[command(subcommand)]
    command: BackupCommand,
}
#[derive(Subcommand)]
enum BackupCommand {
    Create {
        #[arg(long)]
        destination: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    Verify {
        bundle: PathBuf,
        #[arg(long)]
        json: bool,
    },
    Status {
        #[arg(long)]
        destination: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}
#[derive(Args)]
struct Restore {
    bundle: PathBuf,
    #[arg(long)]
    force: bool,
    #[arg(long)]
    json: bool,
}

#[tokio::main]
async fn main() -> Result<(), String> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let cli = Cli::parse();
    let config = match cli.command {
        None => ZealotConfig::load_from_env(),
        Some(Command::Local(l)) => {
            let config = local_mode(l.dir)?;
            match l.command {
                Some(LocalCommand::Init { username }) => {
                    return local::init_standalone(&config, &username).await;
                }
                Some(LocalCommand::Join {
                    hub,
                    username,
                    device,
                    key_store,
                    maps,
                    local_user,
                }) => {
                    return local::join(
                        &config,
                        local::Join {
                            hub,
                            username,
                            device: device.unwrap_or_else(host_name),
                            key_store,
                            maps,
                            local_user,
                        },
                    )
                    .await;
                }
                None => {}
            }
            config
        }
        Some(Command::Replica(r)) => {
            let config = local_mode(r.dir)?;
            return match r.command {
                ReplicaCommand::Init {
                    hub,
                    username,
                    device,
                    key_store,
                } => {
                    local::init(
                        &config,
                        local::Init {
                            hub,
                            username,
                            device: device.unwrap_or_else(host_name),
                            key_store,
                        },
                    )
                    .await
                }
                ReplicaCommand::AddKey { username, key } => {
                    local::add_key(&config, &username, &key).await
                }
                ReplicaCommand::Token { username, device } => {
                    local::token(&config, &username, &device).await
                }
                ReplicaCommand::Status => local::status(&config),
                ReplicaCommand::KeepAllMedia { setting } => {
                    local::keep_all_media(&config, setting == "on")
                }
                ReplicaCommand::Promote { username } => local::promote(&config, &username).await,
                ReplicaCommand::Repoint { hub } => local::repoint(&config, &hub).await,
            };
        }
        Some(Command::User(u)) => {
            let config = match u.data_dir {
                Some(dir) => local_mode(DataDir {
                    data_dir: Some(dir),
                    port: None,
                })?,
                None => ZealotConfig::load_from_env(),
            };
            return match u.command {
                UserCommand::SetPassword { username } => {
                    local::user_set_password(&config, &username).await
                }
            };
        }
        Some(command) => return operator(command, &ZealotConfig::load_from_env()),
    };
    // This happens before get_repo_from_config, whose successful connection applies migrations.
    if config.backup_enabled && source_exists(&config) {
        backup::create(&config, None, "pre-start")
            .map_err(|e| format!("pre-start backup failed; migrations were not run: {e}"))?;
    }
    let repos = get_repo_from_config(&config)
        .await
        .map_err(|e| format!("Failed to connect to database: {}", e))?;

    // Build services once with a noop runner to resolve the circular dependency
    // (LuaRuleRunner needs ZealotServices; ZealotServices needs a rule_runner port).
    let bootstrap_ports = ZealotPorts {
        media: Arc::new(MediaFilesystemPort::new(&config)),
        password: Arc::new(BcryptPasswordPort::new()),
        events: Arc::new(NoopEventPort),
        rule_runner: Arc::new(NoopRuleRunner),
    };
    let services = Arc::new(ZealotServices::new(bootstrap_ports.clone(), repos.clone()));

    let (tx, mut rx) = tokio::sync::broadcast::channel::<ZealotEvent>(256);

    let ports = ZealotPorts {
        events: Arc::new(BroadcastEventPort::new(tx)),
        rule_runner: Arc::new(LuaRuleRunner::new(Arc::new(repos.clone()), services)),
        ..bootstrap_ports
    };

    let state = AppState::new(repos, ports);

    zealot_app::scheduler::start(state.clone());
    if let Some((path, replica)) = local::replica_config(&config)? {
        let hub = replica.hub(&path)?;
        state.services.sync.set_hub(&replica.hub_url, Arc::new(hub));
        state
            .services
            .sync
            .set_keep_all_media(replica.keep_all_media);
        start_sync_loop(state.services.sync.clone(), config.sync_interval_secs);
        tracing::info!(hub = %replica.hub_url, device = %replica.device, "replica of hub");
    } else {
        // The hub (or a standalone install) lists files from before the
        // manifest, or copied in by hand.
        let sync = state.services.sync.clone();
        tokio::spawn(async move {
            match tokio::task::block_in_place(|| sync.scan_all_media()) {
                Ok(0) => {}
                Ok(n) => {
                    tracing::info!(changed = n, "media manifest updated from the media folder")
                }
                Err(err) => tracing::error!(%err, "media scan failed"),
            }
        });
    }
    if config.backup_enabled {
        start_backup_schedule(config.clone());
    }

    let event_runner = state.ports.rule_runner.clone();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    event_runner.run_event_rules(event).await;
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!("Event loop lagged, skipped {n} events");
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    zealot_api::http::run_http(state, config).await
}

fn operator(command: Command, config: &ZealotConfig) -> Result<(), String> {
    match command {
        Command::Backup(Backup {
            command: BackupCommand::Create { destination, json },
        }) => {
            let bundle = backup::create(config, destination.as_deref(), "manual")?;
            output(json, serde_json::json!({"bundle":bundle,"verified":true}));
        }
        Command::Backup(Backup {
            command: BackupCommand::Verify { bundle, json },
        }) => {
            backup::verify(config, &bundle)?;
            output(json, serde_json::json!({"bundle":bundle,"verified":true}));
        }
        Command::Backup(Backup {
            command: BackupCommand::Status { destination, json },
        }) => {
            let status = backup::status(config, destination.as_deref())?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&status).map_err(|e| e.to_string())?
                );
            } else {
                println!("{} backup bundle(s)", status.bundles.len());
                if let Some(last) = status.latest {
                    println!("latest: {} ({})", last.outcome, last.time)
                }
            }
        }
        Command::Local(_) | Command::Replica(_) | Command::User(_) => {
            unreachable!("handled in main")
        }
        Command::Restore(r) => {
            backup::restore(config, &r.bundle, r.force)?;
            output(
                r.json,
                serde_json::json!({"bundle":r.bundle,"restored":true}),
            );
        }
    };
    Ok(())
}
fn output(json: bool, value: serde_json::Value) {
    if json {
        println!("{}", value)
    } else {
        println!("{}", value)
    }
}
fn source_exists(c: &ZealotConfig) -> bool {
    c.database == "postgres"
        || (c.database == "sqlite" && std::path::Path::new(&c.db_filename).exists())
}
fn start_backup_schedule(config: ZealotConfig) {
    use croner::Cron;
    let Ok(cron) = Cron::new(&config.backup_schedule).parse() else {
        tracing::error!(schedule=%config.backup_schedule,"invalid BACKUP_SCHEDULE; scheduled backups disabled");
        return;
    };
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(30));
        let mut last_minute = None;
        loop {
            timer.tick().await;
            let now = chrono::Utc::now();
            let minute = now.format("%Y%m%d%H%M").to_string();
            if last_minute.as_ref() == Some(&minute)
                || !cron.is_time_matching(&now).unwrap_or(false)
            {
                continue;
            }
            last_minute = Some(minute);
            let c = config.clone();
            match tokio::task::spawn_blocking(move || backup::create(&c, None, "scheduled")).await {
                Ok(Ok(_)) => tracing::info!("scheduled backup completed"),
                Ok(Err(e)) => tracing::error!(error=%e,"scheduled backup failed"),
                Err(e) => tracing::error!(error=%e,"scheduled backup task failed"),
            }
        }
    });
}

fn local_mode(dir: DataDir) -> Result<ZealotConfig, String> {
    let data = dir.data_dir.unwrap_or_else(local::default_data_dir);
    std::fs::create_dir_all(&data).map_err(|e| format!("{}: {e}", data.display()))?;
    Ok(local::local_config(&data, dir.port))
}

fn host_name() -> String {
    std::process::Command::new("hostname")
        .arg("-s")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "laptop".into())
}

/// Push and pull every few seconds while the hub answers (Design §4
/// "When"). Offline, each try fails quietly and the next one retries.
fn start_sync_loop(sync: Arc<zealot_app::services::sync::SyncService>, every_secs: u64) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(every_secs.max(1)));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut was_ok = true;
        loop {
            timer.tick().await;
            let result = tokio::task::block_in_place(|| sync.sync_configured());
            match result {
                Ok(report) => {
                    if !was_ok {
                        tracing::info!("sync with the hub works again");
                    }
                    if report.pushed + report.pulled > 0 {
                        tracing::info!(?report, "synced");
                    }
                    was_ok = true;
                }
                Err(err) => {
                    if was_ok {
                        tracing::warn!(error = %err, "sync with the hub failed; retrying");
                    }
                    was_ok = false;
                }
            }
        }
    });
}
