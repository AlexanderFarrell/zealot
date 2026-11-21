//! Z-E17-012: Spec S9, a rule fires once. Event and scheduled rules run only
//! on the scope's runner, the hub (Spec R18, Design §6). A replica holds the
//! rule but never fires it; its edit fires the rule when the hub accepts the
//! push, and the rule's write reaches every replica by pull.

use std::sync::{Arc, Mutex};

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use zealot_app::{
    join::{JoinRequest, JoinResponse},
    ports::{
        ZealotPorts,
        events::{EventPort, ZealotEvent},
        rule_runner::{NoopRuleRunner, RuleContext, RuleRunnerPort},
    },
    repos::{ZealotRepos, revision::SyncTable, sync::IdLease},
    services::{
        ZealotServices,
        sync::{HubError, HubPort},
    },
    sync::{PullPage, PushResult, ScopeSnapshot, WireChangeSet, WireScope},
};
use zealot_domain::{
    account::Account,
    common::id::Id,
    item::AddItemDto,
    rule::{AddRuleDto, TriggerKind},
};
use zealot_infra::{
    ports::{media::in_memory::MediaInMemoryPort, password::bcrypt_password::BcryptPasswordPort},
    repos::sqlite::get_sqlite_repos,
};
use zealot_lua::{
    LuaRuleRunner,
    bindings::{items::make_account, setup_zealot_globals},
    sandbox::{execute_script, new_sandbox},
};

#[derive(Debug, Default)]
struct RecordingEvents(Mutex<Vec<ZealotEvent>>);

impl EventPort for RecordingEvents {
    fn emit(&self, event: ZealotEvent) {
        self.0.lock().unwrap().push(event);
    }
}

/// One server: its services, its rule runner, and the events its writes
/// emitted, which the test dispatches the way the server's event loop does.
struct Node {
    services: Arc<ZealotServices>,
    runner: LuaRuleRunner,
    events: Arc<RecordingEvents>,
}

impl Node {
    async fn new(name: &str, account: bool) -> Node {
        let path = std::env::temp_dir().join(format!(
            "zealot-s9-{name}-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(&path)
                    .create_if_missing(true)
                    .foreign_keys(true)
                    .busy_timeout(std::time::Duration::from_secs(2)),
            )
            .await
            .unwrap();
        sqlx::migrate!("../zealot-infra/migrations/sqlite")
            .run(&pool)
            .await
            .unwrap();
        if account {
            sqlx::query(
                "INSERT INTO account (account_id, username, email, password, kind) VALUES (1, 'alexander', 'a@example.com', 'x', 'person')",
            )
            .execute(&pool)
            .await
            .unwrap();
        }
        let events = Arc::new(RecordingEvents::default());
        let ports = ZealotPorts {
            media: Arc::new(MediaInMemoryPort::new()),
            password: Arc::new(BcryptPasswordPort::new()),
            events: events.clone(),
            rule_runner: Arc::new(NoopRuleRunner),
        };
        let repos: ZealotRepos = get_sqlite_repos(pool);
        let services = Arc::new(ZealotServices::new(ports, repos.clone()));
        let runner = LuaRuleRunner::new(Arc::new(repos), services.clone());
        Node {
            services,
            runner,
            events,
        }
    }

    /// Dispatch every event emitted since the last call, as the server's
    /// event loop does, and return how many rule runs they caused.
    async fn dispatch(&self) -> usize {
        let mut runs = 0;
        loop {
            let events: Vec<ZealotEvent> = std::mem::take(&mut *self.events.0.lock().unwrap());
            if events.is_empty() {
                return runs;
            }
            for event in events {
                for result in self.runner.run_event_rules(event).await {
                    assert!(result.success, "rule failed: {:?}", result.error);
                    runs += 1;
                }
            }
        }
    }

    /// Run a script as Alexander and close his editing session.
    async fn write(&self, script: &str) {
        let lua = new_sandbox().unwrap();
        setup_zealot_globals(
            &lua,
            &RuleContext::Manual,
            self.services.clone(),
            me().account_id,
            Arc::new(Mutex::new(Vec::new())),
        )
        .unwrap();
        execute_script(lua, script.to_string())
            .await
            .unwrap_or_else(|e| panic!("script failed: {e}\n{script}"));
        self.services
            .change_sets
            .close_sessions(&me(), None)
            .unwrap();
    }

    fn date(&self, item: Id) -> Option<String> {
        self.services
            .item
            .get_item_by_id(&item, &me())
            .unwrap()
            .unwrap()
            .attributes
            .get("Date")
            .map(|a| serde_json::to_value(a).unwrap().to_string())
    }
}

fn me() -> Account {
    make_account(Id::try_from(1).unwrap()).unwrap()
}

/// The hub as a replica's daemon sees it, with Alexander's key for `device`.
struct Link {
    hub: Arc<ZealotServices>,
    device: &'static str,
}

impl HubPort for Link {
    fn push(
        &self,
        account_id: i64,
        change_sets: &[WireChangeSet],
    ) -> Result<Vec<PushResult>, HubError> {
        if account_id != 1 {
            return Err(HubError::NoKey(account_id));
        }
        self.hub
            .sync
            .push(&me(), Some(self.device), change_sets.to_vec())
            .map_err(|e| HubError::Refused(e.to_string()))
    }
    fn pull(&self, scope_id: i64, after: i64, limit: i64) -> Result<PullPage, HubError> {
        self.hub
            .sync
            .pull(&me(), scope_id, after, limit)
            .map_err(|e| HubError::Refused(e.to_string()))
    }
    fn scopes(&self) -> Result<Vec<WireScope>, HubError> {
        self.hub
            .sync
            .scopes_for(&me())
            .map_err(|e| HubError::Refused(e.to_string()))
    }
    fn snapshot(&self, scope_id: i64) -> Result<ScopeSnapshot, HubError> {
        self.hub
            .sync
            .snapshot(&me(), scope_id)
            .map_err(|e| HubError::Refused(e.to_string()))
    }
    fn media_get(&self, _media_id: i64) -> Result<Vec<u8>, HubError> {
        Err(HubError::Refused("no media in this test".into()))
    }
    fn media_put(&self, _media_id: i64, _bytes: &[u8]) -> Result<(), HubError> {
        Err(HubError::Refused("no media in this test".into()))
    }
    fn media_missing(&self) -> Result<Vec<i64>, HubError> {
        Ok(Vec::new())
    }
    fn claim(&self, _ranges: &[(i64, i64)]) -> Result<(), HubError> {
        Err(HubError::Refused("not in this test".into()))
    }
    fn join(&self, _request: &JoinRequest) -> Result<JoinResponse, HubError> {
        Err(HubError::Refused("not in this test".into()))
    }
    fn lease(&self) -> Result<IdLease, HubError> {
        self.hub
            .sync
            .issue_lease(&me(), Some(self.device))
            .map_err(|e| HubError::Refused(e.to_string()))
    }
}

/// S9: "when Status becomes Complete, set Date" runs once, on the hub,
/// however many replicas the change reaches.
#[tokio::test(flavor = "multi_thread")]
async fn rule_fires_once_on_the_hub() {
    let hub = Node::new("hub", true).await;
    hub.services
        .rule
        .add_rule(
            AddRuleDto {
                name: "complete sets date".into(),
                description: None,
                trigger: TriggerKind::OnAttributeSet {
                    attribute_key: Some("Status".into()),
                },
                script: r#"
                    local e = zealot.event
                    if e.new_value == "Complete" then
                        zealot.items.set_attribute(e.item_id, "Date", zealot.date)
                    end
                "#
                .into(),
                enabled: Some(true),
            },
            &me(),
        )
        .unwrap();
    let plan = hub
        .services
        .item
        .add_item(
            &AddItemDto {
                title: "Plan".into(),
                content: String::new(),
                attributes: None,
                types: None,
                links: None,
            },
            &me(),
        )
        .unwrap()
        .unwrap()
        .item_id;
    assert_eq!(hub.dispatch().await, 0);
    assert!(hub.services.sync.runs_rules(), "the hub is the runner");

    // Two replicas, each holding the scope and its rule.
    let laptop = Node::new("laptop", false).await;
    let phone = Node::new("phone", false).await;
    let laptop_link = Link {
        hub: hub.services.clone(),
        device: "laptop",
    };
    let phone_link = Link {
        hub: hub.services.clone(),
        device: "phone",
    };
    laptop.services.sync.bootstrap(&laptop_link).unwrap();
    phone.services.sync.bootstrap(&phone_link).unwrap();
    for replica in [&laptop, &phone] {
        assert!(
            !replica.services.sync.runs_rules(),
            "a replica never runs rules"
        );
        let rules = replica.services.rule.get_rules(&me()).unwrap();
        assert_eq!(rules.len(), 1, "the replica holds the rule");
    }

    // The laptop completes the Plan. Its own rule doesn't fire.
    laptop
        .write(&format!(
            r#"zealot.items.set_attribute({}, "Status", "Complete")"#,
            i64::from(plan)
        ))
        .await;
    assert_eq!(
        laptop.dispatch().await,
        0,
        "the laptop doesn't fire the rule"
    );
    assert_eq!(laptop.date(plan), None);

    // The push reaches the hub: the rule fires there, once.
    let report = laptop.services.sync.sync_now(&laptop_link).unwrap();
    assert_eq!(report.rejected + report.lost, 0, "{report:?}");
    assert_eq!(hub.dispatch().await, 1, "the hub fires the rule once");
    let date = hub.date(plan).expect("the rule set Date on the hub");

    // Every replica pulls the rule's write; none fires the rule again.
    for (replica, link) in [(&laptop, &laptop_link), (&phone, &phone_link)] {
        replica.services.sync.sync_now(link).unwrap();
        assert_eq!(replica.dispatch().await, 0);
        assert_eq!(replica.date(plan).as_deref(), Some(date.as_str()));
        assert_eq!(
            replica
                .services
                .item
                .get_item_by_id(&plan, &me())
                .unwrap()
                .unwrap()
                .attributes
                .get("Status")
                .map(|a| serde_json::to_value(a).unwrap()),
            Some(serde_json::json!("Complete"))
        );
    }
    // A second round changes nothing and fires nothing.
    for (replica, link) in [(&laptop, &laptop_link), (&phone, &phone_link)] {
        let again = replica.services.sync.sync_now(link).unwrap();
        assert_eq!((again.pushed, again.pulled), (0, 0), "{again:?}");
    }
    assert_eq!(hub.dispatch().await, 0);

    // The hub's history has exactly one Date write, by the rule.
    let history = hub
        .services
        .repos
        .revision
        .list_for_row(SyncTable::Item, &plan)
        .unwrap();
    let dates: Vec<_> = history.iter().filter(|r| r.field == "attr:Date").collect();
    assert_eq!(dates.len(), 1, "{history:?}");
    assert!(dates[0].rule_id.is_some(), "written by the rule");
    let rule_id = hub.services.rule.get_rules(&me()).unwrap()[0].rule_id;
    assert_eq!(dates[0].rule_id, Some(i64::from(rule_id)));
}

/// A pushed edit fires the hub's rule once, and syncing again after it
/// fires nothing more.
#[tokio::test(flavor = "multi_thread")]
async fn repeated_push_fires_nothing_more() {
    let hub = Node::new("hub2", true).await;
    hub.services
        .rule
        .add_rule(
            AddRuleDto {
                name: "count status".into(),
                description: None,
                trigger: TriggerKind::OnAttributeSet {
                    attribute_key: Some("Status".into()),
                },
                script: "-- counted by dispatch".into(),
                enabled: Some(true),
            },
            &me(),
        )
        .unwrap();
    let item = hub
        .services
        .item
        .add_item(
            &AddItemDto {
                title: "Ticket".into(),
                content: String::new(),
                attributes: None,
                types: None,
                links: None,
            },
            &me(),
        )
        .unwrap()
        .unwrap()
        .item_id;
    hub.dispatch().await;
    let laptop = Node::new("laptop2", false).await;
    let link = Link {
        hub: hub.services.clone(),
        device: "laptop",
    };
    laptop.services.sync.bootstrap(&link).unwrap();
    laptop
        .write(&format!(
            r#"zealot.items.set_attribute({}, "Status", "Working")"#,
            i64::from(item)
        ))
        .await;
    let pending = laptop.services.repos.revision.list_pending().unwrap();
    assert!(!pending.is_empty());
    laptop.services.sync.sync_now(&link).unwrap();
    assert_eq!(hub.dispatch().await, 1);

    // The same change set again (a retry after a lost reply): no new runs.
    let wire = hub
        .services
        .repos
        .revision
        .list_for_row(SyncTable::Item, &item)
        .unwrap();
    assert!(wire.iter().any(|r| r.field == "attr:Status"));
    laptop.services.sync.sync_now(&link).unwrap();
    assert_eq!(hub.dispatch().await, 0);
}
