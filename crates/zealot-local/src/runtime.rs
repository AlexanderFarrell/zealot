//! Build the app on the database and start its background tasks.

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

use crate::{hub_loader::HubLoader, sync_loop::start_sync_loop};

/// The app, and the receiver of its events for the rule event loop.
pub type Built = (AppState, tokio::sync::broadcast::Receiver<ZealotEvent>);

/// Connect to the database (which migrates it) and build the app with
/// rules and events. A host that keeps backups takes one first.
pub async fn build_state(config: &ZealotConfig) -> Result<Built, String> {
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

/// The scheduler, sync (on a replica) and the rule event loop. Backups are
/// the host's to schedule. Needs a multi-threaded Tokio runtime.
pub fn start_tasks(
    state: &AppState,
    mut rx: tokio::sync::broadcast::Receiver<ZealotEvent>,
    config: &ZealotConfig,
    replica: Option<HubLoader>,
) {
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
}
