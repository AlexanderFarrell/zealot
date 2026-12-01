//! The sync loop: push and pull with the hub on the schedule.

use std::sync::Arc;

use crate::hub_loader::HubLoader;

/// The sync loop (Z-E17-013 R12): every `tick_secs` it checks locally what
/// is pending and asks the schedule whether a push or pull is due. Only
/// then does it read the hub keys (R4a) and talk to the hub.
pub fn start_sync_loop(
    sync: Arc<zealot_app::services::sync::SyncService>,
    mut hub: HubLoader,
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
        hub.attach(&sync);
        let mut was_paused = false;
        loop {
            timer.tick().await;
            tokio::task::block_in_place(|| hub.refresh_paused(&sync));
            // Paused (Z-E17-024): nothing talks to the hub, nudges included.
            if sync.is_paused() {
                if !was_paused {
                    tracing::info!("sync paused");
                }
                was_paused = true;
                sync.take_pull_request();
                continue;
            }
            if was_paused {
                tracing::info!("sync resumed");
                was_paused = false;
                schedule.resume();
            }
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
