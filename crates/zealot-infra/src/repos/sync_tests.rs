//! Z-E17-006: push, pull, per-field merge and conflicts between a hub and a
//! replica (Spec S1, S2, S7, R15–R17).
//!
//! The replica starts as an empty install bootstrapped from a snapshot of
//! the hub (Z-E17-007); the hub client calls the hub's service directly
//! instead of over HTTP.

use std::{collections::HashMap, sync::Arc};

use serde_json::{Value, json};
use zealot_app::{
    change_set::ChangeOptions,
    join::{JoinRequest, JoinResponse},
    repos::sync::IdLease,
    repos::{
        ZealotRepos,
        revision::{Revision, SyncTable},
        sync::{LEASE_SIZE, NodeRole},
    },
    services::{
        ZealotServices,
        sync::{HubError, HubPort, SyncError, SyncReport},
    },
    sync::{
        ChangeSetOutcome, PullPage, PushResult, ScopeSnapshot, WireChangeSet, WireRevision,
        WireScope,
    },
};
use zealot_domain::{
    account::Account, common::email::Email, common::id::Id, item::UpdateItemDto, scope::ScopeRole,
    time_block::CreateTimeBlockDto,
};

use super::revision_tests::{
    Engine, RecordingEvents, account, add_item, block, id, postgres, services, sqlite, sqlite_empty,
};

const DEVICE: &str = "laptop";

fn svc(repos: &ZealotRepos) -> ZealotServices {
    services(repos.clone(), Arc::new(RecordingEvents::default()))
}

fn viewer() -> Account {
    Account {
        account_id: id(2),
        username: "guest".into(),
        email: Email::try_from("g@example.com".to_string()).unwrap(),
        ..account()
    }
}

/// The hub as a replica's daemon sees it: a key per user it holds one for.
#[derive(Clone)]
struct LocalHub {
    hub: ZealotServices,
    keys: HashMap<i64, Account>,
    /// The device whose key this is.
    device: &'static str,
}

impl HubPort for LocalHub {
    fn push(
        &self,
        account_id: i64,
        change_sets: &[WireChangeSet],
    ) -> Result<Vec<PushResult>, HubError> {
        let account = self
            .keys
            .get(&account_id)
            .ok_or(HubError::NoKey(account_id))?;
        self.hub
            .sync
            .push(account, Some(self.device), change_sets.to_vec())
            .map_err(|e| HubError::Refused(e.to_string()))
    }

    fn pull(&self, scope_id: i64, after: i64, limit: i64) -> Result<PullPage, HubError> {
        self.hub
            .sync
            .pull(&account(), scope_id, after, limit)
            .map_err(|e| HubError::Refused(e.to_string()))
    }

    fn scopes(&self) -> Result<Vec<WireScope>, HubError> {
        self.hub
            .sync
            .scopes_for(&account())
            .map_err(|e| HubError::Refused(e.to_string()))
    }

    fn snapshot(&self, scope_id: i64) -> Result<ScopeSnapshot, HubError> {
        self.hub
            .sync
            .snapshot(&account(), scope_id)
            .map_err(|e| HubError::Refused(e.to_string()))
    }

    fn media_get(&self, media_id: i64) -> Result<Vec<u8>, HubError> {
        self.hub
            .sync
            .media_bytes(&account(), media_id)
            .map_err(|e| HubError::Refused(e.to_string()))
    }

    fn media_put(&self, media_id: i64, bytes: &[u8]) -> Result<(), HubError> {
        self.hub
            .sync
            .store_media_bytes(&account(), media_id, bytes)
            .map_err(|e| HubError::Refused(e.to_string()))
    }

    fn media_missing(&self) -> Result<Vec<i64>, HubError> {
        self.hub
            .sync
            .missing_media(&account())
            .map_err(|e| HubError::Refused(e.to_string()))
    }

    fn claim(&self, ranges: &[(i64, i64)]) -> Result<(), HubError> {
        self.hub
            .sync
            .claim_ids(&account(), Some(self.device), ranges)
            .map(|_| ())
            .map_err(|e| HubError::Refused(e.to_string()))
    }

    fn join(&self, request: &JoinRequest) -> Result<JoinResponse, HubError> {
        self.hub
            .sync
            .join(&account(), Some(self.device), request.clone())
            .map_err(|e| HubError::Refused(e.to_string()))
    }

    fn lease(&self) -> Result<IdLease, HubError> {
        self.hub
            .sync
            .issue_lease(&account(), Some(self.device))
            .map_err(|e| HubError::Refused(e.to_string()))
    }
}

struct Pair {
    hub_engine: Engine,
    replica_engine: Engine,
    hub: ZealotServices,
    replica: ZealotServices,
    replica_repos: ZealotRepos,
    link: LocalHub,
}

impl Pair {
    fn sync(&self) -> SyncReport {
        self.replica.sync.sync_now(&self.link).unwrap()
    }

    fn without_key(&self, account_id: i64) -> LocalHub {
        let mut keys = self.link.keys.clone();
        keys.remove(&account_id);
        LocalHub {
            hub: self.hub.clone(),
            keys,
            device: DEVICE,
        }
    }
}

const GUEST: &str = "INSERT INTO account (account_id, username, email, password, kind) VALUES (2, 'guest', 'g@example.com', '', 'agent')";

/// A hub with a viewer user (2) in account 1's scope, and a replica set up
/// from an empty install by bootstrap: a lease, then a snapshot.
async fn pair(hub_engine: Engine, hub_repos: ZealotRepos) -> Pair {
    pair_with(hub_engine, hub_repos, None).await
}

/// Services whose media are files under `root`.
fn svc_media(repos: &ZealotRepos, root: &std::path::Path) -> ZealotServices {
    let mut config = zealot_app::config::ZealotConfig::load_from_env();
    config.media_path = root.to_string_lossy().into_owned();
    let ports = zealot_app::ports::ZealotPorts {
        media: Arc::new(crate::ports::media::filesystem::MediaFilesystemPort::new(
            &config,
        )),
        password: Arc::new(crate::ports::password::bcrypt_password::BcryptPasswordPort::new()),
        events: Arc::new(RecordingEvents::default()),
        rule_runner: Arc::new(zealot_app::ports::rule_runner::NoopRuleRunner),
    };
    ZealotServices::new(ports, repos.clone())
}

/// [`pair`], with the hub's and the replica's media under `media` when
/// given.
async fn pair_with(
    hub_engine: Engine,
    hub_repos: ZealotRepos,
    media: Option<&std::path::Path>,
) -> Pair {
    let make = |repos: &ZealotRepos, side: &str| match media {
        Some(root) => svc_media(repos, &root.join(side)),
        None => svc(repos),
    };
    hub_engine.exec(GUEST);
    let scope = hub_repos
        .scope
        .get_home_scope(&id(1))
        .unwrap()
        .unwrap()
        .scope_id;
    hub_repos
        .scope
        .set_member(&scope, &id(2), ScopeRole::Viewer)
        .unwrap();
    let hub = make(&hub_repos, "hub");

    let (replica_engine, replica_repos) = sqlite_empty().await;
    let replica = make(&replica_repos, "replica");
    let link = LocalHub {
        hub: hub.clone(),
        keys: HashMap::from([(1, account()), (2, viewer())]),
        device: DEVICE,
    };
    let scopes = replica.sync.bootstrap(&link).unwrap();
    assert_eq!(
        scopes.iter().map(|s| s.scope_id).collect::<Vec<_>>(),
        vec![i64::from(scope)]
    );
    let p = Pair {
        hub_engine,
        replica_engine,
        hub,
        replica,
        replica_repos,
        link,
    };
    let first = p.sync();
    assert_eq!(first.pushed, 0, "{first:?}");
    assert_eq!(
        first.pulled, 0,
        "the snapshot already holds everything: {first:?}"
    );
    p
}

fn content(svc: &ZealotServices, item: Id) -> String {
    svc.item
        .get_item_by_id(&item, &account())
        .unwrap()
        .unwrap()
        .content
}

fn title(svc: &ZealotServices, item: Id) -> String {
    svc.item
        .get_item_by_id(&item, &account())
        .unwrap()
        .unwrap()
        .title
}

fn edit(svc: &ZealotServices, item: Id, title: Option<&str>, content: Option<&str>, by: &Account) {
    svc.change_sets.close_sessions(by, None).unwrap();
    svc.item
        .update_item(
            &item,
            &UpdateItemDto {
                item_id: i64::from(item),
                title: title.map(String::from),
                content: content.map(String::from),
                attributes: None,
                links: None,
                expected_version: None,
            },
            by,
        )
        .unwrap();
    svc.change_sets.close_sessions(by, None).unwrap();
}

fn revisions(svc: &ZealotServices, item: Id) -> Vec<Revision> {
    svc.repos
        .revision
        .list_for_row(SyncTable::Item, &item)
        .unwrap()
}

fn tick() {
    std::thread::sleep(std::time::Duration::from_millis(5));
}

/// S1: offline edits on both sides land on both, nothing lost or doubled.
async fn offline_round_trip(engine: Engine, repos: ZealotRepos) {
    let note = add_item(&svc(&repos), "Note", &[]);
    let other = add_item(&svc(&repos), "Other", &[]);
    let p = pair(engine, repos).await;
    let me = account();

    // Offline: the laptop edits a note and adds a time block; the hub edits
    // a different item.
    edit(&p.replica, note, None, Some("Written on the train."), &me);
    let block_id = block(p.replica.time_block.create(
        &CreateTimeBlockDto {
            item_id: i64::from(note),
            date: "2026-11-19".into(),
            start_min: 600,
            end_min: 660,
            note: Some("offline".into()),
        },
        &me,
    ))
    .unwrap()
    .block_id;
    edit(&p.hub, other, Some("Other, renamed on the hub"), None, &me);

    let report = p.sync();
    assert_eq!(report.held, 0, "{report:?}");
    assert_eq!(report.rejected + report.lost, 0, "{report:?}");
    assert!(report.pushed >= 2, "{report:?}");

    assert_eq!(content(&p.hub, note), "Written on the train.");
    let hub_blocks = block(p.hub.time_block.get_for_item(note, &me)).unwrap();
    assert_eq!(hub_blocks.len(), 1);
    assert_eq!(
        hub_blocks[0].block_id, block_id,
        "the block keeps its leased ID"
    );
    assert_eq!(title(&p.replica, other), "Other, renamed on the hub");

    // Nothing is waiting, and a second sync changes nothing.
    assert!(p.replica_repos.revision.list_pending().unwrap().is_empty());
    let again = p.sync();
    assert_eq!((again.pushed, again.pulled), (0, 0), "{again:?}");
    assert_eq!(
        block(p.replica.time_block.get_for_item(note, &me))
            .unwrap()
            .len(),
        1
    );

    // The hub's history has the laptop's edits, by the laptop.
    let hub_history = revisions(&p.hub, note);
    let train = hub_history
        .iter()
        .find(|r| r.field == "content" && r.after == Some(json!("Written on the train.")))
        .unwrap();
    assert_eq!(train.device.as_deref(), Some(DEVICE));
    assert_eq!(train.state, "accepted");
    assert!(train.hub_seq.is_some());
    // The replica stores the hub's revisions under the hub's numbers.
    let pulled = revisions(&p.replica, other);
    assert!(
        pulled
            .iter()
            .any(|r| r.field == "title" && r.hub_seq.is_some() && r.state == "accepted")
    );
    let _ = p.hub_engine;
}

/// S2: both append to the Journal and the Mac edits an earlier line: all of
/// it lands, no conflict. Then the same line on both sides: the later edit
/// wins, the other is lost, in history and Conflicts.
async fn journal_on_two_devices(engine: Engine, repos: ZealotRepos) {
    let journal = add_item(&svc(&repos), "2026-11-19", &[]);
    let me = account();
    edit(&svc(&repos), journal, None, Some("Morning.\nWalked."), &me);
    let p = pair(engine, repos).await;

    // The phone's paragraph reaches the hub first; the Mac is the replica.
    edit(
        &p.hub,
        journal,
        None,
        Some("Morning.\nWalked.\n\nPhone: lunch."),
        &me,
    );
    tick();
    edit(
        &p.replica,
        journal,
        None,
        Some("Morning!\nWalked.\n\nMac: evening."),
        &me,
    );

    let report = p.sync();
    assert_eq!((report.merged, report.lost), (1, 0), "{report:?}");
    let merged = "Morning!\nWalked.\n\nPhone: lunch.\n\nMac: evening.";
    assert_eq!(content(&p.hub, journal), merged);
    assert_eq!(content(&p.replica, journal), merged);
    assert!(p.hub.sync.conflicts(&me, 50).unwrap().is_empty());

    // Same line on both sides; the replica's edit is the older one.
    edit(
        &p.replica,
        journal,
        None,
        Some(&merged.replace("Walked.", "Ran.")),
        &me,
    );
    tick();
    edit(
        &p.hub,
        journal,
        None,
        Some(&merged.replace("Walked.", "Swam.")),
        &me,
    );
    let report = p.sync();
    assert_eq!(report.lost, 1, "{report:?}");
    let swam = merged.replace("Walked.", "Swam.");
    assert_eq!(content(&p.hub, journal), swam);
    assert_eq!(
        content(&p.replica, journal),
        swam,
        "the replica takes the winner"
    );
    let conflicts = p.hub.sync.conflicts(&me, 50).unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].state, "lost");
    assert_eq!(
        conflicts[0].after,
        Some(json!(merged.replace("Walked.", "Ran.")))
    );
    assert_eq!(conflicts[0].device.as_deref(), Some(DEVICE));
    // The replica's own record says it lost too.
    assert!(
        p.replica
            .sync
            .conflicts(&me, 50)
            .unwrap()
            .iter()
            .any(|r| r.state == "lost")
    );

    // Now the replica edits the same line later than the hub: it wins, and
    // the hub's overwritten edit is the lost one.
    edit(&p.hub, journal, Some("Hub title"), None, &me);
    edit(
        &p.hub,
        journal,
        None,
        Some(&swam.replace("Swam.", "Hub.")),
        &me,
    );
    tick();
    edit(
        &p.replica,
        journal,
        None,
        Some(&swam.replace("Swam.", "Mac.")),
        &me,
    );
    let report = p.sync();
    assert_eq!((report.accepted, report.lost), (1, 0), "{report:?}");
    let mac = swam.replace("Swam.", "Mac.");
    assert_eq!(content(&p.hub, journal), mac);
    assert_eq!(content(&p.replica, journal), mac);
    assert_eq!(title(&p.replica, journal), "Hub title");
    let conflicts = p.hub.sync.conflicts(&me, 50).unwrap();
    assert_eq!(conflicts.len(), 2);
    assert_eq!(
        conflicts[0].after,
        Some(json!(swam.replace("Swam.", "Hub.")))
    );
    assert!(conflicts[0].device.is_none(), "the hub's own edit lost");
}

/// S7: a viewer's crafted edit is rejected by the hub, kept there as
/// rejected, and the replica reverts and flags it.
async fn viewer_is_rejected(engine: Engine, repos: ZealotRepos) {
    let item = add_item(&svc(&repos), "Shared", &[]);
    let p = pair(engine, repos).await;
    let guest = viewer();

    // The replica enforces nothing, so a crafted write lands locally.
    p.replica
        .change_sets
        .run_with(
            ChangeOptions {
                account_id: guest.account_id,
                device: Some(DEVICE.into()),
                client: None,
                edited_at: None,
                record: true,
            },
            || -> Result<(), zealot_app::repos::common::RepoError> {
                p.replica.change_sets.touch(SyncTable::Item, &[item])?;
                p.replica_repos.revision.write_fields(
                    SyncTable::Item,
                    &item,
                    &[("title".into(), Some(json!("Defaced")))],
                )
            },
        )
        .unwrap();
    assert_eq!(title(&p.replica, item), "Defaced");

    let report = p.sync();
    assert_eq!(report.rejected, 1, "{report:?}");
    assert_eq!(title(&p.hub, item), "Shared");
    assert_eq!(title(&p.replica, item), "Shared", "the replica reverts");

    let on_hub = p.hub.sync.conflicts(&account(), 50).unwrap();
    assert_eq!(on_hub.len(), 1);
    assert_eq!(on_hub[0].state, "rejected");
    assert_eq!(on_hub[0].user.as_deref(), Some("guest"));
    assert_eq!(on_hub[0].current, Some(json!("Shared")), "what won");
    assert_eq!(on_hub[0].item_title.as_deref(), Some("Shared"));
    assert_eq!(on_hub[0].after, Some(json!("Defaced")));
    let on_replica = p.replica.sync.conflicts(&account(), 50).unwrap();
    assert_eq!(on_replica[0].state, "rejected");
    assert!(p.replica_repos.revision.list_pending().unwrap().is_empty());
    // A rejected edit never enters the sequence.
    let stored = p
        .hub
        .repos
        .revision
        .get(on_hub[0].revision_id)
        .unwrap()
        .unwrap();
    assert!(stored.hub_seq.is_none());
}

/// A pull never overwrites a pending local edit; the edit is resolved when
/// it's pushed.
async fn pull_keeps_pending(engine: Engine, repos: ZealotRepos) {
    let item = add_item(&svc(&repos), "Draft", &[]);
    let p = pair(engine, repos).await;
    let me = account();
    edit(&p.hub, item, Some("Hub title"), Some("hub body"), &me);
    tick();
    edit(&p.replica, item, Some("Laptop title"), None, &me);

    // No key for the author yet: the push is held, the pull still runs.
    let report = p.replica.sync.sync_now(&p.without_key(1)).unwrap();
    assert_eq!((report.held, report.kept_local), (1, 1), "{report:?}");
    assert_eq!(title(&p.replica, item), "Laptop title");
    assert_eq!(
        content(&p.replica, item),
        "hub body",
        "other fields still land"
    );

    // With the key, the later laptop edit wins on the hub.
    let report = p.sync();
    assert_eq!((report.accepted, report.lost), (1, 0), "{report:?}");
    assert_eq!(title(&p.hub, item), "Laptop title");
    assert_eq!(title(&p.replica, item), "Laptop title");
}

/// The hub refuses what a device has no right to: another user's change set
/// under this key, a new row outside its leases, a row in another scope.
async fn hub_checks_pushes(engine: Engine, repos: ZealotRepos) {
    let item = add_item(&svc(&repos), "Mine", &[]);
    let p = pair(engine, repos).await;
    let scope = p
        .hub
        .repos
        .scope
        .get_home_scope(&id(1))
        .unwrap()
        .unwrap()
        .scope_id;
    let rev = |row: i64, field: &str, after: Value| WireRevision {
        change_set_id: 1,
        scope_id: i64::from(scope),
        table: "item".into(),
        row_id: row,
        field: field.into(),
        before: None,
        after: Some(after),
        account_id: Some(1),
        device: Some(DEVICE.into()),
        rule_id: None,
        edited_at: 1,
        base_seq: Some(0),
        hub_seq: None,
        client: None,
    };
    let cs = |account_id: i64, revisions: Vec<WireRevision>| WireChangeSet {
        change_set_id: 9,
        account_id,
        device: Some(DEVICE.into()),
        edited_at: 1,
        revisions,
    };

    // Another user's change set: refused, not stored.
    let out = p
        .hub
        .sync
        .push(
            &viewer(),
            Some(DEVICE),
            vec![cs(1, vec![rev(i64::from(item), "title", json!("x"))])],
        )
        .unwrap();
    assert_eq!(out[0].outcome, ChangeSetOutcome::Refused);

    // A new row with an ID the hub never leased to this device.
    let stolen = p.hub.sync.id_counter().unwrap().next_id + LEASE_SIZE * 3;
    let out = p
        .hub
        .sync
        .push(
            &account(),
            Some(DEVICE),
            vec![cs(
                1,
                vec![
                    rev(stolen, "created", json!(true)),
                    rev(stolen, "title", json!("Sneaky")),
                ],
            )],
        )
        .unwrap();
    assert_eq!(out[0].outcome, ChangeSetOutcome::Rejected, "{out:?}");
    assert!(out[0].reason.as_deref().unwrap().contains("lease"));
    assert!(
        p.hub
            .item
            .get_item_by_id(&id(stolen), &account())
            .unwrap()
            .is_none()
    );
    assert_eq!(p.hub.sync.conflicts(&account(), 50).unwrap().len(), 2);

    // The same push twice applies once.
    let lease = p.replica.sync.id_counter().unwrap().next_id;
    let create = cs(
        1,
        vec![
            rev(lease, "created", json!(true)),
            rev(lease, "title", json!("Once")),
        ],
    );
    for _ in 0..2 {
        let out = p
            .hub
            .sync
            .push(&account(), Some(DEVICE), vec![create.clone()])
            .unwrap();
        assert_eq!(out[0].outcome, ChangeSetOutcome::Accepted, "{out:?}");
    }
    assert_eq!(title(&p.hub, id(lease)), "Once");
    let created = revisions(&p.hub, id(lease));
    assert_eq!(created.iter().filter(|r| r.field == "title").count(), 1);
}

macro_rules! both {
    ($name:ident, $sqlite:ident, $pg:ident) => {
        #[tokio::test(flavor = "multi_thread")]
        async fn $sqlite() {
            let (engine, repos) = sqlite().await;
            $name(engine, repos).await;
        }

        #[tokio::test(flavor = "multi_thread")]
        #[ignore = "needs docker"]
        async fn $pg() {
            let (engine, repos, _container) = postgres().await;
            $name(engine, repos).await;
        }
    };
}

/// Records what "Pause Sync" saved.
#[derive(Default)]
struct SavedPause(std::sync::Mutex<Vec<bool>>);

impl zealot_app::services::sync::PauseStore for SavedPause {
    fn save(&self, paused: bool) -> Result<(), String> {
        self.0.lock().unwrap().push(paused);
        Ok(())
    }
}

/// Z-E17-024: paused, nothing reaches the hub (push, pull, media); local
/// work carries on and goes up on resume.
async fn pause_stops_hub_traffic(engine: Engine, repos: ZealotRepos) {
    let note = add_item(&svc(&repos), "Note", &[]);
    let root = media_dir();
    let p = pair_with(engine, repos, Some(&root)).await;
    let me = account();
    p.replica.sync.set_hub("local", Arc::new(p.link.clone()));
    p.hub
        .media
        .upload("photos", "a.png", b"hub bytes".to_vec(), &me)
        .unwrap();
    p.replica.sync.sync_configured().unwrap();

    let saved = Arc::new(SavedPause::default());
    p.replica.sync.set_pause_store(saved.clone());
    p.replica.sync.set_paused(true).unwrap();
    assert!(p.replica.sync.status().paused);

    edit(&p.replica, note, None, Some("Written while paused."), &me);
    edit(&p.hub, note, Some("Hub title"), None, &me);
    assert!(matches!(
        p.replica.sync.sync_configured(),
        Err(SyncError::Paused)
    ));
    assert_ne!(content(&p.hub, note), "Written while paused.");
    assert_ne!(title(&p.replica, note), "Hub title");
    assert_eq!(file_bytes(&p.replica, "photos/a.png"), None);
    assert!(!on_disk(&root, "replica", "photos/a.png"));
    assert_eq!(p.replica.sync.status().pending, 1);

    p.replica.sync.set_paused(false).unwrap();
    assert_eq!(*saved.0.lock().unwrap(), vec![true, false]);
    assert!(!p.replica.sync.status().paused);
    p.replica.sync.sync_configured().unwrap();
    assert_eq!(content(&p.hub, note), "Written while paused.");
    assert_eq!(title(&p.replica, note), "Hub title");
    assert_eq!(
        file_bytes(&p.replica, "photos/a.png").as_deref(),
        Some(&b"hub bytes"[..])
    );
}

/// A hub has nothing to pause.
#[tokio::test(flavor = "multi_thread")]
async fn a_hub_cannot_pause() {
    let (_engine, repos) = sqlite_empty().await;
    assert!(matches!(
        svc(&repos).sync.set_paused(true),
        Err(SyncError::NotReplica)
    ));
}

both!(
    pause_stops_hub_traffic,
    pause_stops_hub_traffic_on_sqlite,
    pause_stops_hub_traffic_on_postgres_hub
);
both!(
    offline_round_trip,
    offline_round_trip_on_sqlite,
    offline_round_trip_on_postgres_hub
);
both!(
    journal_on_two_devices,
    journal_on_two_devices_on_sqlite,
    journal_on_two_devices_on_postgres_hub
);
both!(
    viewer_is_rejected,
    viewer_is_rejected_on_sqlite,
    viewer_is_rejected_on_postgres_hub
);
both!(
    pull_keeps_pending,
    pull_keeps_pending_on_sqlite,
    pull_keeps_pending_on_postgres_hub
);
both!(
    hub_checks_pushes,
    hub_checks_pushes_on_sqlite,
    hub_checks_pushes_on_postgres_hub
);

/// Z-E17-013 R8: the client that made an edit travels with it, replica to
/// hub and hub to replica; `device` stays the key's device.
async fn client_travels(engine: Engine, repos: ZealotRepos) {
    use zealot_app::change_set::with_request;
    let note = add_item(&svc(&repos), "Client note", &[]);
    let other = add_item(&svc(&repos), "Client other", &[]);
    let p = pair(engine, repos).await;
    let me = account();

    with_request(Some("mcp: claude-code".into()), async {
        edit(&p.replica, note, None, Some("from an agent"), &me)
    })
    .await;
    with_request(Some("web".into()), async {
        edit(&p.hub, other, Some("renamed in the browser"), None, &me)
    })
    .await;
    // Unlabelled writes record no client.
    edit(&p.replica, note, Some("renamed, no label"), None, &me);

    let local = revisions(&p.replica, note);
    let by_agent = local
        .iter()
        .find(|r| r.field == "content" && r.before.is_some())
        .unwrap();
    assert_eq!(by_agent.client.as_deref(), Some("mcp: claude-code"));

    p.sync();
    let on_hub = revisions(&p.hub, note);
    let agent = on_hub
        .iter()
        .find(|r| r.field == "content" && r.after == Some(json!("from an agent")))
        .unwrap();
    assert_eq!(agent.client.as_deref(), Some("mcp: claude-code"));
    assert_eq!(agent.device.as_deref(), Some(DEVICE));
    let unlabelled = on_hub
        .iter()
        .find(|r| r.field == "title" && r.after == Some(json!("renamed, no label")))
        .unwrap();
    assert_eq!(unlabelled.client, None);

    let pulled = revisions(&p.replica, other);
    let web = pulled
        .iter()
        .find(|r| r.field == "title" && r.after == Some(json!("renamed in the browser")))
        .unwrap();
    assert_eq!(web.client.as_deref(), Some("web"));
}

both!(
    client_travels,
    client_travels_on_sqlite,
    client_travels_on_postgres_hub
);

// ----- Z-E17-007: bootstrap, members, leases, scopes -----

/// An item as a person sees it, with type names rather than IDs (system
/// types have different IDs on every install).
fn seen(svc: &ZealotServices, item: Id) -> Value {
    let it = svc.item.get_item_by_id(&item, &account()).unwrap().unwrap();
    let mut types: Vec<String> = it.types.iter().map(|t| t.name.clone()).collect();
    types.sort();
    let mut attributes: Vec<(String, String)> = it
        .attributes
        .iter()
        .map(|(k, v)| (k.clone(), format!("{v:?}")))
        .collect();
    attributes.sort();
    let mut links: Vec<String> = it.links.iter().map(|l| format!("{l:?}")).collect();
    links.sort();
    json!({
        "title": it.title,
        "content": it.content,
        "types": types,
        "attributes": attributes,
        "links": links,
    })
}

async fn snapshot_copies_the_scope(engine: Engine, repos: ZealotRepos) {
    let hub = svc(&repos);
    let me = account();
    hub.item_type
        .add_item_type(
            &zealot_domain::item_type::AddItemTypeDto {
                name: "Book".into(),
                description: "Things to read".into(),
                required_attributes: vec![],
                required_defaults: None,
            },
            &me.account_id,
        )
        .unwrap()
        .unwrap();
    let plan = add_item(&hub, "Plan A", &["Plan"]);
    let book = add_item(&hub, "Dune", &["Book"]);
    let gone = add_item(&hub, "Gone", &[]);
    hub.item
        .update_item(
            &book,
            &UpdateItemDto {
                item_id: i64::from(book),
                title: None,
                content: Some("Read it for [[Plan A]].".into()),
                attributes: Some(HashMap::from([(
                    "Parent".to_string(),
                    json!([i64::from(plan)]),
                )])),
                links: None,
                expected_version: None,
            },
            &me,
        )
        .unwrap();
    block(hub.comment.add_comment(
        &zealot_domain::comment::AddCommentDto {
            item_id: i64::from(plan),
            timestamp: "2026-11-19 09:00:00".into(),
            content: "started".into(),
        },
        &me,
    ))
    .unwrap()
    .unwrap();
    hub.item.delete_item(&gone, &me).unwrap();

    let p = pair(engine, repos).await;
    for item in [plan, book] {
        let (mut here, mut there) = (seen(&p.replica, item), seen(&p.hub, item));
        // Links are derived, rebuilt here from Parent and wikilinks (Design
        // §8). The hub's own Parent link appears only after its next
        // rebuild, so the replica may hold more.
        let (ours, theirs) = (here["links"].take(), there["links"].take());
        for link in theirs.as_array().unwrap() {
            assert!(
                ours.as_array().unwrap().contains(link),
                "{link} missing: {ours}"
            );
        }
        assert_eq!(here, there, "item {item:?}");
    }
    let created = |svc: &ZealotServices, items: &[Id]| -> Vec<(Id, i64)> {
        let mut t: Vec<(Id, i64)> = svc
            .repos
            .sync
            .item_times(items)
            .unwrap()
            .into_iter()
            .map(|(id, c, _)| (id, c))
            .collect();
        t.sort_by_key(|(id, _)| i64::from(*id));
        t
    };
    // Make the hub's times old, as a real notebook's are.
    for item in [plan, book] {
        p.hub
            .repos
            .sync
            .set_item_times(&item, 1_700_000_000, Some(1_700_000_100))
            .unwrap();
    }
    assert_ne!(created(&p.replica, &[plan]), created(&p.hub, &[plan]));
    let (_e, fresh) = sqlite_empty().await;
    let again = svc(&fresh);
    again.sync.bootstrap(&p.link).unwrap();
    assert_eq!(
        created(&again, &[plan, book]),
        created(&p.hub, &[plan, book]),
        "the snapshot keeps when items were made"
    );
    let links = seen(&p.replica, book)["links"].to_string();
    assert!(
        links.contains("parent") && links.contains("wikilink"),
        "{links}"
    );
    assert!(
        p.replica.item.get_item_by_id(&gone, &me).unwrap().is_none(),
        "a deleted item stays deleted"
    );
    let comments = block(p.replica.comment.get_for_item(&plan, &me)).unwrap();
    assert_eq!(comments.len(), 1);

    // New rows on the replica take IDs from its lease, above the hub's.
    let note = add_item(&p.replica, "Laptop note", &[]);
    assert!(i64::from(note) > i64::from(gone));
    let report = p.sync();
    assert_eq!(
        (report.accepted > 0, report.rejected),
        (true, 0),
        "{report:?}"
    );
    assert_eq!(title(&p.hub, note), "Laptop note");
    assert_eq!(
        created(&p.hub, &[note]),
        created(&p.replica, &[note]),
        "made on the laptop, at the laptop's time"
    );
}

async fn pull_brings_new_members(engine: Engine, repos: ZealotRepos) {
    let p = pair(engine, repos).await;
    p.hub_engine.exec(
        "INSERT INTO account (account_id, username, email, password, kind) VALUES (3, 'codex', 'c@example.com', '', 'agent')",
    );
    let scope = p.replica_repos.sync.list_scope_ids().unwrap()[0];
    p.hub_engine.exec(&format!(
        "INSERT INTO scope_member (scope_id, account_id, role) VALUES ({scope}, 3, 'editor')"
    ));
    p.sync();
    let members = p.replica_repos.scope.list_members(&id(scope)).unwrap();
    assert!(
        members
            .iter()
            .any(|m| m.username == "codex" && m.role == ScopeRole::Editor),
        "{members:?}"
    );
    assert_eq!(
        p.replica_repos.sync.list_scope_ids().unwrap(),
        vec![scope],
        "a new person's home scope is not created here"
    );
}

async fn lease_renews_when_low(engine: Engine, repos: ZealotRepos) {
    let p = pair(engine, repos).await;
    let before = p.replica.sync.id_counter().unwrap();
    assert_eq!(before.queued, 0);
    p.replica.sync.renew_lease(&p.link).unwrap();
    assert_eq!(
        p.replica.sync.id_counter().unwrap().queued,
        0,
        "plenty left"
    );

    // Use most of the lease.
    let end = before.end_id.unwrap();
    p.replica_engine.exec(&format!(
        "UPDATE id_counter SET next_id = {} WHERE id = 1",
        end - LEASE_SIZE / 4
    ));
    p.replica.sync.renew_lease(&p.link).unwrap();
    let after = p.replica.sync.id_counter().unwrap();
    assert_eq!(
        after.queued, LEASE_SIZE,
        "a new lease waits behind the active one"
    );
}

async fn unheld_scope_is_not_found(engine: Engine, repos: ZealotRepos) {
    // Someone else's notebook on the same hub.
    engine.exec(
        "INSERT INTO account (account_id, username, email, password) VALUES (4, 'wife', 'w@example.com', '')",
    );
    let wife = Account {
        account_id: id(4),
        username: "wife".into(),
        email: Email::try_from("w@example.com".to_string()).unwrap(),
        ..account()
    };
    let hub = svc(&repos);
    let hers = hub
        .item
        .add_item(
            &zealot_domain::item::AddItemDto {
                title: "Hers".into(),
                content: String::new(),
                attributes: None,
                types: None,
                links: None,
            },
            &wife,
        )
        .unwrap()
        .unwrap()
        .item_id;
    let p = pair(engine, repos).await;
    assert!(p.hub.item.get_item_by_id(&hers, &wife).unwrap().is_some());
    assert!(
        p.replica
            .item
            .get_item_by_id(&hers, &account())
            .unwrap()
            .is_none()
    );
    assert!(
        p.replica
            .item
            .get_item_by_id(&hers, &wife)
            .unwrap()
            .is_none()
    );
    assert_eq!(p.replica_repos.sync.list_scope_ids().unwrap().len(), 1);
}

both!(
    snapshot_copies_the_scope,
    snapshot_copies_the_scope_on_sqlite,
    snapshot_copies_the_scope_on_postgres_hub
);
both!(
    pull_brings_new_members,
    pull_brings_new_members_on_sqlite,
    pull_brings_new_members_on_postgres_hub
);
both!(
    lease_renews_when_low,
    lease_renews_when_low_on_sqlite,
    lease_renews_when_low_on_postgres_hub
);
both!(
    unheld_scope_is_not_found,
    unheld_scope_is_not_found_on_sqlite,
    unheld_scope_is_not_found_on_postgres_hub
);

fn media_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "zealot-media-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn file_bytes(svc: &ZealotServices, path: &str) -> Option<Vec<u8>> {
    match svc.media.get(path, &account()) {
        Ok(zealot_app::services::media::MediaEntry::File(f)) => Some(f.bytes),
        _ => None,
    }
}

fn on_disk(root: &std::path::Path, side: &str, path: &str) -> bool {
    root.join(side).join("alexander").join(path).is_file()
}

async fn media_follows_the_manifest(engine: Engine, repos: ZealotRepos) {
    let root = media_dir();
    let p = pair_with(engine, repos, Some(&root)).await;
    let me = account();
    p.replica.sync.set_hub("local", Arc::new(p.link.clone()));

    // A file on the hub reaches the replica's manifest at once, its bytes
    // only when opened.
    p.hub
        .media
        .upload("photos", "a.png", b"hub bytes".to_vec(), &me)
        .unwrap();
    let report = p.replica.sync.sync_configured().unwrap();
    assert_eq!(report.pulled, 4, "created, path, size and hash: {report:?}");
    assert!(!on_disk(&root, "replica", "photos/a.png"));
    assert_eq!(
        file_bytes(&p.replica, "photos/a.png").as_deref(),
        Some(&b"hub bytes"[..])
    );
    assert!(on_disk(&root, "replica", "photos/a.png"));

    // A file made on the replica: its row is pushed, then its bytes.
    p.replica
        .media
        .upload("notes", "b.txt", b"laptop bytes".to_vec(), &me)
        .unwrap();
    p.replica.sync.sync_configured().unwrap();
    assert_eq!(
        file_bytes(&p.hub, "notes/b.txt").as_deref(),
        Some(&b"laptop bytes"[..])
    );

    // A rename and a delete on the hub follow on the replica.
    p.hub.media.rename("photos/a.png", "c.png", &me).unwrap();
    p.hub.media.delete("notes/b.txt", &me).unwrap();
    p.replica.sync.sync_configured().unwrap();
    assert!(!on_disk(&root, "replica", "photos/a.png"));
    assert!(on_disk(&root, "replica", "photos/c.png"));
    assert!(!on_disk(&root, "replica", "notes/b.txt"));

    // Bytes that don't match the manifest are refused.
    let rows = p
        .hub
        .repos
        .sync
        .list_media(
            &p.hub
                .repos
                .scope
                .get_home_scope(&id(1))
                .unwrap()
                .unwrap()
                .scope_id,
        )
        .unwrap();
    let c = rows.iter().find(|m| m.path == "photos/c.png").unwrap();
    assert!(
        p.hub
            .sync
            .store_media_bytes(&me, i64::from(c.media_id), b"forged")
            .is_err()
    );
    assert!(
        p.hub
            .sync
            .media_bytes(&viewer(), i64::from(c.media_id))
            .is_ok(),
        "a viewer may read"
    );
    assert!(
        p.hub
            .sync
            .store_media_bytes(&viewer(), i64::from(c.media_id), b"hub bytes")
            .is_err(),
        "a viewer may not write"
    );

    // Keep all media: bytes come with the sync, unopened.
    p.replica.sync.set_keep_all_media(true);
    p.hub
        .media
        .upload("photos", "d.png", b"eager".to_vec(), &me)
        .unwrap();
    p.replica.sync.sync_configured().unwrap();
    assert!(on_disk(&root, "replica", "photos/d.png"));
    let _ = std::fs::remove_dir_all(&root);
}

async fn scan_adds_old_files(engine: Engine, repos: ZealotRepos) {
    let root = media_dir();
    let p = pair_with(engine, repos, Some(&root)).await;
    let dir = root.join("hub").join("alexander").join("old");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("before.pdf"), b"from before the manifest").unwrap();
    assert_eq!(p.hub.sync.scan_all_media().unwrap(), 1);
    assert_eq!(
        p.hub.sync.scan_all_media().unwrap(),
        0,
        "a second scan finds nothing new"
    );
    p.replica.sync.set_hub("local", Arc::new(p.link.clone()));
    p.replica.sync.sync_configured().unwrap();
    assert_eq!(
        file_bytes(&p.replica, "old/before.pdf").as_deref(),
        Some(&b"from before the manifest"[..])
    );
    let _ = std::fs::remove_dir_all(&root);
}

both!(
    media_follows_the_manifest,
    media_follows_the_manifest_on_sqlite,
    media_follows_the_manifest_on_postgres_hub
);
both!(
    scan_adds_old_files,
    scan_adds_old_files_on_sqlite,
    scan_adds_old_files_on_postgres_hub
);

// ----- Z-E17-008: join (S6) -----

const FRIEND: &str = "INSERT INTO account (account_id, username, email, password, kind) VALUES (5, 'me', 'me@local.invalid', '!', 'person')";
const AGENT: &str = "INSERT INTO account (account_id, username, email, password, kind) VALUES (6, 'codex', 'codex@agent.invalid', '!', 'agent')";

fn friend() -> Account {
    Account {
        account_id: id(5),
        username: "me".into(),
        email: Email::try_from("me@local.invalid".to_string()).unwrap(),
        ..account()
    }
}

fn add_as(svc: &ZealotServices, by: &Account, title: &str, content: &str, attrs: Value) -> Id {
    svc.item
        .add_item(
            &zealot_domain::item::AddItemDto {
                title: title.into(),
                content: content.into(),
                attributes: serde_json::from_value(attrs).ok(),
                types: None,
                links: None,
            },
            by,
        )
        .unwrap()
        .unwrap()
        .item_id
}

/// Titles and bodies of every item in a scope, by ID.
fn scope_items(repos: &ZealotRepos, scope: Id) -> Vec<(i64, Value)> {
    let ids = repos.sync.list_scope_rows(SyncTable::Item, &scope).unwrap();
    let mut snap = repos.revision.snapshot(SyncTable::Item, &ids).unwrap();
    ids.iter()
        .map(|i| (i64::from(*i), json!(snap.remove(i).unwrap().fields)))
        .collect()
}

/// S6: a friend's standalone notebook joins a hub as a new scope they own.
/// Its IDs collide with the hub's, so everything is renumbered; their local
/// history shows their hub user; nothing else on the hub changes.
async fn standalone_joins(engine: Engine, repos: ZealotRepos) {
    // The hub already holds a notebook with low IDs.
    let hub = svc(&repos);
    let hub_note = add_item(&hub, "Hub note", &[]);
    let home = repos
        .scope
        .get_home_scope(&id(1))
        .unwrap()
        .unwrap()
        .scope_id;
    let hub_before = scope_items(&repos, home);
    let _ = engine;

    // A month alone: notes, a link, a saved view, a rule naming an ID, a
    // comment, an agent's edit, and history.
    let (device_engine, device_repos) = sqlite_empty().await;
    device_engine.exec(FRIEND);
    device_engine.exec(AGENT);
    let local_scope = device_repos
        .scope
        .get_home_scope(&id(5))
        .unwrap()
        .unwrap()
        .scope_id;
    device_repos
        .scope
        .set_member(&local_scope, &id(6), ScopeRole::Editor)
        .unwrap();
    let device = svc(&device_repos);
    let me = friend();
    let log = add_as(&device, &me, "Train log", "Day one.", json!({}));
    let see = add_as(
        &device,
        &me,
        "Index",
        &format!("See #{}, not #99999.", i64::from(log)),
        json!({ "Parent": [i64::from(log)] }),
    );
    let view = add_as(
        &device,
        &me,
        "Under the log",
        &format!(
            "```zealot-view\n{{\"query\": {{\"under\": {}}}}}\n```",
            i64::from(log)
        ),
        json!({}),
    );
    edit(&device, log, None, Some("Day one.\nDay two."), &me);
    let codex = Account {
        account_id: id(6),
        username: "codex".into(),
        email: Email::try_from("codex@agent.invalid".to_string()).unwrap(),
        ..account()
    };
    edit(&device, see, Some("Index (tidied)"), None, &codex);
    block(device.comment.add_comment(
        &zealot_domain::comment::AddCommentDto {
            item_id: i64::from(log),
            timestamp: "2026-10-20 08:00:00".into(),
            content: "on the 8:12".into(),
        },
        &me,
    ))
    .unwrap()
    .unwrap();
    let rule = device
        .rule
        .add_rule(
            zealot_domain::rule::AddRuleDto {
                name: "Tag the log".into(),
                description: None,
                trigger: zealot_domain::rule::TriggerKind::OnItemUpdate,
                script: format!("if item.id == {}: pass", i64::from(log)),
                enabled: Some(false),
            },
            &me,
        )
        .unwrap();

    // Join.
    let link = LocalHub {
        hub: hub.clone(),
        keys: HashMap::from([(1, account())]),
        device: DEVICE,
    };
    let requests = device.sync.join_requests(&me, &HashMap::new()).unwrap();
    assert_eq!(requests.len(), 1);
    let (old_scope, request) = requests.into_iter().next().unwrap();
    assert_eq!(old_scope, local_scope);
    let joined = link.join(&request).unwrap();
    let new_scope = id(joined.scope.scope_id);
    assert_ne!(new_scope, home);
    let ids: HashMap<i64, i64> = joined.ids.iter().copied().collect();
    let new = |old: Id| id(ids[&i64::from(old)]);
    let n = |old: Id| ids[&i64::from(old)];
    let hub_ids: Vec<i64> = scope_items(&repos, home).iter().map(|(i, _)| *i).collect();
    assert!(
        ids.keys().any(|old| hub_ids.contains(old)),
        "the device's IDs collide with the hub's: {ids:?} vs {hub_ids:?}"
    );
    assert_eq!(
        joined.flagged_rules,
        vec![ids[&i64::from(rule.rule_id)]],
        "the rule names an old ID"
    );

    // On the hub: the new scope is theirs, renumbered.
    let scopes = hub.sync.scopes_for(&account()).unwrap();
    assert!(
        scopes
            .iter()
            .any(|s| s.scope_id == i64::from(new_scope) && s.role == "owner")
    );
    assert_eq!(
        content(&hub, new(see)),
        format!("See #{}, not #99999.", n(log))
    );
    assert_eq!(content(&hub, new(log)), "Day one.\nDay two.");
    assert_eq!(title(&hub, new(see)), "Index (tidied)");
    let parent = hub
        .item
        .get_item_by_id(&new(see), &account())
        .unwrap()
        .unwrap();
    assert!(
        format!("{:?}", parent.attributes.get("Parent"))
            .contains(&ids[&i64::from(log)].to_string()),
        "{:?}",
        parent.attributes
    );
    assert!(content(&hub, new(view)).contains(&format!("\"under\": {}", n(log))));
    let codex_hub = repos
        .account
        .get_account_by_username("codex")
        .unwrap()
        .unwrap();
    let codex_scopes: Vec<Id> = repos
        .scope
        .list_scopes_for_account(&codex_hub.account_id)
        .unwrap()
        .into_iter()
        .map(|m| m.scope.scope_id)
        .collect();
    assert_eq!(
        codex_scopes,
        vec![new_scope],
        "the agent joins only its scope"
    );
    assert!(
        hub.sync
            .conflicts(&account(), 50)
            .unwrap()
            .iter()
            .any(|c| c.table == "rule"),
        "the rule is listed to check"
    );

    // Nothing else on the hub changed.
    assert_eq!(scope_items(&repos, home), hub_before);
    assert_eq!(title(&hub, hub_note), "Hub note");

    // The device rebuilds as a replica and keeps its history.
    let (_e, replica_repos) = sqlite_empty().await;
    let replica = svc(&replica_repos);
    replica.sync.bootstrap(&link).unwrap();
    let kept = replica
        .sync
        .adopt_history(&device.sync, &old_scope, &joined)
        .unwrap();
    assert!(kept > 0);
    assert_eq!(
        content(&replica, new(see)),
        format!("See #{}, not #99999.", n(log))
    );
    let history = revisions(&replica, new(log));
    let day_two = history
        .iter()
        .find(|r| r.field == "content" && r.after == Some(json!("Day one.\nDay two.")))
        .expect("the local edit is in the history");
    assert_eq!(day_two.account_id, Some(id(1)), "by the hub user");
    assert_eq!(day_two.state, "accepted");
    let tidied = revisions(&replica, new(see))
        .into_iter()
        .find(|r| r.field == "title" && r.after == Some(json!("Index (tidied)")))
        .unwrap();
    assert_eq!(
        tidied.account_id,
        Some(codex_hub.account_id),
        "the agent's edit, by the hub agent"
    );
    assert!(
        replica
            .sync
            .conflicts(&account(), 50)
            .unwrap()
            .iter()
            .any(|c| c.table == "rule")
    );

    // And it syncs like any replica: quiet, then an edit lands.
    let quiet = replica.sync.sync_now(&link).unwrap();
    assert_eq!((quiet.pushed, quiet.pulled), (0, 0), "{quiet:?}");
    edit(
        &replica,
        new(log),
        None,
        Some("Day one.\nDay two.\nJoined."),
        &account(),
    );
    let report = replica.sync.sync_now(&link).unwrap();
    assert_eq!(report.rejected + report.held, 0, "{report:?}");
    assert_eq!(content(&hub, new(log)), "Day one.\nDay two.\nJoined.");
}

both!(
    standalone_joins,
    standalone_joins_on_sqlite,
    standalone_joins_on_postgres_hub
);


// ----- Z-E17-008: promote (S4) -----

/// S4: the hub dies. The phone had pulled web edits the laptop never got.
/// Both work alone; the laptop's copy is promoted to hub; the phone
/// re-points, and everything that was on either device is on the new hub.
async fn hub_dies(engine: Engine, repos: ZealotRepos) {
    let me = account();
    let old = svc(&repos);
    let shared = add_item(&old, "Shared", &[]);
    let notes = add_item(&old, "Notes", &[]);
    let _ = engine;

    let new_replica = || async {
        let (_e, r) = sqlite_empty().await;
        (svc(&r), r)
    };
    let (laptop, _laptop_repos) = new_replica().await;
    let (phone, phone_repos) = new_replica().await;
    let old_link = |device| LocalHub {
        hub: old.clone(),
        keys: HashMap::from([(1, me.clone())]),
        device,
    };
    laptop.sync.bootstrap(&old_link("laptop")).unwrap();
    phone.sync.bootstrap(&old_link("phone")).unwrap();

    // On the web, before the crash: the phone syncs, the laptop doesn't.
    edit(&old, shared, None, Some("Edited on the web."), &me);
    let web = add_item(&old, "Made on the web", &[]);
    let r = phone.sync.sync_now(&old_link("phone")).unwrap();
    assert!(r.pulled > 0, "{r:?}");
    assert_eq!(content(&phone, shared), "Edited on the web.");
    assert_eq!(content(&laptop, shared), "Shared body");
    drop(old); // the VPS dies

    // Alone: both keep working.
    edit(&laptop, notes, None, Some("Laptop, offline."), &me);
    let laptop_item = add_item(&laptop, "Laptop idea", &[]);
    let phone_item = add_item(&phone, "Phone idea", &[]);
    let phone_block = block(phone.time_block.create(
        &CreateTimeBlockDto {
            item_id: i64::from(shared),
            date: "2026-11-20".into(),
            start_min: 480,
            end_min: 500,
            note: Some("on the phone".into()),
        },
        &me,
    ))
    .unwrap()
    .block_id;

    // Promote the laptop's copy.
    let floor = laptop.sync.promote().unwrap();
    assert_eq!(laptop.sync.id_counter().unwrap().role, NodeRole::Hub);
    assert!(laptop.repos.revision.list_pending().unwrap().is_empty(), "its own edits are the record now");
    let new_link = LocalHub {
        hub: laptop.clone(),
        keys: HashMap::from([(1, me.clone())]),
        device: "phone",
    };

    // A claim above the new hub's own IDs is refused.
    assert!(new_link.claim(&[(floor, floor + 10)]).is_err());

    // The phone re-points and syncs.
    let report = phone.sync.repoint(&new_link, &id(1), "phone").unwrap();
    assert_eq!(report.resent_rows, 2, "the web edit and the web item: {report:?}");
    assert!(report.lease_start >= floor);
    let sync = phone.sync.sync_now(&new_link).unwrap();
    assert_eq!(sync.rejected + sync.held, 0, "{sync:?}");
    assert!(phone_repos.revision.list_pending().unwrap().is_empty());

    // Everything that was on either device is on the new hub.
    let hub = &laptop;
    assert_eq!(content(hub, notes), "Laptop, offline.");
    assert_eq!(title(hub, laptop_item), "Laptop idea");
    assert_eq!(title(hub, phone_item), "Phone idea");
    assert_eq!(content(hub, shared), "Edited on the web.");
    assert_eq!(title(hub, web), "Made on the web");
    let blocks = block(hub.time_block.get_for_item(shared, &me)).unwrap();
    assert_eq!(blocks.iter().map(|b| b.block_id).collect::<Vec<_>>(), vec![phone_block]);

    // And the phone has the laptop's.
    assert_eq!(content(&phone, notes), "Laptop, offline.");
    assert_eq!(title(&phone, laptop_item), "Laptop idea");
    let again = phone.sync.sync_now(&new_link).unwrap();
    assert_eq!((again.pushed, again.pulled), (0, 0), "{again:?}");

    // New IDs on the phone come from the new hub, above everything old.
    let fresh = add_item(&phone, "After the move", &[]);
    assert!(i64::from(fresh) >= floor);
    phone.sync.sync_now(&new_link).unwrap();
    assert_eq!(title(hub, fresh), "After the move");

    // A device set up from scratch gets the lot.
    let (tablet, _r) = new_replica().await;
    tablet
        .sync
        .bootstrap(&LocalHub {
            hub: laptop.clone(),
            keys: HashMap::from([(1, me.clone())]),
            device: "tablet",
        })
        .unwrap();
    for item in [shared, notes, laptop_item, phone_item, web, fresh] {
        assert_eq!(title(&tablet, item), title(hub, item));
    }
}

both!(hub_dies, hub_dies_on_sqlite, hub_dies_on_postgres_hub);

// ----- Z-E17-012: agent on the laptop (S10) -----

/// S10: an agent on the laptop writes as its own user. Its edits reach the
/// hub under its own key, never Alexander's, and the hub's history shows the
/// agent.
async fn agent_on_the_laptop(engine: Engine, repos: ZealotRepos) {
    let note = add_item(&svc(&repos), "Note", &[]);
    let p = pair(engine, repos).await;
    let me = account();
    let before = content(&p.hub, note);
    p.hub_engine.exec(
        "INSERT INTO account (account_id, username, email, password, kind) VALUES (3, 'codex', 'codex@agent.invalid', '!', 'agent')",
    );
    let scope = p.replica_repos.sync.list_scope_ids().unwrap()[0];
    p.hub_engine.exec(&format!(
        "INSERT INTO scope_member (scope_id, account_id, role) VALUES ({scope}, 3, 'editor')"
    ));
    p.sync();
    let codex = Account {
        account_id: id(3),
        username: "codex".into(),
        email: Email::try_from("codex@agent.invalid".to_string()).unwrap(),
        ..account()
    };

    // The agent edits on the laptop.
    edit(&p.replica, note, None, Some("Tidied by codex."), &codex);
    let local = revisions(&p.replica, note);
    assert!(
        local
            .iter()
            .any(|r| r.field == "content" && r.account_id == Some(id(3)) && r.state == "pending"),
        "the laptop records the agent: {local:?}"
    );

    // Without the agent's key the daemon holds its edit; it never pushes it
    // under Alexander's key.
    let held = p.replica.sync.sync_now(&p.without_key(3)).unwrap();
    assert_eq!(held.held, 1, "{held:?}");
    assert_eq!(content(&p.hub, note), before, "nothing reached the hub");

    // With its key, the edit lands, by the agent.
    let mut link = p.link.clone();
    link.keys.insert(3, codex.clone());
    let report = p.replica.sync.sync_now(&link).unwrap();
    assert_eq!((report.rejected, report.lost, report.held), (0, 0, 0), "{report:?}");
    assert_eq!(content(&p.hub, note), "Tidied by codex.");
    let on_hub = revisions(&p.hub, note);
    let by_agent = on_hub
        .iter()
        .find(|r| r.field == "content" && r.after == Some(json!("Tidied by codex.")))
        .unwrap();
    assert_eq!(by_agent.account_id, Some(id(3)), "the agent, not Alexander");
    assert_eq!(by_agent.device.as_deref(), Some(DEVICE));
    assert_eq!(by_agent.state, "accepted");
    assert!(
        !on_hub
            .iter()
            .any(|r| r.after == Some(json!("Tidied by codex.")) && r.account_id == Some(me.account_id)),
        "the agent's edit is never recorded as Alexander's: {on_hub:?}"
    );

    // A change set claiming to be the agent's, pushed under Alexander's key,
    // is refused by the hub.
    edit(&p.replica, note, None, Some("Again by codex."), &codex);
    let pending = p.replica_repos.revision.list_pending().unwrap();
    assert!(!pending.is_empty());
    let mut forged = p.link.clone();
    forged.keys.insert(3, me.clone());
    let refused = p.replica.sync.sync_now(&forged);
    assert_eq!(content(&p.hub, note), "Tidied by codex.", "{refused:?}");
}

both!(
    agent_on_the_laptop,
    agent_on_the_laptop_on_sqlite,
    agent_on_the_laptop_on_postgres_hub
);
