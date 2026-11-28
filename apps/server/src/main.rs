mod backup;
mod clients;
mod daemon;
mod local;
mod service;

use clap::{Args, Parser, Subcommand};
use daemon::{DaemonInfo, Exit, FolderLock, ServiceExit};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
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
    version = daemon::VERSION,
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
    /// Run this machine's daemon as a per-user service: a systemd user unit
    /// on Linux, a LaunchAgent on macOS.
    Service(Service),
}
#[derive(Args)]
struct Service {
    /// The service's name: `zealot` (default), or e.g. `zealot-dev`.
    #[arg(long, global = true)]
    name: Option<String>,
    /// Its data folder (default: the OS app data folder, `<name>` inside it).
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    /// Its port (default 8457 for `zealot`, 8458 for `zealot-dev`).
    #[arg(long, global = true)]
    port: Option<i32>,
    #[command(subcommand)]
    command: ServiceCommand,
}
#[derive(Subcommand)]
enum ServiceCommand {
    /// Install the service, or update it, and (re)start it. It starts at
    /// login, restarts after a crash, and runs this binary. It also connects
    /// this machine's clients: a local token, the desktop app's copy, and a
    /// `local` profile the CLI, TUI and MCP use by default.
    Install {
        /// Leave the clients alone.
        #[arg(long)]
        no_clients: bool,
        /// Connect the clients as this person (default: the folder's own).
        #[arg(long)]
        username: Option<String>,
        /// Name for the old default profile when it points at a hub
        /// (default `hub`).
        #[arg(long)]
        hub_profile: Option<String>,
    },
    /// Stop and remove the service. The data folder is untouched.
    Uninstall,
    Start,
    Stop,
    Restart,
    /// Installed or not, running or not, pid, port and the last exit.
    Status,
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
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let serving_local = matches!(
        &cli.command,
        Some(Command::Local(Local { command: None, .. }))
    );
    if !serving_local {
        tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .init();
    }
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(exit) => {
            eprintln!("{}", exit.message);
            if exit.code == daemon::EXIT_NO_RESTART
                && std::env::var("ZEALOT_SERVICE_MANAGER").as_deref() == Ok("launchd")
            {
                // launchd can't skip one exit code; a clean exit keeps it
                // from restarting us (see service.rs).
                return ExitCode::SUCCESS;
            }
            ExitCode::from(exit.code)
        }
    }
}

async fn run(cli: Cli) -> Result<(), Exit> {
    zealot_api::http::set_build(daemon::VERSION, daemon::COMMIT);
    let config = match cli.command {
        None => ZealotConfig::load_from_env(),
        Some(Command::Local(l)) => {
            let config = local_mode(l.dir)?;
            let dir = daemon::data_dir_of(&config.db_filename);
            match l.command {
                Some(LocalCommand::Init { username }) => {
                    let _lock = FolderLock::for_rewrite(&dir)?;
                    return Ok(local::init_standalone(&config, &username).await?);
                }
                Some(LocalCommand::Join {
                    hub,
                    username,
                    device,
                    key_store,
                    maps,
                    local_user,
                }) => {
                    let _lock = FolderLock::for_rewrite(&dir)?;
                    return Ok(local::join(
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
                    .await?);
                }
                None => return serve_local(config, dir).await,
            }
        }
        Some(Command::Replica(r)) => {
            let config = local_mode(r.dir)?;
            let dir = daemon::data_dir_of(&config.db_filename);
            return Ok(match r.command {
                ReplicaCommand::Init {
                    hub,
                    username,
                    device,
                    key_store,
                } => {
                    let _lock = FolderLock::for_rewrite(&dir)?;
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
                // Allowed while the daemon runs; it picks the change up
                // before its next sync.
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
                ReplicaCommand::Promote { username } => {
                    let _lock = FolderLock::for_rewrite(&dir)?;
                    local::promote(&config, &username).await
                }
                ReplicaCommand::Repoint { hub } => {
                    let _lock = FolderLock::for_rewrite(&dir)?;
                    local::repoint(&config, &hub).await
                }
            }?);
        }
        Some(Command::User(u)) => {
            let (config, _lock) = match u.data_dir {
                Some(dir) => {
                    let config = local_mode(DataDir {
                        data_dir: Some(dir),
                        port: None,
                    })?;
                    let lock = FolderLock::for_rewrite(&daemon::data_dir_of(&config.db_filename))?;
                    (config, Some(lock))
                }
                None => (ZealotConfig::load_from_env(), None),
            };
            return Ok(match u.command {
                UserCommand::SetPassword { username } => {
                    local::user_set_password(&config, &username).await
                }
            }?);
        }
        Some(Command::Service(s)) => return Ok(service_command(s).await?),
        Some(command) => return Ok(operator(command, &ZealotConfig::load_from_env())?),
    };

    // The hub (or a server run from the environment).
    let (state, rx) = build_state(&config).await?;
    start_tasks(&state, rx, &config, None)?;
    Ok(zealot_api::http::run_http(state, config).await?)
}

/// The local daemon (Z-E17-013 R3, R4): lock the folder, back up and
/// migrate, bind the port, then say who we are in `daemon.json`. A second
/// daemon on the folder, or a taken port, exits with code 78 so the service
/// doesn't restart it.
async fn serve_local(config: ZealotConfig, dir: PathBuf) -> Result<(), Exit> {
    init_daemon_log(&dir);
    let service_run = std::env::var("ZEALOT_SERVICE").is_ok();
    let stop = |exit: Exit| {
        if service_run && exit.code == daemon::EXIT_NO_RESTART {
            ServiceExit::record(&dir, exit.code, &exit.message);
        }
        tracing::error!(code = exit.code, "{}", exit.message);
        exit
    };
    let _lock = FolderLock::for_daemon(&dir).map_err(stop)?;
    let (state, rx) = build_state(&config).await?;
    let address = config.get_host_port();
    let listener = match tokio::net::TcpListener::bind(&address).await {
        Ok(listener) => listener,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            return Err(stop(Exit::no_restart(format!(
                "port {} is taken by another program; free it, or serve this folder on \
                 another port with --port",
                config.port
            ))));
        }
        Err(e) => return Err(Exit::from(format!("can't listen at {address}: {e}"))),
    };
    DaemonInfo {
        pid: std::process::id(),
        port: config.port,
        version: daemon::VERSION.into(),
        started_at: chrono::Utc::now().to_rfc3339(),
    }
    .write(&dir)?;
    if service_run {
        ServiceExit::clear(&dir);
    }
    state.services.sync.set_data_dir(&dir.to_string_lossy());
    let replica = local::replica_config(&config)?.map(|(path, _)| local::HubLoader::new(path));
    start_tasks(&state, rx, &config, replica)?;
    tracing::info!(version = daemon::VERSION, folder = %dir.display(), port = config.port, "zealot daemon serving");
    Ok(zealot_api::http::serve(listener, state).await?)
}

/// The daemon logs to `logs/server.log` in its folder, rotated at 10 MB
/// keeping 3 files (R5), and to the terminal too when run by hand.
fn init_daemon_log(dir: &Path) {
    use std::io::IsTerminal;
    use tracing_subscriber::fmt::writer::MakeWriterExt;
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,tower_http=warn"));
    let log = daemon::RotatingLog::open(
        dir.join("logs").join("server.log"),
        daemon::RotatingLog::MAX_BYTES,
        daemon::RotatingLog::KEEP,
    );
    match log {
        Ok(log) => {
            let file = std::sync::Mutex::new(log);
            let builder = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false);
            if std::io::stderr().is_terminal() {
                builder.with_writer(file.and(std::io::stderr)).init();
            } else {
                builder.with_writer(file).init();
            }
        }
        Err(e) => {
            tracing_subscriber::fmt().with_env_filter(filter).init();
            tracing::warn!(error = %e, "can't open logs/server.log; logging to stderr");
        }
    }
}

type Built = (AppState, tokio::sync::broadcast::Receiver<ZealotEvent>);

/// Back up, connect (which migrates), and build the app.
async fn build_state(config: &ZealotConfig) -> Result<Built, String> {
    // This happens before get_repo_from_config, whose successful connection applies migrations.
    if config.backup_enabled && source_exists(config) {
        backup::create(config, None, "pre-start")
            .map_err(|e| format!("pre-start backup failed; migrations were not run: {e}"))?;
    }
    let repos = get_repo_from_config(config)
        .await
        .map_err(|e| format!("Failed to connect to database: {}", e))?;

    // Build services once with a noop runner to resolve the circular dependency
    // (LuaRuleRunner needs ZealotServices; ZealotServices needs a rule_runner port).
    let bootstrap_ports = ZealotPorts {
        media: Arc::new(MediaFilesystemPort::new(config)),
        password: Arc::new(BcryptPasswordPort::new()),
        events: Arc::new(NoopEventPort),
        rule_runner: Arc::new(NoopRuleRunner),
    };
    let services = Arc::new(ZealotServices::new(bootstrap_ports.clone(), repos.clone()));

    let (tx, rx) = tokio::sync::broadcast::channel::<ZealotEvent>(256);

    let ports = ZealotPorts {
        events: Arc::new(BroadcastEventPort::new(tx)),
        rule_runner: Arc::new(LuaRuleRunner::new(Arc::new(repos.clone()), services)),
        ..bootstrap_ports
    };

    Ok((AppState::new(repos, ports), rx))
}

/// The scheduler, sync (on a replica), backups and the rule event loop.
fn start_tasks(
    state: &AppState,
    mut rx: tokio::sync::broadcast::Receiver<ZealotEvent>,
    config: &ZealotConfig,
    replica: Option<local::HubLoader>,
) -> Result<(), String> {
    zealot_app::scheduler::start(state.clone());
    if let Some(hub) = replica {
        tracing::info!("replica of a hub; syncing on the schedule");
        start_sync_loop(state.services.sync.clone(), hub, config.sync_interval_secs);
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
    Ok(())
}

async fn service_command(s: Service) -> Result<(), String> {
    let name = s
        .name
        .clone()
        .unwrap_or_else(|| service::DEFAULT_NAME.into());
    let dir = || service::data_dir_for(&name, s.data_dir.clone());
    match s.command {
        ServiceCommand::Install {
            no_clients,
            username,
            hub_profile,
        } => {
            let spec = service::Spec::resolve(s.name, s.data_dir, s.port)?;
            service::ensure_set_up(&spec)?;
            if !no_clients {
                let config = local::local_config(&spec.data_dir, Some(spec.port));
                let connected = clients::connect(
                    &config,
                    &spec,
                    clients::Options {
                        username,
                        hub_profile,
                    },
                )
                .await?;
                println!(
                    "clients connect as {} through profile {:?}",
                    connected.username, connected.profile
                );
                for note in connected.notes {
                    println!("  {note}");
                }
            }
            let file = service::install(&spec)?;
            println!(
                "installed {} ({}) for {} on port {}",
                file.name,
                file.manager,
                file.data_dir.display(),
                file.port
            );
            println!("it runs {}", file.binary.display());
        }
        ServiceCommand::Uninstall => {
            let file = service::uninstall(&dir())?;
            println!(
                "removed {}; the data in {} is untouched",
                file.name,
                file.data_dir.display()
            );
        }
        ServiceCommand::Start => {
            service::control(&dir(), service::Action::Start)?;
            println!("started {name}");
        }
        ServiceCommand::Stop => {
            service::control(&dir(), service::Action::Stop)?;
            println!("stopped {name}");
        }
        ServiceCommand::Restart => {
            service::control(&dir(), service::Action::Restart)?;
            println!("restarted {name}");
        }
        ServiceCommand::Status => println!("{}", service::status(&dir())?),
    }
    Ok(())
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
        Command::Local(_) | Command::Replica(_) | Command::User(_) | Command::Service(_) => {
            unreachable!("handled in main")
        }
        Command::Restore(r) => {
            let _lock = if config.database == "sqlite" {
                Some(
                    FolderLock::for_rewrite(&daemon::data_dir_of(&config.db_filename))
                        .map_err(|e| e.message)?,
                )
            } else {
                None
            };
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

/// The sync loop (Z-E17-013 R12): every `tick_secs` it checks locally what
/// is pending and asks the schedule whether a push or pull is due. Only
/// then does it read the hub keys (R4a) and talk to the hub.
fn start_sync_loop(
    sync: Arc<zealot_app::services::sync::SyncService>,
    mut hub: local::HubLoader,
    tick_secs: u64,
) {
    use zealot_app::services::sync::{HubError, SyncError};
    use zealot_app::services::sync_schedule::{Outcome, Pending, Schedule};
    let pending_now = |sync: &zealot_app::services::sync::SyncService| {
        sync.pending().map(|p| Pending {
            change_sets: p.change_sets,
            last_edit: p.last_edit,
        })
    };
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(tick_secs.max(1)));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut schedule = Schedule::new();
        let mut was_ok = true;
        loop {
            timer.tick().await;
            let now = chrono::Utc::now().timestamp_millis();
            let pending = match tokio::task::block_in_place(|| pending_now(&sync)) {
                Ok(p) => p,
                Err(err) => {
                    tracing::error!(%err, "can't read pending changes");
                    continue;
                }
            };
            if sync.take_pull_request() {
                schedule.request_pull();
            }
            if let Some(run) = schedule.tick(now, pending) {
                let outcome = if !tokio::task::block_in_place(|| hub.refresh(&sync)) {
                    Outcome::Failed
                } else {
                    match tokio::task::block_in_place(|| sync.sync_scheduled(run.push)) {
                        Ok(report) => {
                            if !was_ok {
                                tracing::info!("sync with the hub works again");
                            }
                            if report.pushed + report.pulled > 0 {
                                tracing::info!(?report, "synced");
                            }
                            was_ok = true;
                            Outcome::Ok {
                                moved: report.pushed + report.pulled > 0,
                            }
                        }
                        Err(err) => {
                            if was_ok {
                                tracing::warn!(error = %err, "sync with the hub failed; backing off");
                            }
                            was_ok = false;
                            match err {
                                SyncError::Hub(HubError::Unauthorized(_)) => Outcome::Unauthorized,
                                _ => Outcome::Failed,
                            }
                        }
                    }
                };
                schedule.record(now, run, pending, outcome);
            }
            let pending = tokio::task::block_in_place(|| pending_now(&sync)).unwrap_or(pending);
            sync.set_schedule(
                schedule.next_at(pending),
                schedule.backoff_secs(),
                schedule.auth_failed(),
            );
        }
    });
}
