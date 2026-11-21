//! Users and scopes (Z-E17-001, Sync v2 Design §2): every person gets a home
//! scope they own, new rows land in it, rows are read by scope membership
//! rather than by creator, and the 0028 migration backfills existing data.
//!
//! The PostgreSQL tests start a throwaway container, so they are `#[ignore]`d:
//! `cargo test -p zealot-infra scope_tests -- --ignored` (needs Docker).

use sqlx::{PgPool, SqlitePool, postgres::PgPoolOptions, sqlite::SqlitePoolOptions};
use testcontainers_modules::{
    postgres::Postgres,
    testcontainers::{ImageExt, runners::AsyncRunner},
};
use zealot_app::repos::ZealotRepos;
use zealot_domain::{
    account::Account,
    common::{email::Email, id::Id},
    item::AddItemCoreDto,
    scope::{ScopeRole, UserKind},
};

use crate::repos::{postgres::get_postgres_repos, sqlite::get_sqlite_repos};

/// Two people and one agent. The agent gets no home scope of its own.
const ACCOUNTS: &str = "INSERT INTO account (account_id, username, email, password, kind) VALUES
    (1, 'alexander', 'a@example.com', 'x', 'person'),
    (2, 'wife', 'w@example.com', 'x', 'person'),
    (3, 'codex', 'c@example.com', 'x', 'agent')";

fn id(raw: i64) -> Id {
    Id::try_from(raw).unwrap()
}

fn account(raw: i64) -> Account {
    Account {
        account_id: id(raw),
        username: format!("u{raw}"),
        email: Email::try_from(format!("u{raw}@example.com")).unwrap(),
        given_name: String::new(),
        surname: String::new(),
        settings: serde_json::json!({}),
        has_api_key: false,
    }
}

fn titles(repos: &ZealotRepos, who: i64) -> Vec<String> {
    let mut titles: Vec<String> = repos
        .item
        .get_recent_items(100, 0, &account(who))
        .unwrap()
        .into_iter()
        .map(|item| item.title)
        .collect();
    titles.sort();
    titles
}

fn add(repos: &ZealotRepos, who: i64, title: &str) -> Id {
    repos
        .item
        .add_item(&AddItemCoreDto { title: title.into(), content: String::new() }, &account(who))
        .unwrap()
        .unwrap()
        .item_id
}

/// The behaviour every engine must share.
fn check_scopes(repos: ZealotRepos) {
    let scopes = &repos.scope;

    // Each person owns a home scope named after them; the agent has none yet.
    let home1 = scopes.get_home_scope(&id(1)).unwrap().unwrap();
    let home2 = scopes.get_home_scope(&id(2)).unwrap().unwrap();
    assert_eq!(home1.name, "alexander");
    assert_eq!(home2.name, "wife");
    assert_ne!(home1.scope_id, home2.scope_id);
    assert!(scopes.get_home_scope(&id(3)).unwrap().is_none());
    assert_eq!(scopes.get_role(&home1.scope_id, &id(1)).unwrap(), Some(ScopeRole::Owner));
    assert_eq!(scopes.get_role(&home1.scope_id, &id(2)).unwrap(), None);

    // New items land in the creator's home scope; others can't see them.
    let journal = add(&repos, 1, "Journal");
    add(&repos, 2, "Recipes");
    assert_eq!(titles(&repos, 1), vec!["Journal"]);
    assert_eq!(titles(&repos, 2), vec!["Recipes"]);
    assert!(repos.item.get_item_by_id(&journal, &account(2)).unwrap().is_none());

    // Joining a scope shows its rows, whoever created them (Spec R6).
    scopes.set_member(&home1.scope_id, &id(2), ScopeRole::Editor).unwrap();
    scopes.set_member(&home1.scope_id, &id(3), ScopeRole::Editor).unwrap();
    assert_eq!(titles(&repos, 2), vec!["Journal", "Recipes"]);
    assert!(repos.item.get_item_by_id(&journal, &account(2)).unwrap().is_some());
    assert_eq!(titles(&repos, 3), vec!["Journal"]);

    let members = scopes.list_members(&home1.scope_id).unwrap();
    let summary: Vec<_> = members.iter().map(|m| (m.username.as_str(), m.kind, m.role)).collect();
    assert_eq!(
        summary,
        vec![
            ("alexander", UserKind::Person, ScopeRole::Owner),
            ("wife", UserKind::Person, ScopeRole::Editor),
            ("codex", UserKind::Agent, ScopeRole::Editor),
        ]
    );
    let theirs = scopes.list_scopes_for_account(&id(2)).unwrap();
    let theirs: Vec<_> = theirs.iter().map(|m| (m.scope.name.as_str(), m.role)).collect();
    assert_eq!(theirs, vec![("alexander", ScopeRole::Editor), ("wife", ScopeRole::Owner)]);

    // A role change is an update, not a second membership.
    scopes.set_member(&home1.scope_id, &id(2), ScopeRole::Viewer).unwrap();
    assert_eq!(scopes.get_role(&home1.scope_id, &id(2)).unwrap(), Some(ScopeRole::Viewer));
    assert_eq!(scopes.list_members(&home1.scope_id).unwrap().len(), 3);

    // Leaving hides the rows again.
    scopes.remove_member(&home1.scope_id, &id(2)).unwrap();
    assert_eq!(titles(&repos, 2), vec!["Recipes"]);

    // An explicit scope and a rename.
    let shared = scopes.create_scope("Family", &id(1)).unwrap();
    scopes.rename_scope(&shared.scope_id, "Household").unwrap();
    let names: Vec<_> = scopes
        .list_scopes_for_account(&id(1))
        .unwrap()
        .into_iter()
        .map(|m| m.scope.name)
        .collect();
    assert_eq!(names, vec!["alexander", "Household"]);
    // The home scope is still the oldest one owned.
    assert_eq!(scopes.get_home_scope(&id(1)).unwrap().unwrap(), home1);

    // Deleting an account takes the scopes it owns alone, and only those.
    scopes.set_member(&home2.scope_id, &id(1), ScopeRole::Editor).unwrap();
    repos.account.delete_account(&id(2)).unwrap();
    assert_eq!(titles(&repos, 1), vec!["Journal"]);
    let left: Vec<_> = scopes
        .list_scopes_for_account(&id(1))
        .unwrap()
        .into_iter()
        .map(|m| m.scope.name)
        .collect();
    assert_eq!(left, vec!["alexander", "wife", "Household"]);
}

const COUNT_UNSCOPED: &str = "SELECT
      (SELECT COUNT(*) FROM item WHERE scope_id IS NULL)
    + (SELECT COUNT(*) FROM rule WHERE scope_id IS NULL)
    + (SELECT COUNT(*) FROM time_block WHERE scope_id IS NULL)
    + (SELECT COUNT(*) FROM statistic_entry WHERE scope_id IS NULL)
    + (SELECT COUNT(*) FROM item_type WHERE (scope_id IS NULL) <> (account_id IS NULL))
    + (SELECT COUNT(*) FROM attribute_kind WHERE (scope_id IS NULL) <> (account_id IS NULL))";

/// Data written before 0028, by the schema of the time.
const OLD_DATA: &[&str] = &[
    "INSERT INTO account (account_id, username, email, password) VALUES
        (1, 'Alexander', 'a@example.com', 'x'), (2, 'other', 'o@example.com', 'x')",
    "INSERT INTO item (item_id, title, content, account_id) VALUES
        (10, 'Journal', '', 1), (11, 'Plan', '', 1), (20, 'Theirs', '', 2)",
    "INSERT INTO item_type (type_id, name, description, account_id) VALUES (500, 'Book', '', 1)",
    "INSERT INTO item_item_type_link (item_id, type_id) VALUES (10, 500), (11, 500)",
    "INSERT INTO attribute_kind (account_id, key, description, base_type, is_system, config)
        VALUES (1, 'Mood', '', 'text', false, '{}')",
    "INSERT INTO time_block (item_id, date, start_min, end_min, note, account_id)
        VALUES (11, '2026-11-18', 600, 630, '', 1)",
    "INSERT INTO api_key (api_key_id, account_id, key_hash, label) VALUES
        (7, 1, 'h7', 'Desktop'), (8, 1, 'h8', 'Desktop'), (9, 1, 'h9', 'Ledger'), (5, 2, 'h5', 'Desktop')",
];


async fn sqlite_before_0028() -> (SqlitePool, sqlx::migrate::Migrator) {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    let migrator = sqlx::migrate!("migrations/sqlite");
    let before: Vec<_> = migrator.iter().filter(|m| m.version < 28).cloned().collect();
    sqlx::migrate::Migrator { migrations: before.into(), ..sqlx::migrate::Migrator::DEFAULT }
        .run(&pool)
        .await
        .unwrap();
    (pool, migrator)
}

async fn postgres_container() -> (PgPool, impl Drop) {
    let container = Postgres::default().with_tag("16-alpine").start().await.unwrap();
    let port = container.get_host_port_ipv4(5432).await.unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&format!("postgres://postgres:postgres@127.0.0.1:{port}/postgres"))
        .await
        .unwrap();
    (pool, container)
}

#[tokio::test(flavor = "multi_thread")]
async fn scopes_on_sqlite() {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::migrate!("migrations/sqlite").run(&pool).await.unwrap();
    sqlx::query(ACCOUNTS).execute(&pool).await.unwrap();
    check_scopes(get_sqlite_repos(pool));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts a PostgreSQL container; requires a running Docker daemon"]
async fn scopes_on_postgres() {
    let (pool, _container) = postgres_container().await;
    sqlx::migrate!("migrations/postgres").run(&pool).await.unwrap();
    sqlx::query(ACCOUNTS).execute(&pool).await.unwrap();
    check_scopes(get_postgres_repos(pool));
}

#[tokio::test(flavor = "multi_thread")]
async fn migration_backfills_scopes_on_sqlite() {
    let (pool, migrator) = sqlite_before_0028().await;
    for statement in OLD_DATA {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    migrator.run(&pool).await.unwrap();

    let unscoped: i64 = sqlx::query_scalar(COUNT_UNSCOPED).fetch_one(&pool).await.unwrap();
    assert_eq!(unscoped, 0);
    let scopes: Vec<(i64, String)> =
        sqlx::query_as("SELECT scope_id, name FROM scope ORDER BY scope_id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(scopes, vec![(1, "Alexander".into()), (2, "other".into())]);
    let item_scopes: Vec<(i64, i64)> =
        sqlx::query_as("SELECT item_id, scope_id FROM item ORDER BY item_id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(item_scopes, vec![(10, 1), (11, 1), (20, 2)]);
    let counts: Vec<(i64, i64, i64)> =
        sqlx::query_as("SELECT scope_id, type_id, total_count FROM item_type_count")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(counts, vec![(1, 500, 2)]);

    // The app reads it as before, and a new account after the migration gets
    // the next scope.
    let repos = get_sqlite_repos(pool.clone());
    assert_eq!(titles(&repos, 1), vec!["Journal", "Plan"]);
    sqlx::query("INSERT INTO account (username, email, password) VALUES ('new', 'n@example.com', 'x')")
        .execute(&pool)
        .await
        .unwrap();
    let new_user = repos.account.get_account_by_username("new").unwrap().unwrap();
    let newest = repos.scope.get_home_scope(&new_user.account_id).unwrap().unwrap();
    assert_eq!((i64::from(newest.scope_id), newest.name.as_str()), (3, "new"));
    // 0030 gave each migrated scope a rules user, an editor (Z-E17-004).
    let rules: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT m.scope_id, a.username, m.role FROM account a
         JOIN scope_member m ON m.account_id = a.account_id
         WHERE a.kind = 'rules' ORDER BY m.scope_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rules,
        vec![
            (1, "Rules (Alexander)".into(), "editor".into()),
            (2, "Rules (other)".into(), "editor".into()),
        ]
    );
    // ...and kept every key, with device names unique per user.
    let keys: Vec<(i64, i64, String)> =
        sqlx::query_as("SELECT api_key_id, account_id, device FROM api_key ORDER BY api_key_id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        keys,
        vec![
            (5, 2, "Desktop".into()),
            (7, 1, "Desktop".into()),
            (8, 1, "Desktop #8".into()),
            (9, 1, "Ledger".into()),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts a PostgreSQL container; requires a running Docker daemon"]
async fn migration_backfills_scopes_and_widens_ids_on_postgres() {
    let (pool, _container) = postgres_container().await;
    let migrator = sqlx::migrate!("migrations/postgres");
    let before: Vec<_> = migrator.iter().filter(|m| m.version < 27).cloned().collect();
    sqlx::migrate::Migrator { migrations: before.into(), ..sqlx::migrate::Migrator::DEFAULT }
        .run(&pool)
        .await
        .unwrap();
    for statement in OLD_DATA {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    sqlx::query("SELECT setval('account_account_id_seq', 2)").execute(&pool).await.unwrap();
    migrator.run(&pool).await.unwrap();

    let narrow: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM information_schema.columns
         WHERE table_schema = current_schema() AND data_type = 'integer' AND column_name LIKE '%\\_id'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(narrow, 0, "every *_id column is bigint");
    let narrow_sequences: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pg_sequences WHERE data_type = 'integer'::regtype")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(narrow_sequences, 0);

    let unscoped: i64 = sqlx::query_scalar(COUNT_UNSCOPED).fetch_one(&pool).await.unwrap();
    assert_eq!(unscoped, 0);
    let item_scopes: Vec<(i64, i64)> =
        sqlx::query_as("SELECT item_id, scope_id FROM item ORDER BY item_id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(item_scopes, vec![(10, 1), (11, 1), (20, 2)]);
    let counts: Vec<(i64, i64, i64)> =
        sqlx::query_as("SELECT scope_id, type_id, total_count FROM item_type_count")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(counts, vec![(1, 500, 2)]);

    // IDs above 32 bits now work end to end.
    sqlx::query("UPDATE id_counter SET next_id = 5000000001").execute(&pool).await.unwrap();
    let repos = get_postgres_repos(pool.clone());
    let big = add(&repos, 1, "Big");
    assert_eq!(i64::from(big), 5_000_000_001);
    assert!(repos.item.get_item_by_id(&big, &account(1)).unwrap().is_some());
    assert_eq!(titles(&repos, 1), vec!["Big", "Journal", "Plan"]);

    sqlx::query("INSERT INTO account (username, email, password) VALUES ('new', 'n@example.com', 'x')")
        .execute(&pool)
        .await
        .unwrap();
    let new_user = repos.account.get_account_by_username("new").unwrap().unwrap();
    let newest = repos.scope.get_home_scope(&new_user.account_id).unwrap().unwrap();
    assert_eq!((i64::from(newest.scope_id), newest.name.as_str()), (3, "new"));
    // 0030 gave each migrated scope a rules user, an editor (Z-E17-004).
    let rules: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT m.scope_id, a.username, m.role FROM account a
         JOIN scope_member m ON m.account_id = a.account_id
         WHERE a.kind = 'rules' ORDER BY m.scope_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rules,
        vec![
            (1, "Rules (Alexander)".into(), "editor".into()),
            (2, "Rules (other)".into(), "editor".into()),
        ]
    );
    // ...and kept every key, with device names unique per user.
    let keys: Vec<(i64, i64, String)> =
        sqlx::query_as("SELECT api_key_id, account_id, device FROM api_key ORDER BY api_key_id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        keys,
        vec![
            (5, 2, "Desktop".into()),
            (7, 1, "Desktop".into()),
            (8, 1, "Desktop #8".into()),
            (9, 1, "Ledger".into()),
        ]
    );
}

// ----- Z-E17-012: legacy system types (0034) -----

/// System types from the old schema that no migration creates ("Tracker" in
/// production), added before the Sync v2 migrations, as production has them.
const LEGACY_TYPES: &[&str] = &[
    "INSERT INTO item_type (type_id, name, description, account_id) VALUES
        (900, 'Tracker', '', NULL), (901, 'Habit', '', NULL)",
    "INSERT INTO item_item_type_link (item_id, type_id) VALUES (20, 900), (10, 900), (11, 900)",
];

/// (type_id, name, scope_id, account_id) of every type, by ID.
const TYPES: &str = "SELECT type_id, name, scope_id, account_id FROM item_type
    WHERE type_id >= 500 OR name IN ('Plan', 'Tracker') ORDER BY type_id";

type TypeRow = (i64, String, Option<i64>, Option<i64>);

fn legacy_expected(plan: TypeRow) -> Vec<TypeRow> {
    vec![
        plan,
        (500, "Book".into(), Some(1), Some(1)),
        // Used by two of scope 1's items and one of scope 2's: scope 1's.
        (900, "Tracker".into(), Some(1), Some(1)),
        // Unused: the first scope's.
        (901, "Habit".into(), Some(1), Some(1)),
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn legacy_system_types_become_scope_types_on_sqlite() {
    let (pool, migrator) = sqlite_before_0028().await;
    for statement in OLD_DATA.iter().chain(LEGACY_TYPES) {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    migrator.run(&pool).await.unwrap();
    let types: Vec<TypeRow> = sqlx::query_as(TYPES).fetch_all(&pool).await.unwrap();
    let plan = types[0].clone();
    assert_eq!((plan.1.as_str(), plan.2, plan.3), ("Plan", None, None), "Plan stays a system type");
    assert_eq!(types, legacy_expected(plan));
    let unscoped: i64 = sqlx::query_scalar(COUNT_UNSCOPED).fetch_one(&pool).await.unwrap();
    assert_eq!(unscoped, 0);
    // Only the binary's own system types are left to travel by name.
    let repos = get_sqlite_repos(pool);
    let system: Vec<String> = repos.sync.system_types().unwrap().into_iter().map(|r| r.name).collect();
    assert!(!system.iter().any(|n| n == "Tracker" || n == "Habit"), "{system:?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts a PostgreSQL container; requires a running Docker daemon"]
async fn legacy_system_types_become_scope_types_on_postgres() {
    let (pool, _container) = postgres_container().await;
    let migrator = sqlx::migrate!("migrations/postgres");
    let before: Vec<_> = migrator.iter().filter(|m| m.version < 27).cloned().collect();
    sqlx::migrate::Migrator { migrations: before.into(), ..sqlx::migrate::Migrator::DEFAULT }
        .run(&pool)
        .await
        .unwrap();
    for statement in OLD_DATA.iter().chain(LEGACY_TYPES) {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    sqlx::query("SELECT setval('account_account_id_seq', 2)").execute(&pool).await.unwrap();
    migrator.run(&pool).await.unwrap();
    let types: Vec<TypeRow> = sqlx::query_as(TYPES).fetch_all(&pool).await.unwrap();
    let plan = types[0].clone();
    assert_eq!((plan.1.as_str(), plan.2, plan.3), ("Plan", None, None), "Plan stays a system type");
    assert_eq!(types, legacy_expected(plan));
    let unscoped: i64 = sqlx::query_scalar(COUNT_UNSCOPED).fetch_one(&pool).await.unwrap();
    assert_eq!(unscoped, 0);
}
