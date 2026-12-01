//! Breadcrumb routes through the service and real repositories (Z288). No production data.
use super::{postgres::get_postgres_repos, sqlite::get_sqlite_repos};
use serde_json::json;
use sqlx::{postgres::PgPoolOptions, sqlite::SqlitePoolOptions};
use std::sync::Arc;
use testcontainers_modules::{
    postgres::Postgres,
    testcontainers::{ImageExt, runners::AsyncRunner},
};
use zealot_app::{
    ports::events::{EventPort, NoopEventPort},
    repos::ZealotRepos,
    services::item::{ItemService, ItemServiceError},
};
use zealot_domain::{
    account::Account,
    common::{email::Email, id::Id},
};

fn id(n: i64) -> Id {
    Id::try_from(n).unwrap()
}
fn account() -> Account {
    Account {
        account_id: id(1),
        username: "u".into(),
        email: Email::try_from("u@example.com".to_string()).unwrap(),
        given_name: "".into(),
        surname: "".into(),
        settings: json!({}),
        has_api_key: false,
    }
}
fn service(repos: &ZealotRepos) -> ItemService {
    let events: Arc<dyn EventPort> = Arc::new(NoopEventPort);
    ItemService::new(
        &repos.item,
        &repos.item_attribute_value,
        &repos.item_external_link,
        &repos.item_heading,
        &repos.item_link,
        &repos.item_type,
        &repos.attribute,
        &events,
    )
}

// 1 Root ← 2 Epic ← 3 Ticket; 3 also under 4 Roadmap (a root). 5 and 6 are a
// Parent cycle above 7. 8 belongs to another account and is 3's third Parent.
const SEED: &[&str] = &[
    "INSERT INTO account (account_id, username, email, password) VALUES (1, 'u', 'u@example.com', 'x'), (2, 'v', 'v@example.com', 'x')",
    "INSERT INTO item (item_id, title, content, account_id) VALUES (1, 'Root', '', 1), (2, 'Epic', '', 1), (3, 'Ticket', '', 1), (4, 'Roadmap', '', 1), (5, 'Loop A', '', 1), (6, 'Loop B', '', 1), (7, 'Looped', '', 1), (8, 'Private', '', 2)",
    "INSERT INTO item_item_link (first_item_id, second_item_id, relationship) VALUES (2, 1, 'parent'), (3, 2, 'parent'), (3, 4, 'parent'), (3, 8, 'parent'), (3, 1, 'wikilink'), (7, 5, 'parent'), (5, 6, 'parent'), (6, 5, 'parent')",
];

fn titles(route: &[(Id, String)]) -> Vec<&str> {
    route.iter().map(|(_, t)| t.as_str()).collect()
}

fn verify(repos: ZealotRepos) {
    let svc = service(&repos);
    let user = account();

    let ticket = svc.get_ancestor_paths(&id(3), &user).unwrap();
    assert_eq!(ticket.len(), 2, "two visible routes, the private Parent hidden");
    assert_eq!(titles(&ticket[0]), vec!["Root", "Epic"]);
    assert_eq!(titles(&ticket[1]), vec!["Roadmap"]);

    assert!(svc.get_ancestor_paths(&id(1), &user).unwrap().is_empty());

    let looped = svc.get_ancestor_paths(&id(7), &user).unwrap();
    assert_eq!(looped.len(), 1);
    assert_eq!(titles(&looped[0]), vec!["Loop B", "Loop A"]);

    assert!(matches!(
        svc.get_ancestor_paths(&id(8), &user),
        Err(ItemServiceError::NotFound)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn ancestors_sqlite() {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::migrate!("migrations/sqlite").run(&pool).await.unwrap();
    for statement in SEED {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    verify(get_sqlite_repos(pool));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires Docker"]
async fn ancestors_postgres() {
    let container = Postgres::default().with_tag("16-alpine").start().await.unwrap();
    let port = container.get_host_port_ipv4(5432).await.unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&format!("postgres://postgres:postgres@127.0.0.1:{port}/postgres"))
        .await
        .unwrap();
    sqlx::migrate!("migrations/postgres").run(&pool).await.unwrap();
    for statement in SEED {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    verify(get_postgres_repos(pool));
}
