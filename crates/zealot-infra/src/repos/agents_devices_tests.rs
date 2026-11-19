//! Z-E17-004: agent users, one key per user per device, the Devices list,
//! and the device on revisions.

use std::sync::Arc;

use zealot_app::{
    change_set::{set_request_device, with_request_device},
    repos::{ZealotRepos, revision::SyncTable},
    services::{ZealotServices, account::AccountError, common::ServiceError},
};
use zealot_domain::{
    account::{Account, KeyIssue},
    item::{AddItemDto, UpdateItemDto},
};

use super::revision_tests::{
    Engine, RecordingEvents, account, id, postgres, services, sqlite, update,
};

fn add_item_as(svc: &ZealotServices, title: &str, by: &Account) -> zealot_domain::common::id::Id {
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
        .unwrap()
        .unwrap()
        .item_id
}

async fn key_actor(svc: &ZealotServices, key: &str) -> Option<Account> {
    svc.auth
        .authenticate_api_key(key)
        .await
        .ok()
        .and_then(|a| a.account)
}

fn is_error(result: Result<impl std::fmt::Debug, ServiceError<AccountError>>, want: &str) -> bool {
    match result {
        Err(ServiceError::DomainError { err }) => format!("{err:?}").starts_with(want),
        Ok(v) => panic!("expected {want}, got {v:?}"),
    }
}

/// An owner makes agent `codex`, issues it a key for the laptop, and codex
/// writes through that key: it creates and edits items in Alexander's scope,
/// and history shows codex on the laptop. Reissuing replaces the key; a
/// revoked key is refused.
async fn agent_with_device_key(engine: Engine, repos: ZealotRepos) {
    let svc = services(repos.clone(), Arc::new(RecordingEvents::default()));
    let me = account();

    let codex = svc.account.create_agent(&me.account_id, "codex").unwrap();
    assert!(is_error(
        svc.account.create_agent(&me.account_id, "codex"),
        "Invalid"
    ));
    let agents = svc.account.list_agents(&me.account_id).unwrap();
    assert_eq!(
        agents
            .iter()
            .map(|a| a.username.as_str())
            .collect::<Vec<_>>(),
        ["codex"]
    );
    // Agents have no password, so they can't sign in with one.
    assert!(
        repos
            .account
            .get_password_hash_by_username("codex")
            .unwrap()
            .is_none()
    );

    let (first, first_key) = svc
        .account
        .issue_key(&me.account_id, &codex.account_id, "laptop")
        .unwrap();
    assert_eq!(first.device, "laptop");
    let agent = key_actor(&svc, &first_key).await.expect("key works");
    assert_eq!(agent.account_id, codex.account_id);

    // Its writes land in the scope it edits and carry its device.
    let item = with_request_device(async {
        let actor = svc.auth.authenticate_api_key(&first_key).await.unwrap();
        set_request_device(actor.device.clone());
        let agent = actor.account.unwrap();
        let item = add_item_as(&svc, "From codex", &agent);
        svc.item
            .update_item(
                &item,
                &UpdateItemDto {
                    content: Some("written by codex".into()),
                    ..update(item)
                },
                &agent,
            )
            .unwrap();
        item
    })
    .await;
    let home = repos.scope.get_home_scope(&me.account_id).unwrap().unwrap();
    assert_eq!(
        engine.scalar(&format!(
            "SELECT scope_id FROM item WHERE item_id = {}",
            i64::from(item)
        )),
        i64::from(home.scope_id)
    );
    let history = svc.history.item_history(&item, &me).unwrap();
    assert!(!history.is_empty());
    for entry in &history {
        assert_eq!(entry.username.as_deref(), Some("codex"));
        assert_eq!(entry.device.as_deref(), Some("laptop"));
    }
    let revisions = repos.revision.list_for_row(SyncTable::Item, &item).unwrap();
    assert!(
        revisions
            .iter()
            .all(|r| r.account_id == Some(codex.account_id))
    );

    // The key was noted as used.
    let devices = svc.account.list_devices(&me.account_id).unwrap();
    let laptop = devices
        .iter()
        .find(|d| d.api_key_id == first.api_key_id)
        .unwrap();
    assert_eq!(
        (laptop.username.as_str(), laptop.user_kind.as_str()),
        ("codex", "agent")
    );
    assert!(laptop.last_used_at.is_some());

    // Reissuing for the same device revokes the old key.
    let (second, second_key) = svc
        .account
        .issue_key(&me.account_id, &codex.account_id, "laptop")
        .unwrap();
    assert_eq!(second.device, "laptop");
    assert!(
        key_actor(&svc, &first_key).await.is_none(),
        "old key still works"
    );
    assert!(key_actor(&svc, &second_key).await.is_some());
    let laptops = svc
        .account
        .list_devices(&me.account_id)
        .unwrap()
        .into_iter()
        .filter(|d| d.account_id == codex.account_id)
        .count();
    assert_eq!(laptops, 1);

    // Revoking from the Devices list refuses the key at once.
    svc.account
        .revoke_api_key(&second.api_key_id, &me.account_id)
        .unwrap();
    assert!(
        key_actor(&svc, &second_key).await.is_none(),
        "revoked key works"
    );
    assert!(is_error(
        svc.account
            .revoke_api_key(&second.api_key_id, &me.account_id),
        "NotFound"
    ));

    // An agent can't issue keys, for itself or for anyone else.
    assert!(is_error(
        svc.account
            .issue_key(&codex.account_id, &me.account_id, "x"),
        "Forbidden"
    ));
    assert!(is_error(
        svc.account.create_agent(&codex.account_id, "claude"),
        "Forbidden"
    ));
}

/// A sign-in names its key generically ("Desktop"), so a second sign-in
/// takes "Desktop 2" and both keep working.
async fn sign_in_keys_never_collide(_engine: Engine, repos: ZealotRepos) {
    let svc = services(repos, Arc::new(RecordingEvents::default()));
    let me = account();
    let (a, key_a) = svc
        .account
        .generate_api_key(&me.account_id, "Desktop", KeyIssue::NewDevice)
        .unwrap();
    let (b, key_b) = svc
        .account
        .generate_api_key(&me.account_id, "Desktop", KeyIssue::NewDevice)
        .unwrap();
    assert_eq!(
        (a.device.as_str(), b.device.as_str()),
        ("Desktop", "Desktop 2")
    );
    assert!(key_actor(&svc, &key_a).await.is_some());
    assert!(key_actor(&svc, &key_b).await.is_some());
    assert!(is_error(
        svc.account
            .generate_api_key(&me.account_id, "  ", KeyIssue::Replace),
        "Invalid"
    ));
}

/// Each scope has one rules user, an editor, made on first use.
async fn rules_user_per_scope(engine: Engine, repos: ZealotRepos) {
    let home = repos.scope.get_home_scope(&id(1)).unwrap().unwrap();
    let rules = repos.account.rules_user(&home.scope_id).unwrap();
    assert_eq!(repos.account.rules_user(&home.scope_id).unwrap(), rules);
    assert_eq!(
        engine.scalar(&format!(
            "SELECT COUNT(*) FROM scope_member m JOIN account a ON a.account_id = m.account_id
             WHERE m.scope_id = {} AND a.kind = 'rules' AND m.role = 'editor'",
            i64::from(home.scope_id)
        )),
        1
    );
    let user = repos.account.get_account_by_id(&rules).unwrap().unwrap();
    assert_eq!(user.username, "Rules (alexander)");
    assert!(
        repos
            .account
            .get_password_hash_by_username(&user.username)
            .unwrap()
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_with_device_key_on_sqlite() {
    let (engine, repos) = sqlite().await;
    agent_with_device_key(engine, repos).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_in_keys_never_collide_on_sqlite() {
    let (engine, repos) = sqlite().await;
    sign_in_keys_never_collide(engine, repos).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rules_user_per_scope_on_sqlite() {
    let (engine, repos) = sqlite().await;
    rules_user_per_scope(engine, repos).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts a PostgreSQL container; requires a running Docker daemon"]
async fn agents_and_devices_on_postgres() {
    let (engine, repos, _container) = postgres().await;
    agent_with_device_key(engine.clone(), repos.clone()).await;
    sign_in_keys_never_collide(engine.clone(), repos.clone()).await;
    rules_user_per_scope(engine, repos).await;
}
