//! Z-E17-005: one ID counter, ID leases, the hub sequence, promotion, and
//! system types and kinds by name on the wire.

use std::{collections::HashSet, sync::Arc};

use serde_json::json;
use zealot_app::{
    repos::{
        ZealotRepos,
        revision::{Revision, SyncTable},
        sync::{IdLease, LEASE_SIZE, LeaseState, NodeRole, PROMOTION_JUMP, SystemRow},
    },
    services::{ZealotServices, sync::SyncError},
    sync::{SystemNames, from_wire, to_wire},
};
use zealot_domain::{account::Account, comment::AddCommentDto, common::id::Id, item::AddItemDto};

use super::revision_tests::{
    Engine, RecordingEvents, account, add_item, block, id, postgres, services, sqlite,
};

fn svc(repos: &ZealotRepos) -> ZealotServices {
    services(repos.clone(), Arc::new(RecordingEvents::default()))
}

fn try_add_item(svc: &ZealotServices, title: &str, by: &Account) -> Result<Id, String> {
    svc.item
        .add_item(
            &AddItemDto {
                title: title.into(),
                content: String::new(),
                attributes: None,
                types: None,
                links: None,
            },
            by,
        )
        .map(|item| item.unwrap().item_id)
        .map_err(|e| format!("{e:?}"))
}

fn add_comment(svc: &ZealotServices, item: Id) -> Id {
    block(svc.comment.add_comment(
        &AddCommentDto {
            item_id: i64::from(item),
            timestamp: "2026-11-19 10:00:00".into(),
            content: "note".into(),
        },
        &account(),
    ))
    .unwrap()
    .unwrap()
    .comment_id
}

/// Every ID this database gave out at or above `from`, in any synced table.
fn ids_from(engine: &Engine, from: i64) -> Vec<i64> {
    let mut ids = Vec::new();
    for (table, pk) in [
        ("item", "item_id"),
        ("comment", "comment_id"),
        ("time_block", "block_id"),
        ("statistic_entry", "statistic_entry_id"),
        ("repeat_entry", "repeat_id"),
        ("item_type", "type_id"),
        ("attribute_kind", "kind_id"),
        ("rule", "rule_id"),
    ] {
        let sql = format!("SELECT {pk} FROM {table} WHERE {pk} >= {from}");
        ids.extend(
            block(async {
                match engine {
                    Engine::Sqlite(pool) => {
                        sqlx::query_scalar::<_, i64>(&sql).fetch_all(pool).await
                    }
                    Engine::Postgres(pool) => {
                        sqlx::query_scalar::<_, i64>(&sql).fetch_all(pool).await
                    }
                }
            })
            .unwrap(),
        );
    }
    ids
}

fn assert_disjoint(leases: &[IdLease]) {
    let mut sorted: Vec<_> = leases.iter().map(|l| (l.start_id, l.end_id)).collect();
    sorted.sort();
    for pair in sorted.windows(2) {
        assert!(pair[0].1 <= pair[1].0, "leases overlap: {pair:?}");
    }
}

/// Many devices ask the hub for leases at once while the hub creates its own
/// rows: no two leases overlap, and none holds an ID the hub used.
async fn concurrent_leases(engine: Engine, repos: ZealotRepos) {
    let start = repos.sync.id_counter().unwrap().next_id;
    let hub = Arc::new(svc(&repos));
    let mut tasks = Vec::new();
    for device in 0..8 {
        let repos = repos.clone();
        tasks.push(tokio::spawn(async move {
            (0..10)
                .map(|_| {
                    repos
                        .sync
                        .issue_lease(&id(1), &format!("device-{device}"), LEASE_SIZE)
                        .unwrap()
                })
                .collect::<Vec<_>>()
        }));
    }
    let mut writers = Vec::new();
    for n in 0..4 {
        let hub = Arc::clone(&hub);
        writers.push(tokio::spawn(async move {
            (0..10)
                .map(|i| try_add_item(&hub, &format!("hub {n}.{i}"), &account()).unwrap())
                .collect::<Vec<_>>()
        }));
    }
    let mut leases = Vec::new();
    for task in tasks {
        leases.extend(task.await.unwrap());
    }
    let mut hub_ids = Vec::new();
    for task in writers {
        hub_ids.extend(task.await.unwrap());
    }

    assert_eq!(leases.len(), 80);
    assert!(
        leases
            .iter()
            .all(|l| l.end_id - l.start_id == LEASE_SIZE && l.start_id >= start)
    );
    assert!(leases.iter().all(|l| l.state == LeaseState::Issued));
    assert_disjoint(&leases);
    for item in &hub_ids {
        let item = i64::from(*item);
        assert!(item >= start);
        assert!(
            !leases
                .iter()
                .any(|l| (l.start_id..l.end_id).contains(&item)),
            "hub used leased ID {item}"
        );
    }
    assert_eq!(ids_from(&engine, start).len(), hub_ids.len());
    assert_eq!(repos.sync.list_leases().unwrap().len(), 80);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn concurrent_leases_on_sqlite() {
    let (engine, repos) = sqlite().await;
    concurrent_leases(engine, repos).await;
}

#[ignore = "starts a PostgreSQL container; requires a running Docker daemon"]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn concurrent_leases_on_postgres() {
    let (engine, repos, _container) = postgres().await;
    concurrent_leases(engine, repos).await;
}

/// A hub and two replicas create rows at the same time, the replicas from
/// small leases they run through and replace: no ID is ever used twice,
/// across databases or tables.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn hub_and_replicas_never_assign_the_same_id() {
    let (hub_engine, hub) = sqlite().await;
    let start = hub.sync.id_counter().unwrap().next_id;
    let mut replicas = Vec::new();
    for _ in 0..2 {
        let (engine, repos) = sqlite().await;
        repos.sync.make_replica().unwrap();
        replicas.push((engine, repos));
    }

    // A replica with no lease can't create anything.
    let refused = try_add_item(&svc(&replicas[0].1), "too soon", &account()).unwrap_err();
    assert!(refused.contains("ID lease used up"), "{refused}");

    // Leases of 7, many per replica, issued concurrently and installed.
    let mut issuing = Vec::new();
    for (n, (_, repos)) in replicas.iter().enumerate() {
        for _ in 0..3 {
            let hub = hub.clone();
            let replica = repos.clone();
            issuing.push(tokio::spawn(async move {
                for _ in 0..10 {
                    let lease = hub
                        .sync
                        .issue_lease(&id(1), &format!("replica-{n}"), 7)
                        .unwrap();
                    replica
                        .sync
                        .install_lease(lease.start_id, lease.end_id)
                        .unwrap();
                }
            }));
        }
    }
    for task in issuing {
        task.await.unwrap();
    }
    for (_, repos) in &replicas {
        let counter = repos.sync.id_counter().unwrap();
        assert_eq!(counter.role, NodeRole::Replica);
        assert_eq!(counter.remaining(), Some(30 * 7));
    }

    // Everyone writes at once: items and comments, which share the counter.
    let mut writers = Vec::new();
    for (n, repos) in std::iter::once(&hub)
        .chain(replicas.iter().map(|(_, r)| r))
        .enumerate()
    {
        for w in 0..3 {
            let svc = svc(repos);
            writers.push(tokio::spawn(async move {
                for i in 0..30 {
                    let item =
                        try_add_item(&svc, &format!("db {n} writer {w} #{i}"), &account()).unwrap();
                    if i % 3 == 0 {
                        add_comment(&svc, item);
                    }
                }
            }));
        }
    }
    for task in writers {
        task.await.unwrap();
    }

    let mut seen = HashSet::new();
    let mut total = 0;
    for (engine, repos) in
        std::iter::once((&hub_engine, &hub)).chain(replicas.iter().map(|(e, r)| (e, r)))
    {
        let ids = ids_from(engine, start);
        assert_eq!(
            ids.len(),
            3 * 40,
            "each database made 90 items and 30 comments"
        );
        total += ids.len();
        seen.extend(ids);
        // Replicas went through lease after lease, and nothing was left
        // behind in the active one's place.
        if repos.sync.id_counter().unwrap().role == NodeRole::Replica {
            let leases = repos.sync.list_leases().unwrap();
            assert!(
                leases
                    .iter()
                    .filter(|l| l.state == LeaseState::Used)
                    .count()
                    >= 10
            );
            assert_eq!(
                repos.sync.id_counter().unwrap().remaining(),
                Some(30 * 7 - 120)
            );
        }
    }
    assert_eq!(seen.len(), total, "an ID was used twice");

    // A replica that runs out stops until the hub issues another lease.
    let replica = &replicas[1].1;
    let r = svc(replica);
    for i in 0..(30 * 7 - 120) {
        try_add_item(&r, &format!("fill {i}"), &account()).unwrap();
    }
    assert!(
        try_add_item(&r, "one too many", &account())
            .unwrap_err()
            .contains("ID lease used up")
    );
    let lease = hub.sync.issue_lease(&id(1), "replica-1", 7).unwrap();
    replica
        .sync
        .install_lease(lease.start_id, lease.end_id)
        .unwrap();
    assert_eq!(
        i64::from(try_add_item(&r, "after renewal", &account()).unwrap()),
        lease.start_id
    );
}

/// The hub numbers the revisions it accepts per scope, with no gaps, and a
/// replica pulls them in that order. A replica's own revisions wait, pending.
async fn hub_sequence(engine: Engine, repos: ZealotRepos) {
    let hub = svc(&repos);
    engine.exec(
        "INSERT INTO account (account_id, username, email, password, kind) VALUES (2, 'wife', 'w@example.com', 'x', 'person')",
    );
    let wife = Account {
        account_id: id(2),
        username: "wife".into(),
        ..account()
    };
    let mine = add_item(&hub, "Mine", &[]);
    try_add_item(&hub, "Hers", &wife).unwrap();
    add_comment(&hub, mine);

    let my_scope = repos
        .scope
        .get_home_scope(&id(1))
        .unwrap()
        .unwrap()
        .scope_id;
    let her_scope = repos
        .scope
        .get_home_scope(&id(2))
        .unwrap()
        .unwrap()
        .scope_id;
    for scope in [my_scope, her_scope] {
        let pulled = repos.revision.list_accepted_after(&scope, 0, 1000).unwrap();
        assert!(!pulled.is_empty());
        let seqs: Vec<i64> = pulled.iter().map(|r| r.hub_seq.unwrap()).collect();
        assert_eq!(
            seqs,
            (1..=pulled.len() as i64).collect::<Vec<_>>(),
            "numbered 1, 2, 3..."
        );
        assert!(
            pulled
                .iter()
                .all(|r| r.state == "accepted" && r.scope_id == scope)
        );
        assert_eq!(
            engine.scalar(&format!(
                "SELECT seq FROM scope WHERE scope_id = {}",
                i64::from(scope)
            )),
            pulled.len() as i64
        );
        // Pulling from a sequence returns only what came after it.
        let after_two = repos.revision.list_accepted_after(&scope, 2, 1000).unwrap();
        assert_eq!(
            after_two.first().and_then(|r| r.hub_seq),
            Some(3).filter(|_| pulled.len() > 2)
        );
        assert_eq!(
            repos
                .revision
                .list_accepted_after(&scope, 0, 2)
                .unwrap()
                .len(),
            2
        );
    }
    // The comment, made after the item, was based on the item's numbers.
    let comment = repos
        .revision
        .list_accepted_after(&my_scope, 0, 1000)
        .unwrap()
        .into_iter()
        .find(|r| r.table == "comment")
        .unwrap();
    assert!(comment.base_seq.unwrap() > 0);
    assert_eq!(comment.base_seq.unwrap() + 1, comment.hub_seq.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn hub_sequence_on_sqlite() {
    let (engine, repos) = sqlite().await;
    hub_sequence(engine, repos).await;
}

#[ignore = "starts a PostgreSQL container; requires a running Docker daemon"]
#[tokio::test(flavor = "multi_thread")]
async fn hub_sequence_on_postgres() {
    let (engine, repos, _container) = postgres().await;
    hub_sequence(engine, repos).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn replica_revisions_wait_for_the_hub() {
    let (engine, repos) = sqlite().await;
    repos.sync.make_replica().unwrap();
    repos.sync.install_lease(500_000, 500_100).unwrap();
    engine.exec("UPDATE scope SET seq = 41");
    let item = add_item(&svc(&repos), "Offline", &[]);
    assert_eq!(i64::from(item), 500_000);
    let revisions = repos.revision.list_for_row(SyncTable::Item, &item).unwrap();
    assert!(!revisions.is_empty());
    assert!(
        revisions
            .iter()
            .all(|r| r.state == "pending" && r.hub_seq.is_none() && r.base_seq == Some(41))
    );
    let scope = repos
        .scope
        .get_home_scope(&id(1))
        .unwrap()
        .unwrap()
        .scope_id;
    assert!(
        repos
            .revision
            .list_accepted_after(&scope, 0, 1000)
            .unwrap()
            .is_empty()
    );
}

/// A replica made the hub jumps its counter 10,000,000 past the highest ID
/// it holds, drops what it had of its leases, and issues leases itself.
#[tokio::test(flavor = "multi_thread")]
async fn promotion_jumps_the_counter() {
    let (engine, repos) = sqlite().await;
    let services = svc(&repos);
    repos.sync.make_replica().unwrap();
    assert!(matches!(
        services.sync.issue_lease(&account(), Some("laptop")),
        Err(SyncError::NotHub)
    ));
    repos.sync.install_lease(70_000, 70_010).unwrap();
    repos.sync.install_lease(90_000, 90_010).unwrap();
    for i in 0..3 {
        add_item(&services, &format!("before {i}"), &[]);
    }
    // A row pulled from another device's lease, higher than anything here.
    engine.exec(
        "INSERT INTO item (item_id, title, content, account_id) VALUES (80_005, 'pulled', '', 1)",
    );

    let next = services.sync.promote().unwrap();
    assert_eq!(next, 80_006 + PROMOTION_JUMP);
    let counter = repos.sync.id_counter().unwrap();
    assert_eq!(
        (counter.role, counter.next_id, counter.end_id),
        (NodeRole::Hub, next, None)
    );
    assert!(
        repos
            .sync
            .list_leases()
            .unwrap()
            .iter()
            .all(|l| l.state == LeaseState::Used)
    );

    assert_eq!(i64::from(add_item(&services, "after", &[])), next);
    let lease = services
        .sync
        .issue_lease(&account(), Some("laptop"))
        .unwrap();
    assert_eq!(lease.start_id, next + 1);
    assert!(matches!(
        services.sync.issue_lease(&account(), None),
        Err(SyncError::NoDevice)
    ));
}

/// Revisions recorded on one install arrive on another whose system types
/// and kinds have different IDs, naming them on the way.
#[tokio::test(flavor = "multi_thread")]
async fn system_types_and_kinds_travel_by_name() {
    let (engine, repos) = sqlite().await;
    let services = svc(&repos);
    let item = add_item(&services, "A plan", &["Plan"]);
    let names = services.sync.system_names().unwrap();

    let types = repos.sync.system_types().unwrap();
    let kinds = repos.sync.system_kinds().unwrap();
    let plan = types.iter().find(|t| t.name == "Plan").unwrap().id;
    let status = kinds.iter().find(|k| k.name == "Status").unwrap().id;
    // Only system rows: a scope's own type is left out.
    engine.exec(
        "INSERT INTO item_type (type_id, name, description, account_id)
         VALUES ((SELECT next_id FROM id_counter WHERE end_id IS NULL OR next_id < end_id), 'Book', '', 1)",
    );
    assert!(
        !repos
            .sync
            .system_types()
            .unwrap()
            .iter()
            .any(|t| t.name == "Book")
    );
    assert_eq!(
        engine.scalar("SELECT COUNT(*) FROM item_type WHERE scope_id IS NULL"),
        types.len() as i64
    );

    // The other install got Plan and Status under other IDs.
    let shift = |rows: &[SystemRow], name: &str| {
        rows.iter()
            .map(|r| SystemRow {
                id: if r.name == name { r.id + 900_000 } else { r.id },
                name: r.name.clone(),
            })
            .collect::<Vec<_>>()
    };
    let other = SystemNames::new(&shift(&types, "Plan"), &shift(&kinds, "Status"));

    let types_rev: Revision = repos
        .revision
        .list_for_row(SyncTable::Item, &item)
        .unwrap()
        .into_iter()
        .find(|r| r.field == "types")
        .unwrap();
    assert_eq!(types_rev.after, Some(json!([plan])));
    let wire = to_wire(&types_rev, &names).unwrap();
    assert_eq!(wire.after, Some(json!([{ "system": "Plan" }])));
    let text = serde_json::to_string(&wire).unwrap();
    assert!(!text.contains(&format!("[{plan}]")));
    let landed = from_wire(serde_json::from_str(&text).unwrap(), &other).unwrap();
    assert_eq!(landed.after, Some(json!([plan + 900_000])));

    // A type's kinds: the system Status kind is named on the wire.
    let kinds_value = json!([[status, "To Do"]]);
    let mut kinds_rev = types_rev.clone();
    kinds_rev.table = "item_type".into();
    kinds_rev.field = "kinds".into();
    kinds_rev.after = Some(kinds_value);
    let wire = to_wire(&kinds_rev, &names).unwrap();
    assert_eq!(wire.after, Some(json!([[{ "system": "Status" }, "To Do"]])));
    assert_eq!(
        from_wire(wire, &other).unwrap().after,
        Some(json!([[status + 900_000, "To Do"]]))
    );
}
