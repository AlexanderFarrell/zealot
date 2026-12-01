//! The replica run inside an app's own process (Spec R2: "on the phone,
//! the app hosts the equivalent of the daemon in-process"; Z-E17-010).
//!
//! [`EmbeddedReplica`] owns one data folder. Once the folder is a replica
//! (after [`EmbeddedReplica::connect`]), [`EmbeddedReplica::start`] builds
//! the app on it, starts the sync loop, and serves the HTTP API on a free
//! localhost port. The app's screens call that port with a local token,
//! exactly as desktop clients call the daemon (research option A).
//!
//! Mobile systems suspend an app soon after it leaves the screen, and iOS
//! may reclaim a suspended app's listening socket. So the host calls
//! [`EmbeddedReplica::resume`] when the app comes back, which serves again
//! (on a new port if needed) and asks for a pull, and
//! [`EmbeddedReplica::push_now`] when it leaves, to push pending edits in
//! the few seconds the system allows.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use tokio::{sync::Mutex, task::JoinHandle};
use zealot_app::{app::AppState, config::ZealotConfig};

use crate::{
    config::{local_config, replica_config},
    hub_loader::HubLoader,
    replica::{ReplicaSetup, init_replica, local_token},
    runtime::{build_state, start_tasks},
};

/// The file, in the data folder, that keeps the app's local token. The
/// token only opens this device's own localhost server, and the folder is
/// the app's private storage; the hub key, which matters more, stays in
/// the key store.
const TOKEN_FILE: &str = "app-token";

/// The device name local tokens are made under, in the replica's history.
const TOKEN_DEVICE: &str = "app";

/// What the app's screens need to reach the local replica.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Session {
    /// The local server, such as `http://127.0.0.1:52011`.
    pub url: String,
    /// A local token for the person who set the replica up.
    pub token: String,
    /// The hub this replica syncs with.
    pub hub_url: String,
}

/// A replica served from inside the app's process.
pub struct EmbeddedReplica {
    dir: PathBuf,
    config: ZealotConfig,
    running: Mutex<Option<Running>>,
}

/// The built app and its HTTP server.
struct Running {
    state: AppState,
    port: u16,
    server: JoinHandle<()>,
}

impl EmbeddedReplica {
    /// A replica host for the data folder `dir` (created if missing). The
    /// folder keeps SQLite, media and replica config, as on the desktop.
    pub fn new(dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut config = local_config(dir, Some(0));
        // A phone keeps no backups of its own: the hub is the backup.
        config.backup_enabled = false;
        Ok(Self {
            dir: dir.to_path_buf(),
            config,
            running: Mutex::new(None),
        })
    }

    /// Whether the folder is set up as a replica of a hub.
    pub fn is_replica(&self) -> Result<bool, String> {
        Ok(replica_config(&self.config)?.is_some())
    }

    /// Start serving the replica if the folder is one: build the app
    /// (migrating the database), start the sync loop and the HTTP server.
    /// `None` when the folder isn't a replica yet. Calling it again while
    /// serving returns the same session.
    pub async fn start(&self) -> Result<Option<Session>, String> {
        let Some((path, replica)) = replica_config(&self.config)? else {
            return Ok(None);
        };
        let mut running = self.running.lock().await;
        if running.is_none() {
            let (state, rx) = build_state(&self.config).await?;
            state
                .services
                .sync
                .set_data_dir(&self.dir.to_string_lossy());
            start_tasks(&state, rx, &self.config, Some(HubLoader::new(path)));
            let (port, server) = serve(&state, 0).await?;
            tracing::info!(port, folder = %self.dir.display(), "embedded replica serving");
            *running = Some(Running {
                state,
                port,
                server,
            });
        }
        let run = running.as_ref().expect("started above");
        let token = self.token(&run.state, &replica.users).await?;
        Ok(Some(Session {
            url: url_for(run.port),
            token,
            hub_url: replica.hub_url,
        }))
    }

    /// Make this empty folder a replica of a hub (sign in, keep the device
    /// key, take a snapshot of every scope the person belongs to), then
    /// start serving it.
    pub async fn connect(&self, setup: ReplicaSetup) -> Result<Session, String> {
        if self.is_replica()? {
            return Err("this app is already connected to a hub".into());
        }
        let done = init_replica(&self.config, setup).await?;
        write_token(&self.dir, &done.local_token)?;
        self.start()
            .await?
            .ok_or_else(|| "the replica was set up but can't be read back".into())
    }

    /// The app is back on screen: serve again if the system closed the
    /// server's socket (on a new port when the old one is gone), and ask for
    /// a pull. Returns the session, whose `url` may have changed.
    pub async fn resume(&self) -> Result<Option<Session>, String> {
        {
            let mut running = self.running.lock().await;
            if let Some(run) = running.as_mut() {
                if run.server.is_finished() || !answers(run.port).await {
                    tracing::info!(port = run.port, "local server socket gone; serving again");
                    run.server.abort();
                    let (port, server) = match serve(&run.state, run.port).await {
                        Ok(served) => served,
                        Err(_) => serve(&run.state, 0).await?,
                    };
                    run.port = port;
                    run.server = server;
                }
                run.state.services.sync.request_pull();
            }
        }
        self.start().await
    }

    /// The app is leaving the screen: push pending edits now, while the
    /// system still lets the app run. Errors are logged; the sync loop
    /// retries on the next resume.
    pub async fn push_now(&self) {
        let sync = match self.running.lock().await.as_ref() {
            Some(run) => Arc::clone(&run.state.services.sync),
            None => return,
        };
        let result = tokio::task::spawn_blocking(move || {
            if sync.is_paused() || sync.pending().map(|p| p.change_sets).unwrap_or(0) == 0 {
                return Ok(None);
            }
            sync.sync_scheduled(true).map(Some)
        })
        .await;
        match result {
            Ok(Ok(Some(report))) => tracing::info!(?report, "pushed on leaving"),
            Ok(Ok(None)) => {}
            Ok(Err(err)) => tracing::warn!(error = %err, "push on leaving failed"),
            Err(err) => tracing::warn!(error = %err, "push on leaving stopped"),
        }
    }

    /// The local token for the person who set the replica up: the kept one,
    /// or a new one when it's missing or no longer valid.
    async fn token(
        &self,
        state: &AppState,
        users: &[zealot_api::hub_client::ReplicaUser],
    ) -> Result<String, String> {
        if let Some(token) = read_token(&self.dir)
            && state.services.auth.authenticate_api_key(&token).await.is_ok()
        {
            return Ok(token);
        }
        let person = users
            .first()
            .ok_or("the replica config lists no user")?;
        let token = local_token(&state.services, &person.username, TOKEN_DEVICE)?;
        write_token(&self.dir, &token)?;
        Ok(token)
    }
}

/// Serve the API on 127.0.0.1:`port` (0 for any free port).
async fn serve(state: &AppState, port: u16) -> Result<(u16, JoinHandle<()>), String> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|e| format!("can't listen on localhost: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| e.to_string())?
        .port();
    let state = state.clone();
    let server = tokio::spawn(async move {
        if let Err(err) = zealot_api::http::serve(listener, state).await {
            tracing::error!(%err, "local server stopped");
        }
    });
    Ok((port, server))
}

/// Whether something answers on the local port.
async fn answers(port: u16) -> bool {
    tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .is_ok()
}

fn url_for(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

fn read_token(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join(TOKEN_FILE))
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

fn write_token(dir: &Path, token: &str) -> Result<(), String> {
    let path = dir.join(TOKEN_FILE);
    std::fs::write(&path, token).map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}
