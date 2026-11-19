//! Z-E17-003: item history, restore, and rollback by user and time.
//!
//! S3 (bad agent) and S3a (restore a deleted item) from the Sync v2 spec run
//! end to end through `ZealotServices`, on SQLite here and on PostgreSQL in
//! the ignored container test.

use std::sync::Arc;

use serde_json::json;
use zealot_app::{
    change_set::now_ms,
    repos::{ZealotRepos, revision::SyncTable},
    services::{
        ZealotServices,
        history::{HistoryError, RollbackStatus},
    },
};
use zealot_domain::{
    account::Account,
    common::{email::Email, id::Id},
    item::UpdateItemDto,
    scope::ScopeRole,
};

use super::revision_tests::{
    Engine, RecordingEvents, account, add_item, id, postgres, services, sqlite, update,
};

fn user(account_id: i64, name: &str) -> Account {
    Account {
        account_id: id(account_id),
        username: name.into(),
        email: Email::try_from(format!("{name}@example.com")).unwrap(),
        settings: json!({}),
        ..account()
    }
}

/// An agent `codex` editing in Alexander's scope, and a viewer `ruth`.
fn setup(engine: &Engine, repos: ZealotRepos) -> (ZealotServices, Account, Account) {
    engine.exec(
        "INSERT INTO account (account_id, username, email, password, kind) VALUES (2, 'codex', 'codex@example.com', 'x', 'agent')",
    );
    engine.exec(
        "INSERT INTO account (account_id, username, email, password, kind) VALUES (3, 'ruth', 'ruth@example.com', 'x', 'agent')",
    );
    let svc = services(repos.clone(), Arc::new(RecordingEvents::default()));
    let scope = repos.scope.get_home_scope(&id(1)).unwrap().unwrap();
    repos.scope.set_member(&scope.scope_id, &id(2), ScopeRole::Editor).unwrap();
    repos.scope.set_member(&scope.scope_id, &id(3), ScopeRole::Viewer).unwrap();
    (svc, user(2, "codex"), user(3, "ruth"))
}

fn write_body(svc: &ZealotServices, item: Id, body: &str, by: &Account) {
    svc.item
        .update_item(
            &item,
            &UpdateItemDto {
                content: Some(body.into()),
                ..update(item)
            },
            by,
        )
        .unwrap();
    // Each edit here stands alone, as if the editor closed in between.
    svc.change_sets.close_sessions(by, None).unwrap();
}

fn body(svc: &ZealotServices, item: Id) -> String {
    svc.item.get_item_by_id(&item, &account()).unwrap().unwrap().content
}

/// Revisions are stamped in milliseconds; make sure "since" falls between
/// two steps.
fn tick() -> i64 {
    std::thread::sleep(std::time::Duration::from_millis(5));
    let t = now_ms();
    std::thread::sleep(std::time::Duration::from_millis(5));
    t
}

/// S3: codex edits 40 bodies wrongly; Alexander then edits 2 of them. The
/// rollback preview shows 38 to restore and 2 skipped, changes nothing, and
/// the rollback restores the 38 and keeps his 2, recorded as him.
async fn bad_agent(engine: Engine, repos: ZealotRepos) {
    let (svc, codex, _) = setup(&engine, repos.clone());
    let items: Vec<Id> = (0..40).map(|i| add_item(&svc, &format!("Note {i}"), &[])).collect();
    let since = tick();
    for item in &items {
        write_body(&svc, *item, "wrong", &codex);
    }
    write_body(&svc, items[0], "mine 0", &account());
    write_body(&svc, items[1], "mine 1", &account());

    let revisions = engine.scalar("SELECT COUNT(*) FROM revision");
    let preview = svc.history.rollback_preview("codex", since, &account()).unwrap();
    assert_eq!(engine.scalar("SELECT COUNT(*) FROM revision"), revisions, "preview wrote");
    assert_eq!(body(&svc, items[5]), "wrong");
    assert_eq!((preview.restored, preview.partial, preview.skipped), (38, 0, 2));
    let skipped: Vec<i64> = preview
        .rows
        .iter()
        .filter(|r| r.status == RollbackStatus::Skipped)
        .map(|r| r.row_id)
        .collect();
    assert_eq!(skipped, vec![i64::from(items[0]), i64::from(items[1])]);
    let kept = &preview.rows.iter().find(|r| r.row_id == i64::from(items[0])).unwrap().kept;
    assert_eq!(kept[0].field, "content");
    assert_eq!(kept[0].by.as_deref(), Some("alexander"));

    let result = svc.history.rollback_apply("codex", since, &account()).unwrap();
    assert!(result.applied);
    assert_eq!(result.restored, 38);
    for (i, item) in items.iter().enumerate() {
        let expected = match i {
            0 => "mine 0".to_string(),
            1 => "mine 1".to_string(),
            _ => format!("Note {i} body"),
        };
        assert_eq!(body(&svc, *item), expected);
    }
    // The rollback is new history by Alexander; codex's revisions stay.
    let history = svc.history.item_history(&items[5], &account()).unwrap();
    assert_eq!(history[0].username.as_deref(), Some("alexander"));
    assert_eq!(history[0].changes[0].after, Some(json!("Note 5 body")));
    assert_eq!(history[1].username.as_deref(), Some("codex"));

    // Running it again finds nothing left to undo.
    let again = svc.history.rollback_preview("codex", since, &account()).unwrap();
    assert_eq!((again.restored, again.partial), (0, 0));
    // Alexander's two edits are still his; the 38 already undone drop out.
    assert_eq!(again.skipped, 2);
}

/// S3a, and the rest of rollback's reach: codex deletes an item, creates
/// one, and edits a title and a body where Alexander edits the body after.
/// Rollback restores the deleted item (and so its child) as a new revision by
/// Alexander, deletes the created one, and rolls back the title but keeps his
/// body.
async fn agent_deletes_and_creates(engine: Engine, repos: ZealotRepos) {
    let (svc, codex, _) = setup(&engine, repos.clone());
    let doomed = add_item(&svc, "Doomed", &[]);
    let child = add_item(&svc, "Child", &[]);
    svc.item
        .set_attributes(
            &child,
            &std::collections::HashMap::from([("Parent".into(), json!([i64::from(doomed)]))]),
            &account(),
        )
        .unwrap();
    let mixed = add_item(&svc, "Mixed", &[]);
    let since = tick();

    svc.item.delete_item(&doomed, &codex).unwrap();
    // An agent has no home scope yet, so new items have nowhere to land
    // (Z-E17-004 gives agents a write scope). Owning the scope for a moment
    // stands in for that.
    let scope = repos.scope.get_home_scope(&id(1)).unwrap().unwrap();
    repos.scope.set_member(&scope.scope_id, &id(2), ScopeRole::Owner).unwrap();
    let spam = add_item_as(&svc, "Spam", &codex);
    repos.scope.set_member(&scope.scope_id, &id(2), ScopeRole::Editor).unwrap();
    svc.item
        .update_item(
            &mixed,
            &UpdateItemDto {
                title: Some("Mixed by codex".into()),
                content: Some("codex body".into()),
                ..update(mixed)
            },
            &codex,
        )
        .unwrap();
    svc.change_sets.close_sessions(&codex, None).unwrap();
    write_body(&svc, mixed, "my body", &account());
    assert!(svc.item.get_item_by_id(&doomed, &account()).unwrap().is_none());

    let preview = svc.history.rollback_preview("codex", since, &account()).unwrap();
    let row = |item: Id| preview.rows.iter().find(|r| r.row_id == i64::from(item)).unwrap();
    assert_eq!(row(doomed).status, RollbackStatus::Restored);
    assert_eq!(row(doomed).restored, vec!["deleted"]);
    assert_eq!(row(spam).restored, vec!["created"]);
    assert_eq!(row(mixed).status, RollbackStatus::Partial);
    assert_eq!(row(mixed).restored, vec!["title"]);
    assert_eq!(row(mixed).kept[0].field, "content");

    svc.history.rollback_apply("codex", since, &account()).unwrap();
    let restored = svc.item.get_item_by_id(&doomed, &account()).unwrap().unwrap();
    assert_eq!(restored.title, "Doomed");
    // Its child shows under it again: hidden, never removed.
    let children = svc.item.get_children(&doomed, &account()).unwrap();
    assert_eq!(children.iter().map(|c| c.item_id).collect::<Vec<_>>(), vec![child]);
    assert!(svc.item.get_item_by_id(&spam, &account()).unwrap().is_none());
    let mixed_now = svc.item.get_item_by_id(&mixed, &account()).unwrap().unwrap();
    assert_eq!((mixed_now.title.as_str(), mixed_now.content.as_str()), ("Mixed", "my body"));

    let revisions = repos.revision.list_for_row(SyncTable::Item, &doomed).unwrap();
    let undelete = revisions.last().unwrap();
    assert_eq!(undelete.field, "deleted");
    assert_eq!(undelete.after, None);
    assert_eq!(undelete.account_id, Some(id(1)));
}

fn add_item_as(svc: &ZealotServices, title: &str, by: &Account) -> Id {
    svc.item
        .add_item(
            &zealot_domain::item::AddItemDto {
                title: title.into(),
                content: String::new(),
                attributes: None,
                types: None,
                links: None,
            },
            by,
        )
        .unwrap()
        .unwrap()
        .item_id
}

/// R9: history lists changes newest first; restoring a version or one field
/// is a new revision, and restoring a deleted item's version brings it back.
async fn restore(engine: Engine, repos: ZealotRepos) {
    let (svc, _, ruth) = setup(&engine, repos.clone());
    let item = add_item(&svc, "Draft", &[]);
    write_body(&svc, item, "v2", &account());
    svc.item
        .update_item(
            &item,
            &UpdateItemDto {
                title: Some("Draft 3".into()),
                content: Some("v3".into()),
                ..update(item)
            },
            &account(),
        )
        .unwrap();
    svc.change_sets.close_sessions(&account(), None).unwrap();

    let history = svc.history.item_history(&item, &account()).unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(history[0].changes.len(), 2);
    let v2 = history[1].changes[0].revision_id;
    let v3_title = history[0].changes.iter().find(|c| c.field == "title").unwrap().revision_id;

    // A viewer can read history but not restore.
    assert!(matches!(
        svc.history.restore_version(v2, &ruth),
        Err(HistoryError::Forbidden(_))
    ));
    assert!(svc.history.item_history(&item, &ruth).is_ok());

    // Revert one field: only the title goes back.
    assert_eq!(svc.history.revert_field(v3_title, &account()).unwrap(), vec!["title"]);
    let now = svc.item.get_item_by_id(&item, &account()).unwrap().unwrap();
    assert_eq!((now.title.as_str(), now.content.as_str()), ("Draft", "v3"));

    // Restore a version: every field as it was right after that change.
    svc.history.restore_version(v2, &account()).unwrap();
    assert_eq!(body(&svc, item), "v2");
    let history = svc.history.item_history(&item, &account()).unwrap();
    assert_eq!(history.len(), 5, "restores add history, never rewrite it");

    // A deleted item's version restores it.
    svc.item.delete_item(&item, &account()).unwrap();
    let history = svc.history.item_history(&item, &account()).unwrap();
    let before_delete = history[1].changes[0].revision_id;
    svc.history.restore_version(before_delete, &account()).unwrap();
    assert_eq!(body(&svc, item), "v2");
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_agent_on_sqlite() {
    let (engine, repos) = sqlite().await;
    bad_agent(engine, repos).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_deletes_and_creates_on_sqlite() {
    let (engine, repos) = sqlite().await;
    agent_deletes_and_creates(engine, repos).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restore_on_sqlite() {
    let (engine, repos) = sqlite().await;
    restore(engine, repos).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts a PostgreSQL container; requires a running Docker daemon"]
async fn history_on_postgres() {
    let (engine, repos, _container) = postgres().await;
    bad_agent(engine.clone(), repos.clone()).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts a PostgreSQL container; requires a running Docker daemon"]
async fn rollback_reach_on_postgres() {
    let (engine, repos, _container) = postgres().await;
    agent_deletes_and_creates(engine.clone(), repos.clone()).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts a PostgreSQL container; requires a running Docker daemon"]
async fn restore_on_postgres() {
    let (engine, repos, _container) = postgres().await;
    restore(engine, repos).await;
}
