//! Z-E17-002: every write to a synced table goes through a change set and
//! leaves revisions.
//!
//! The guard test drives every service write through `ZealotServices` and,
//! around each one, dumps every synced table (and the tables holding an
//! item's or type's fields) with plain SQL that shares nothing with the
//! revision code. Any row whose content changed must have a revision written
//! or updated by that call. The other tests pin soft deletes, events carrying
//! the edit time, and editing sessions.
//!
//! The PostgreSQL tests start a throwaway container, so they are `#[ignore]`d:
//! `cargo test -p zealot-infra revision_tests -- --ignored` (needs Docker).

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, Mutex},
};

use serde_json::json;
use sqlx::{PgPool, SqlitePool, postgres::PgPoolOptions, sqlite::SqlitePoolOptions};
use testcontainers_modules::{
    postgres::Postgres,
    testcontainers::{ImageExt, runners::AsyncRunner},
};
use zealot_app::{
    change_set::SESSION_IDLE_MS,
    ports::{
        ZealotPorts,
        events::{EventPort, ZealotEvent},
        rule_runner::NoopRuleRunner,
    },
    repos::{
        ZealotRepos,
        revision::{Revision, SyncTable},
    },
    services::ZealotServices,
};
use zealot_domain::{
    account::Account,
    attribute::{AddAttributeKindDto, UpdateAttributeKindDto},
    comment::{AddCommentDto, UpdateCommentDto},
    common::{email::Email, id::Id},
    item::{AddItemDto, UpdateItemDto},
    item_content::{ContentEdit, ContentEditDto},
    item_type::{AddItemTypeDto, UpdateItemTypeDto},
    repeat::UpdateRepeatEntryDto,
    rule::{AddRuleDto, TriggerKind, UpdateRuleDto},
    statistic::{CreateStatisticEntryDto, UpdateStatisticEntryDto},
    time_block::{CreateTimeBlockDto, UpdateTimeBlockDto},
};

use crate::{
    ports::{media::in_memory::MediaInMemoryPort, password::bcrypt_password::BcryptPasswordPort},
    repos::{postgres::get_postgres_repos, sqlite::get_sqlite_repos},
};

const ACCOUNT: &str =
    "INSERT INTO account (account_id, username, email, password, kind) VALUES (1, 'alexander', 'a@example.com', 'x', 'person')";

/// Columns the database maintains itself or the rule runner owns; changes to
/// them are not edits.
const NOT_EDITS: [&str; 6] = [
    "updated_at",
    "last_updated",
    "last_run_at",
    "last_error",
    "last_output",
    "created_on",
];

/// Each table holding synced content, and the synced row that owns its rows.
const OWNED: [(&str, &str, &str); 13] = [
    ("item", "item", "item_id"),
    ("comment", "comment", "comment_id"),
    ("time_block", "time_block", "block_id"),
    ("statistic_entry", "statistic_entry", "statistic_entry_id"),
    ("repeat_entry", "repeat_entry", "repeat_id"),
    ("item_type", "item_type", "type_id"),
    ("attribute_kind", "attribute_kind", "kind_id"),
    ("rule", "rule", "rule_id"),
    ("attribute", "item", "item_id"),
    ("attribute_list_value", "item", "item_id"),
    ("item_item_type_link", "item", "item_id"),
    ("item_type_attribute_kind_link", "item_type", "item_type_id"),
    ("media_file", "media_file", "media_id"),
];

pub(super) fn id(raw: i64) -> Id {
    Id::try_from(raw).unwrap()
}

pub(super) fn account() -> Account {
    Account {
        account_id: id(1),
        username: "alexander".into(),
        email: Email::try_from("a@example.com".to_string()).unwrap(),
        given_name: String::new(),
        surname: String::new(),
        settings: json!({}),
        has_api_key: false,
    }
}

#[derive(Clone)]
pub(super) enum Engine {
    Sqlite(SqlitePool),
    Postgres(PgPool),
}

type Dump = BTreeMap<(String, i64), Vec<String>>;
/// revision_id -> (table, row, value_after, edited_at)
type RevisionDump = BTreeMap<i64, (String, i64, Option<String>, i64)>;

pub(super) fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(f))
}

impl Engine {
    pub(super) fn exec(&self, sql: &str) {
        block(async {
            match self {
                Engine::Sqlite(pool) => sqlx::query(sql).execute(pool).await.map(|_| ()),
                Engine::Postgres(pool) => sqlx::query(sql).execute(pool).await.map(|_| ()),
            }
        })
        .unwrap();
    }

    /// Every synced row's content, by owning row.
    fn dump(&self) -> Dump {
        let mut out: Dump = BTreeMap::new();
        for (table, owner, owner_col) in OWNED {
            let rows: Vec<(i64, String)> = block(async {
                match self {
                    Engine::Sqlite(pool) => {
                        let cols: Vec<String> =
                            sqlx::query_scalar("SELECT name FROM pragma_table_info(?) ORDER BY cid")
                                .bind(table)
                                .fetch_all(pool)
                                .await
                                .unwrap();
                        let object = cols
                            .iter()
                            .filter(|c| !NOT_EDITS.contains(&c.as_str()))
                            .map(|c| format!("'{c}', \"{c}\""))
                            .collect::<Vec<_>>()
                            .join(", ");
                        sqlx::query_as(&format!(
                            "SELECT {owner_col}, json_object({object}) FROM {table}"
                        ))
                        .fetch_all(pool)
                        .await
                        .unwrap()
                    }
                    Engine::Postgres(pool) => {
                        let minus: String =
                            NOT_EDITS.iter().map(|c| format!(" - '{c}'")).collect();
                        sqlx::query_as(&format!(
                            "SELECT {owner_col}::bigint, (to_jsonb(t){minus})::text FROM {table} t"
                        ))
                        .fetch_all(pool)
                        .await
                        .unwrap()
                    }
                }
            });
            for (owner_id, row) in rows {
                out.entry((owner.to_string(), owner_id))
                    .or_default()
                    .push(format!("{table}:{row}"));
            }
        }
        for rows in out.values_mut() {
            rows.sort();
        }
        out
    }

    fn revisions(&self) -> RevisionDump {
        let sql = "SELECT revision_id, tbl, row_id, value_after, edited_at FROM revision";
        let rows: Vec<(i64, String, i64, Option<String>, i64)> = block(async {
            match self {
                Engine::Sqlite(pool) => sqlx::query_as(sql).fetch_all(pool).await,
                Engine::Postgres(pool) => sqlx::query_as(sql).fetch_all(pool).await,
            }
        })
        .unwrap();
        rows.into_iter()
            .map(|(rid, tbl, row, after, at)| (rid, (tbl, row, after, at)))
            .collect()
    }

    pub(super) fn scalar(&self, sql: &str) -> i64 {
        block(async {
            match self {
                Engine::Sqlite(pool) => sqlx::query_scalar(sql).fetch_one(pool).await,
                Engine::Postgres(pool) => sqlx::query_scalar(sql).fetch_one(pool).await,
            }
        })
        .unwrap()
    }
}

/// Fails the test when a call changes synced content without revisions.
struct Guard {
    engine: Engine,
    before: Dump,
    revisions_before: RevisionDump,
    tables_seen: BTreeSet<String>,
    steps: usize,
}

impl Guard {
    fn new(engine: Engine) -> Self {
        let before = engine.dump();
        let revisions_before = engine.revisions();
        Self {
            engine,
            before,
            revisions_before,
            tables_seen: BTreeSet::new(),
            steps: 0,
        }
    }

    fn check(&mut self, step: &str) {
        let after = self.engine.dump();
        let revisions_after = self.engine.revisions();
        let mut touched: BTreeSet<(String, i64)> = BTreeSet::new();
        for (rid, entry) in &revisions_after {
            if self.revisions_before.get(rid) != Some(entry) {
                touched.insert((entry.0.clone(), entry.1));
            }
        }
        // A save that returns a field to where its open session started
        // removes that session's revision: the net change is none.
        for (rid, entry) in &self.revisions_before {
            if !revisions_after.contains_key(rid) {
                touched.insert((entry.0.clone(), entry.1));
            }
        }
        let keys: BTreeSet<_> = self.before.keys().chain(after.keys()).cloned().collect();
        let mut changed = Vec::new();
        for key in keys {
            if self.before.get(&key) != after.get(&key) {
                changed.push(key.clone());
                assert!(
                    touched.contains(&key),
                    "step '{step}': {}#{} changed without a revision\nbefore: {:?}\nafter:  {:?}",
                    key.0,
                    key.1,
                    self.before.get(&key),
                    after.get(&key),
                );
            }
        }
        assert!(!changed.is_empty(), "step '{step}' changed nothing; the guard would be vacuous");
        self.tables_seen.extend(changed.into_iter().map(|(table, _)| table));
        self.before = after;
        self.revisions_before = revisions_after;
        self.steps += 1;
    }
}

#[derive(Debug, Default)]
pub(super) struct RecordingEvents(pub(super) Mutex<Vec<ZealotEvent>>);

impl EventPort for RecordingEvents {
    fn emit(&self, event: ZealotEvent) {
        self.0.lock().unwrap().push(event);
    }
}

pub(super) fn services(repos: ZealotRepos, events: Arc<RecordingEvents>) -> ZealotServices {
    let ports = ZealotPorts {
        media: Arc::new(MediaInMemoryPort::new()),
        password: Arc::new(BcryptPasswordPort::new()),
        events,
        rule_runner: Arc::new(NoopRuleRunner),
    };
    ZealotServices::new(ports, repos)
}

/// Values a type requires, so fixtures pass validation.
pub(super) fn required_for(types: &[&str]) -> HashMap<String, serde_json::Value> {
    let mut attributes = HashMap::new();
    for t in types {
        match *t {
            "Plan" => {
                attributes.insert("Status".into(), json!("To Do"));
                attributes.insert("Priority".into(), json!(5));
            }
            "Statistic" => {
                attributes.insert("Value Kind".into(), json!("Number"));
                attributes.insert("Unit".into(), json!("kg"));
                attributes.insert("Daily Aggregation".into(), json!("Latest"));
            }
            "Repeat" => {
                attributes.insert("Schedule".into(), json!("1111111"));
            }
            _ => {}
        }
    }
    attributes
}

pub(super) fn add_item(svc: &ZealotServices, title: &str, types: &[&str]) -> Id {
    svc.item
        .add_item(
            &AddItemDto {
                title: title.into(),
                content: format!("{title} body"),
                attributes: Some(required_for(types)),
                types: Some(types.iter().map(|t| t.to_string()).collect()),
                links: None,
            },
            &account(),
        )
        .unwrap()
        .unwrap()
        .item_id
}

pub(super) fn update(item_id: Id) -> UpdateItemDto {
    UpdateItemDto {
        item_id: i64::from(item_id),
        title: None,
        content: None,
        attributes: None,
        links: None,
        expected_version: None,
    }
}

async fn guard_every_write(engine: Engine, repos: ZealotRepos) {
    let media_repos = repos.clone();
    let svc = services(repos, Arc::new(RecordingEvents::default()));
    let me = account();
    let mut guard = Guard::new(engine.clone());

    // Attribute kinds.
    let kind = svc
        .attribute
        .add_attribute_kind(
            &AddAttributeKindDto {
                key: "Mood".into(),
                description: "How it felt".into(),
                base_type: "text".into(),
                config: json!({}),
            },
            &me.account_id,
        )
        .unwrap()
        .unwrap();
    guard.check("add attribute kind");
    svc.attribute
        .update_attribute_kind(
            &UpdateAttributeKindDto {
                kind_id: i64::from(kind.kind_id),
                key: None,
                description: Some("How the day felt".into()),
                base_type: None,
                config: None,
            },
            &me.account_id,
        )
        .unwrap();
    guard.check("update attribute kind");

    // Item types.
    let book = svc
        .item_type
        .add_item_type(
            &AddItemTypeDto {
                name: "Book".into(),
                description: "Things to read".into(),
                required_attributes: vec![],
                required_defaults: None,
            },
            &me.account_id,
        )
        .unwrap()
        .unwrap();
    guard.check("add item type");

    // Items and their fields.
    let a = add_item(&svc, "Alpha", &["Plan"]);
    guard.check("add item");
    let b = add_item(&svc, "Beta", &[]);
    guard.check("add second item");
    svc.item
        .update_item(
            &a,
            &UpdateItemDto {
                title: Some("Alpha 2".into()),
                content: Some("new body".into()),
                attributes: Some(HashMap::from([("Mood".into(), json!("calm"))])),
                ..update(a)
            },
            &me,
        )
        .unwrap();
    guard.check("update item");
    svc.item
        .edit_content(
            &a,
            &ContentEditDto {
                edit: ContentEdit::Append { text: "more".into() },
                expected_version: None,
            },
            &me,
        )
        .unwrap();
    guard.check("edit content");
    svc.item
        .set_attributes(&b, &HashMap::from([("Parent".into(), json!([i64::from(a)]))]), &me)
        .unwrap();
    guard.check("set attributes");
    svc.item
        .set_attributes(&b, &HashMap::from([("Mood".into(), json!("tired"))]), &me)
        .unwrap();
    guard.check("set another attribute");
    svc.item.rename_attribute(&b, "Mood", "Feeling", &me).unwrap();
    guard.check("rename attribute");
    svc.item.delete_attribute(&b, "Feeling", &me).unwrap();
    guard.check("delete attribute");
    svc.item.assign_type("Book", &b, &me).unwrap();
    guard.check("assign type");
    svc.item.unassign_type("Book", &b, &me).unwrap();
    guard.check("unassign type");
    svc.item.set_archived(&a, true, true, &me).unwrap();
    guard.check("archive subtree");
    svc.item.set_archived(&a, false, true, &me).unwrap();
    guard.check("unarchive subtree");

    // Type requirements, with a backfill onto members.
    svc.item.assign_type("Book", &a, &me).unwrap();
    guard.check("assign type for backfill");
    svc.item_type
        .update_item_type(
            &UpdateItemTypeDto {
                type_id: i64::from(book.type_id),
                name: Some("Books".into()),
                description: None,
                required_attributes: Some(vec!["Mood".into()]),
                required_defaults: Some(BTreeMap::from([("Mood".into(), json!("curious"))])),
                dry_run: None,
            },
            &me.account_id,
        )
        .unwrap();
    guard.check("update item type with backfill");
    svc.item_type
        .remove_attr_kinds_from_item_type(&vec!["Mood".into()], &book.type_id, &me.account_id)
        .unwrap();
    guard.check("remove required attribute");
    svc.item_type
        .add_attr_kinds_to_item_type(&vec!["Mood".into()], &book.type_id, &me.account_id, false)
        .unwrap();
    guard.check("add required attribute");

    // Comments.
    let comment = svc
        .comment
        .add_comment(
            &AddCommentDto {
                item_id: i64::from(a),
                timestamp: "2026-11-18 10:00:00".into(),
                content: "first".into(),
            },
            &me,
        )
        .await
        .unwrap()
        .unwrap();
    guard.check("add comment");
    svc.comment
        .update_comment(
            &UpdateCommentDto {
                comment_id: i64::from(comment.comment_id),
                item_id: None,
                timestamp: None,
                content: Some("edited".into()),
            },
            &me,
        )
        .await
        .unwrap();
    guard.check("update comment");
    svc.comment.delete_comment(&comment.comment_id, &me).await.unwrap();
    guard.check("delete comment");

    // Time blocks.
    let block = svc
        .time_block
        .create(
            &CreateTimeBlockDto {
                item_id: i64::from(a),
                date: "2026-11-18".into(),
                start_min: 600,
                end_min: 660,
                note: None,
            },
            &me,
        )
        .await
        .unwrap();
    guard.check("create time block");
    svc.time_block
        .update(
            &UpdateTimeBlockDto {
                block_id: i64::from(block.block_id),
                date: None,
                start_min: Some(630),
                end_min: None,
                note: Some("moved".into()),
            },
            &me,
        )
        .await
        .unwrap();
    guard.check("update time block");
    svc.time_block.delete(block.block_id, &me).await.unwrap();
    guard.check("delete time block");

    // Statistics.
    let stat = add_item(&svc, "Weight", &["Statistic"]);
    guard.check("add statistic item");
    let entry = svc
        .statistic
        .create(
            stat,
            &CreateStatisticEntryDto {
                value: 80.0,
                occurred_at: None,
                related_item_id: None,
                comment: None,
            },
            &me,
        )
        .unwrap();
    guard.check("create statistic entry");
    svc.statistic
        .update(
            entry.statistic_entry_id,
            &UpdateStatisticEntryDto {
                value: Some(79.5),
                occurred_at: None,
                related_item_id: None,
                comment: None,
            },
            &me,
        )
        .unwrap();
    guard.check("update statistic entry");
    svc.statistic.delete(entry.statistic_entry_id, &me).unwrap();
    guard.check("delete statistic entry");

    // Repeat entries: set, change, clear, set again (one row throughout).
    let repeat = add_item(&svc, "Read", &["Repeat"]);
    guard.check("add repeat item");
    for status in ["Complete", "Skip", "Not Complete", "Complete"] {
        svc.repeat
            .set_status(
                &UpdateRepeatEntryDto {
                    item_id: i64::from(repeat),
                    date: "2026-11-18".into(),
                    status: Some(status.into()),
                    comment: None,
                },
                &me,
            )
            .await
            .unwrap();
        guard.check(&format!("repeat {status}"));
    }
    assert_eq!(engine.scalar("SELECT COUNT(*) FROM repeat_entry"), 1);

    // Rules.
    let rule = svc
        .rule
        .add_rule(
            AddRuleDto {
                name: "Stamp".into(),
                description: None,
                trigger: TriggerKind::Manual,
                script: "-- nothing".into(),
                enabled: Some(true),
            },
            &me,
        )
        .unwrap();
    guard.check("add rule");
    svc.rule
        .update_rule(
            &rule.rule_id,
            UpdateRuleDto {
                name: Some("Stamp date".into()),
                description: None,
                trigger: None,
                script: None,
                enabled: None,
            },
            &me,
        )
        .unwrap();
    guard.check("update rule");
    svc.rule.delete_rule(&rule.rule_id, &me).unwrap();
    guard.check("delete rule");

    // Deletes of types and kinds, then names re-used (the tombstones revive).
    svc.item_type
        .delete_item_type(&book.type_id, &me.account_id, true)
        .unwrap();
    guard.check("delete item type");
    svc.item_type
        .add_item_type(
            &AddItemTypeDto {
                name: "Books".into(),
                description: "Again".into(),
                required_attributes: vec![],
                required_defaults: None,
            },
            &me.account_id,
        )
        .unwrap()
        .unwrap();
    guard.check("re-create deleted item type");
    svc.attribute
        .delete_attribute_kind("Mood", &me.account_id, true)
        .unwrap();
    guard.check("force-delete attribute kind with values");
    svc.attribute
        .add_attribute_kind(
            &AddAttributeKindDto {
                key: "Mood".into(),
                description: "Back".into(),
                base_type: "text".into(),
                config: json!({}),
            },
            &me.account_id,
        )
        .unwrap()
        .unwrap();
    guard.check("re-create deleted attribute kind");

    // Media: the manifest (Z-E17-007), on real files.
    let media_root = std::env::temp_dir().join(format!("zealot-guard-media-{}", rand_suffix()));
    let mut config = zealot_app::config::ZealotConfig::load_from_env();
    config.media_path = media_root.to_string_lossy().into_owned();
    let msvc = ZealotServices::new(
        ZealotPorts {
            media: Arc::new(crate::ports::media::filesystem::MediaFilesystemPort::new(&config)),
            password: Arc::new(BcryptPasswordPort::new()),
            events: Arc::new(RecordingEvents::default()),
            rule_runner: Arc::new(NoopRuleRunner),
        },
        media_repos,
    );
    msvc.media.upload("docs", "a.txt", b"one".to_vec(), &me).unwrap();
    guard.check("upload media");
    msvc.media.upload("docs", "a.txt", b"two".to_vec(), &me).unwrap();
    guard.check("replace media");
    msvc.media.rename("docs/a.txt", "b.txt", &me).unwrap();
    guard.check("rename media");
    msvc.media.delete("docs/b.txt", &me).unwrap();
    guard.check("delete media");
    let _ = std::fs::remove_dir_all(&media_root);

    // Finally an item.
    svc.item.delete_item(&b, &me).unwrap();
    guard.check("delete item");

    for table in SyncTable::ALL {
        assert!(
            guard.tables_seen.contains(table.as_str()),
            "the guard never saw a change to {table}"
        );
    }
    assert!(guard.steps >= 40, "only {} steps ran", guard.steps);
}

async fn soft_delete_hides_children(engine: Engine, repos: ZealotRepos) {
    let events = Arc::new(RecordingEvents::default());
    let svc = services(repos.clone(), events.clone());
    let me = account();
    let item = add_item(&svc, "Doomed", &["Statistic"]);
    svc.comment
        .add_comment(
            &AddCommentDto {
                item_id: i64::from(item),
                timestamp: "2026-11-18 10:00:00".into(),
                content: "note".into(),
            },
            &me,
        )
        .await
        .unwrap();
    svc.time_block
        .create(
            &CreateTimeBlockDto {
                item_id: i64::from(item),
                date: "2026-11-18".into(),
                start_min: 60,
                end_min: 120,
                note: None,
            },
            &me,
        )
        .await
        .unwrap();
    svc.statistic
        .create(
            item,
            &CreateStatisticEntryDto {
                value: 1.0,
                occurred_at: None,
                related_item_id: None,
                comment: None,
            },
            &me,
        )
        .unwrap();
    events.0.lock().unwrap().clear();
    let statistic_count = |svc: &ZealotServices| {
        svc.item_type
            .get_item_type_summaries(&me.account_id)
            .unwrap()
            .into_iter()
            .find(|t| t.name == "Statistic")
            .map(|t| t.item_count)
            .unwrap_or(0)
    };
    let counted = statistic_count(&svc);

    svc.item.delete_item(&item, &me).unwrap();

    // The item is gone from every read, and so is everything hanging off it.
    assert!(svc.item.get_item_by_id(&item, &me).unwrap().is_none());
    assert!(repos.comment.get_for_item(&item, &me.account_id).unwrap().is_empty());
    assert!(repos.time_block.get_for_item(item, &me).unwrap().is_empty());
    let day = chrono::NaiveDate::from_ymd_opt(2026, 11, 18).unwrap();
    assert!(repos.time_block.get_for_day(&day, &me).unwrap().is_empty());
    assert!(
        repos
            .statistic
            .list_all(item, None, None, &me)
            .unwrap()
            .is_empty()
    );

    // Nothing was removed: the rows wait for a purge.
    let raw = i64::from(item);
    assert_eq!(engine.scalar(&format!("SELECT COUNT(*) FROM item WHERE item_id = {raw}")), 1);
    assert_eq!(engine.scalar(&format!("SELECT COUNT(*) FROM comment WHERE item_id = {raw}")), 1);
    assert_eq!(engine.scalar(&format!("SELECT COUNT(*) FROM time_block WHERE item_id = {raw}")), 1);
    assert_eq!(
        engine.scalar(&format!("SELECT COUNT(*) FROM statistic_entry WHERE item_id = {raw}")),
        1
    );
    assert_eq!(
        engine.scalar(&format!(
            "SELECT COUNT(*) FROM item_item_type_link WHERE item_id = {raw}"
        )),
        1
    );
    // Its type no longer counts it.
    assert_eq!(statistic_count(&svc), counted - 1);

    // History has the delete as a `deleted` field, and the delete event
    // carries the same edit time.
    let history = repos.revision.list_for_row(SyncTable::Item, &item).unwrap();
    let deleted = history.iter().find(|r| r.field == "deleted").expect("deleted revision");
    assert!(deleted.before.is_none());
    assert!(deleted.after.as_ref().is_some_and(|v| v.as_i64().is_some()));
    let emitted = events.0.lock().unwrap();
    let [ZealotEvent::ItemDeleted { edited_at, .. }] = emitted.as_slice() else {
        panic!("expected one ItemDeleted event, got {emitted:?}");
    };
    assert_eq!(*edited_at, deleted.edited_at);
}

fn content_revisions(repos: &ZealotRepos, item: Id) -> Vec<Revision> {
    repos
        .revision
        .list_for_row(SyncTable::Item, &item)
        .unwrap()
        .into_iter()
        // The creation's own revisions are not edits.
        .filter(|r| r.field == "content" && r.before.is_some())
        .collect()
}

pub(super) fn save(svc: &ZealotServices, item: Id, content: &str) {
    svc.item
        .update_item(
            &item,
            &UpdateItemDto {
                content: Some(content.into()),
                ..update(item)
            },
            &account(),
        )
        .unwrap();
}

async fn editing_sessions(engine: Engine, repos: ZealotRepos) {
    let events = Arc::new(RecordingEvents::default());
    let svc = services(repos.clone(), events.clone());
    let journal = add_item(&svc, "Journal", &[]);
    let other = add_item(&svc, "Other", &[]);

    // Saves while typing fold into one revision: first before, last after.
    save(&svc, journal, "one");
    save(&svc, journal, "one two");
    save(&svc, journal, "one two three");
    let revisions = content_revisions(&repos, journal);
    assert_eq!(revisions.len(), 1, "{revisions:?}");
    assert_eq!(revisions[0].before, Some(json!("Journal body")));
    assert_eq!(revisions[0].after, Some(json!("one two three")));
    assert!(revisions[0].session_open);

    // Each save's event still carries that save's edit time.
    let last_update = events
        .0
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find_map(|e| match e {
            ZealotEvent::ItemUpdated { edited_at, .. } => Some(*edited_at),
            _ => None,
        })
        .unwrap();
    assert_eq!(last_update, revisions[0].edited_at);

    // Typing back to where the session started leaves no change. This
    // database is a hub, and a replica may already have pulled the open
    // revision, so it stays, holding the original value under a new hub
    // number; history leaves it out.
    let numbered = content_revisions(&repos, journal)[0].hub_seq.unwrap();
    save(&svc, journal, "Journal body");
    let revisions = content_revisions(&repos, journal);
    assert_eq!(revisions.len(), 1);
    assert_eq!(revisions[0].before, revisions[0].after);
    assert!(revisions[0].hub_seq.unwrap() > numbered);

    // The editor closing the item ends the session.
    save(&svc, journal, "a");
    let closed = svc
        .change_sets
        .close_sessions(&account(), Some((SyncTable::Item, journal)))
        .unwrap();
    assert_eq!(closed, 1);
    save(&svc, journal, "a b");
    assert_eq!(content_revisions(&repos, journal).len(), 2);

    // Editing another item ends it too.
    save(&svc, other, "elsewhere");
    assert!(content_revisions(&repos, journal).iter().all(|r| !r.session_open));
    save(&svc, journal, "a b c");
    assert_eq!(content_revisions(&repos, journal).len(), 3);

    // Five idle minutes end it.
    engine.exec(&format!(
        "UPDATE revision SET edited_at = edited_at - {} WHERE row_id = {}",
        SESSION_IDLE_MS + 1000,
        i64::from(journal)
    ));
    save(&svc, journal, "a b c d");
    let revisions = content_revisions(&repos, journal);
    assert_eq!(revisions.len(), 4);
    assert_eq!(revisions[3].before, Some(json!("a b c")));

    // Creates and deletes never fold: each is its own step.
    let created: Vec<_> = repos
        .revision
        .list_for_row(SyncTable::Item, &journal)
        .unwrap()
        .into_iter()
        .filter(|r| r.field == "created")
        .collect();
    assert_eq!(created.len(), 1);
    assert!(!created[0].session_open);
    assert!(created.iter().all(|r| r.account_id == Some(id(1)) && r.rule_id.is_none()));
}

/// The daemon's cheap check of unpushed work (Z-E17-013) agrees with the
/// full list of pending revisions.
async fn pending_summary_matches_the_list(engine: Engine, repos: ZealotRepos) {
    let svc = services(repos.clone(), Arc::new(RecordingEvents::default()));
    let a = add_item(&svc, "Pending A", &[]);
    let b = add_item(&svc, "Pending B", &[]);
    save(&svc, a, "a1");
    save(&svc, b, "b1");
    let from_list = |repos: &ZealotRepos| {
        let pending = repos.revision.list_pending().unwrap();
        let mut sets: Vec<i64> = pending.iter().map(|r| r.change_set_id).collect();
        sets.sort();
        sets.dedup();
        (sets.len() as i64, pending.iter().map(|r| r.edited_at).max())
    };
    let none = repos.revision.pending_summary().unwrap();
    assert_eq!((none.change_sets, none.last_edit), from_list(&repos));
    // This test database is a hub, whose revisions are accepted at once;
    // mark some pending as a replica's would be.
    engine.exec(&format!(
        "UPDATE revision SET state = 'pending' WHERE row_id IN ({}, {})",
        i64::from(a),
        i64::from(b)
    ));
    let summary = repos.revision.pending_summary().unwrap();
    assert!(summary.change_sets >= 2, "{summary:?}");
    assert_eq!((summary.change_sets, summary.last_edit), from_list(&repos));
    engine.exec("UPDATE revision SET state = 'accepted' WHERE state = 'pending'");
}

/// A failed write leaves nothing behind: not its rows, not its revisions,
/// and no events.
async fn failed_write_rolls_back(engine: Engine, repos: ZealotRepos) {
    let events = Arc::new(RecordingEvents::default());
    let svc = services(repos.clone(), events.clone());
    let item = add_item(&svc, "Kept", &[]);
    events.0.lock().unwrap().clear();
    let revisions = engine.scalar("SELECT COUNT(*) FROM revision");
    let before = engine.dump();

    // The title changes in the database before the Parent check fails.
    let result = svc.item.update_item(
        &item,
        &UpdateItemDto {
            title: Some("Changed".into()),
            attributes: Some(HashMap::from([("Parent".into(), json!(999_999))])),
            ..update(item)
        },
        &account(),
    );
    assert!(result.is_err());
    assert_eq!(engine.dump(), before);
    assert_eq!(engine.scalar("SELECT COUNT(*) FROM revision"), revisions);
    assert!(events.0.lock().unwrap().is_empty());
}

pub(super) async fn sqlite() -> (Engine, ZealotRepos) {
    let (engine, repos) = sqlite_empty().await;
    engine.exec(ACCOUNT);
    (engine, repos)
}

/// A migrated database with no user and no scope: a new install.
pub(super) async fn sqlite_empty() -> (Engine, ZealotRepos) {
    // Several connections, so a query that skipped the change set's
    // connection would wait on its write lock and fail the test.
    let path = std::env::temp_dir().join(format!(
        "zealot-revision-{}-{}.db",
        std::process::id(),
        rand_suffix()
    ));
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .foreign_keys(true)
                .busy_timeout(std::time::Duration::from_secs(2)),
        )
        .await
        .unwrap();
    sqlx::migrate!("migrations/sqlite").run(&pool).await.unwrap();
    (Engine::Sqlite(pool.clone()), get_sqlite_repos(pool))
}

fn rand_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

pub(super) async fn postgres() -> (Engine, ZealotRepos, impl Drop) {
    let container = Postgres::default().with_tag("16-alpine").start().await.unwrap();
    let port = container.get_host_port_ipv4(5432).await.unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&format!("postgres://postgres:postgres@127.0.0.1:{port}/postgres"))
        .await
        .unwrap();
    sqlx::migrate!("migrations/postgres").run(&pool).await.unwrap();
    sqlx::query(ACCOUNT).execute(&pool).await.unwrap();
    // Fixtures insert accounts by ID; users the app creates come after them.
    sqlx::query("SELECT setval(pg_get_serial_sequence('account', 'account_id'), 100)")
        .execute(&pool)
        .await
        .unwrap();
    (Engine::Postgres(pool.clone()), get_postgres_repos(pool), container)
}

#[tokio::test(flavor = "multi_thread")]
async fn guard_every_write_on_sqlite() {
    let (engine, repos) = sqlite().await;
    guard_every_write(engine, repos).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn soft_delete_hides_children_on_sqlite() {
    let (engine, repos) = sqlite().await;
    soft_delete_hides_children(engine, repos).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn editing_sessions_on_sqlite() {
    let (engine, repos) = sqlite().await;
    editing_sessions(engine, repos).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pending_summary_on_sqlite() {
    let (engine, repos) = sqlite().await;
    pending_summary_matches_the_list(engine, repos).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_write_rolls_back_on_sqlite() {
    let (engine, repos) = sqlite().await;
    failed_write_rolls_back(engine, repos).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts a PostgreSQL container; requires a running Docker daemon"]
async fn revisions_on_postgres() {
    let (engine, repos, _container) = postgres().await;
    guard_every_write(engine.clone(), repos.clone()).await;
    soft_delete_hides_children(engine.clone(), repos.clone()).await;
    editing_sessions(engine.clone(), repos.clone()).await;
    pending_summary_matches_the_list(engine.clone(), repos.clone()).await;
    failed_write_rolls_back(engine, repos).await;
}
