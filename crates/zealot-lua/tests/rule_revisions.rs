//! Z-E17-002: a rule's writes are recorded as that rule's, and an event rule
//! sees the time the edit was made, not the time it runs. Rules write as
//! their scope's rules user (Z-E17-004).

use std::sync::{Arc, Mutex};

use sqlx::sqlite::SqlitePoolOptions;
use zealot_app::{
    ports::{
        ZealotPorts,
        events::{EventPort, ZealotEvent},
        rule_runner::{NoopRuleRunner, RuleRunnerPort},
    },
    repos::{ZealotRepos, revision::SyncTable},
    services::ZealotServices,
};
use zealot_domain::{
    common::id::Id,
    item::AddItemDto,
    rule::{AddRuleDto, TriggerKind},
};
use zealot_infra::{
    ports::{media::in_memory::MediaInMemoryPort, password::bcrypt_password::BcryptPasswordPort},
    repos::sqlite::get_sqlite_repos,
};
use zealot_lua::{LuaRuleRunner, bindings::items::make_account};

#[derive(Debug, Default)]
struct RecordingEvents(Mutex<Vec<ZealotEvent>>);

impl EventPort for RecordingEvents {
    fn emit(&self, event: ZealotEvent) {
        self.0.lock().unwrap().push(event);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_writes_record_the_rule_and_use_the_edit_time() {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::migrate!("../zealot-infra/migrations/sqlite")
        .run(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO account (account_id, username, email, password) VALUES (1, 'u', 'u@example.com', 'x')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let events = Arc::new(RecordingEvents::default());
    let ports = ZealotPorts {
        media: Arc::new(MediaInMemoryPort::new()),
        password: Arc::new(BcryptPasswordPort::new()),
        events: events.clone(),
        rule_runner: Arc::new(NoopRuleRunner),
    };
    let repos: ZealotRepos = get_sqlite_repos(pool);
    let services = Arc::new(ZealotServices::new(ports, repos.clone()));
    let repos = Arc::new(repos);
    let runner = LuaRuleRunner::new(repos.clone(), services.clone());
    let me = make_account(Id::try_from(1).unwrap()).unwrap();

    // Stamps the item with the event's own time and the date rules see.
    let rule = services
        .rule
        .add_rule(
            AddRuleDto {
                name: "stamp".into(),
                description: None,
                trigger: TriggerKind::OnItemCreate,
                script: r#"
                    local e = zealot.event
                    zealot.items.update(e.item_id, { content = tostring(e.edited_at) .. "|" .. zealot.date })
                "#
                .into(),
                enabled: Some(true),
            },
            &me,
        )
        .unwrap();

    let item = services
        .item
        .add_item(
            &AddItemDto {
                title: "Offline Friday".into(),
                content: String::new(),
                attributes: None,
                types: None,
                links: None,
            },
            &me,
        )
        .unwrap()
        .unwrap();

    // Pretend the create was made days ago and synced only now.
    let mut emitted: Vec<ZealotEvent> = std::mem::take(&mut *events.0.lock().unwrap());
    assert_eq!(emitted.len(), 1);
    let created_at = emitted[0].edited_at();
    let friday = chrono::DateTime::parse_from_rfc3339("2026-11-13T12:00:00Z")
        .unwrap()
        .timestamp_millis();
    if let ZealotEvent::ItemCreated { edited_at, .. } = &mut emitted[0] {
        *edited_at = friday;
    }
    assert!(created_at > friday);

    let results = runner.run_event_rules(emitted.remove(0)).await;
    assert_eq!(results.len(), 1);
    assert!(results[0].success, "rule failed: {:?}", results[0].error);

    let content = services
        .item
        .get_item_by_id(&item.item_id, &me)
        .unwrap()
        .unwrap()
        .content;
    assert_eq!(content, format!("{friday}|2026-11-13"));

    // The rule's write is in history under the rule; the create is not.
    let history = repos
        .revision
        .list_for_row(SyncTable::Item, &item.item_id)
        .unwrap();
    let by_rule: Vec<_> = history
        .iter()
        .filter(|r| r.field == "content" && r.before.is_some())
        .collect();
    assert_eq!(by_rule.len(), 1, "{history:?}");
    assert_eq!(by_rule[0].rule_id, Some(i64::from(rule.rule_id)));
    // ...and written by the scope's rules user, not the rule's creator.
    let home = repos.scope.get_home_scope(&me.account_id).unwrap().unwrap();
    let rules_user = repos.account.rules_user(&home.scope_id).unwrap();
    assert_ne!(rules_user, me.account_id);
    assert_eq!(by_rule[0].account_id, Some(rules_user));
    assert!(
        history
            .iter()
            .filter(|r| r.field == "created")
            .all(|r| r.rule_id.is_none())
    );
}
