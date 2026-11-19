//! Z-E17-006: push, pull, per-field merge and conflicts between a hub and a
//! replica (Spec S1, S2, S7, R15–R17).
//!
//! The replica starts as a copy of the hub's database turned into a replica,
//! the way a device bootstraps; the hub client calls the hub's service
//! directly instead of over HTTP.

use std::{collections::HashMap, sync::Arc};

use serde_json::{Value, json};
use zealot_app::{
    change_set::ChangeOptions,
    repos::{
        ZealotRepos,
        revision::{Revision, SyncTable},
        sync::LEASE_SIZE,
    },
    services::{
        ZealotServices,
        sync::{HubError, HubPort, SyncReport},
    },
    sync::{ChangeSetOutcome, PullPage, PushResult, WireChangeSet, WireRevision},
};
use zealot_domain::{
    account::Account, common::email::Email, common::id::Id, item::UpdateItemDto, scope::ScopeRole,
    time_block::CreateTimeBlockDto,
};

use super::revision_tests::{
    Engine, RecordingEvents, account, add_item, block, id, postgres, services, sqlite,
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
struct LocalHub {
    hub: ZealotServices,
    keys: HashMap<i64, Account>,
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
            .push(account, Some(DEVICE), change_sets.to_vec())
            .map_err(|e| HubError::Refused(e.to_string()))
    }

    fn pull(&self, scope_id: i64, after: i64, limit: i64) -> Result<PullPage, HubError> {
        self.hub
            .sync
            .pull(&account(), scope_id, after, limit)
            .map_err(|e| HubError::Refused(e.to_string()))
    }
}

struct Pair {
    hub_engine: Engine,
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
        }
    }
}

const GUEST: &str = "INSERT INTO account (account_id, username, email, password, kind) VALUES (2, 'guest', 'g@example.com', '', 'agent')";

/// A hub with a viewer user (2) in account 1's scope, and a fresh replica
/// holding a lease issued to the laptop, caught up by its first pull (the
/// snapshot bootstrap is Z-E17-007's).
async fn pair(hub_engine: Engine, hub_repos: ZealotRepos) -> Pair {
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
    let hub = svc(&hub_repos);

    let (replica_engine, replica_repos) = sqlite().await;
    replica_engine.exec(GUEST);
    let replica_scope = replica_repos
        .scope
        .get_home_scope(&id(1))
        .unwrap()
        .unwrap()
        .scope_id;
    assert_eq!(replica_scope, scope, "both start with the same scope");
    replica_repos
        .scope
        .set_member(&scope, &id(2), ScopeRole::Viewer)
        .unwrap();
    replica_repos.sync.make_replica().unwrap();
    // The replica's own history starts at the hub's.
    replica_engine.exec("DELETE FROM revision");
    let lease = hub.sync.issue_lease(&account(), Some(DEVICE)).unwrap();
    let replica = svc(&replica_repos);
    replica.sync.install_lease(&lease).unwrap();

    let link = LocalHub {
        hub: hub.clone(),
        keys: HashMap::from([(1, account()), (2, viewer())]),
    };
    let p = Pair {
        hub_engine,
        hub,
        replica,
        replica_repos,
        link,
    };
    let first = p.sync();
    assert_eq!(first.pushed, 0, "{first:?}");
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
