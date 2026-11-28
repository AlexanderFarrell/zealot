//! Change sets: the one write path for synced tables (Design §3).
//!
//! A service mutation runs inside [`ChangeSets::run`]. The change set opens
//! one transaction that every repo joins, notes the rows the mutation is
//! about to change ([`ChangeSets::touch`]) or has created
//! ([`ChangeSets::created`]), and at the end diffs each row against its
//! snapshot and writes one revision per changed field in that same
//! transaction. Only after the commit are the mutation's events emitted, each
//! carrying the edit's time.
//!
//! Change sets nest: a service that calls another service joins the outer
//! change set, and only the outermost one commits.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    fmt,
    sync::Arc,
};

use serde_json::Value;
use zealot_domain::{account::Account, common::id::Id};

use crate::{
    ports::events::{EventPort, ZealotEvent, current_rule_id},
    repos::{
        common::RepoError,
        revision::{ChangeMeta, RevisionDraft, RevisionRepo, RowSnapshot, SyncTable},
    },
};

/// A save more than this long after the last one starts a new revision
/// instead of updating the open one (R8).
pub const SESSION_IDLE_MS: i64 = 5 * 60 * 1000;

struct Frame {
    meta: ChangeMeta,
    /// Whether the change set records revisions of its own. A replica
    /// applying revisions it pulled stores those instead.
    record: bool,
    /// Rows in the order first touched, with their state before the change set.
    touched: Vec<(SyncTable, Id)>,
    before: HashMap<(SyncTable, Id), Option<RowSnapshot>>,
    events: Vec<ZealotEvent>,
    depth: u32,
}

tokio::task_local! {
    /// The device of the request being served, set by the HTTP layer once it
    /// knows the caller's key.
    static REQUEST_DEVICE: RefCell<Option<String>>;
    /// The client of the request being served (`X-Zealot-Client`).
    static REQUEST_CLIENT: Option<String>;
}

/// Serve `fut` with a slot for its device; [`set_request_device`] fills it.
pub async fn with_request_device<F: std::future::Future>(fut: F) -> F::Output {
    with_request(None, fut).await
}

/// Serve `fut` as a request from `client` (Z-E17-013 R8), with a slot for
/// its device.
pub async fn with_request<F: std::future::Future>(client: Option<String>, fut: F) -> F::Output {
    REQUEST_CLIENT
        .scope(client, REQUEST_DEVICE.scope(RefCell::new(None), fut))
        .await
}

/// The client of the request being served, if it said.
pub fn current_client() -> Option<String> {
    REQUEST_CLIENT.try_with(|c| c.clone()).ok().flatten()
}

/// Record the device of the request being served. Outside a request, a no-op.
pub fn set_request_device(device: Option<String>) {
    let _ = REQUEST_DEVICE.try_with(|slot| *slot.borrow_mut() = device);
}

/// The device of the request being served, if known.
pub fn current_device() -> Option<String> {
    REQUEST_DEVICE
        .try_with(|slot| slot.borrow().clone())
        .ok()
        .flatten()
}

thread_local! {
    static FRAME: RefCell<Option<Frame>> = const { RefCell::new(None) };
}

/// Now, in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// The open change set's edit time, or now when none is open. Events use it
/// so a rule sees when the edit was made, not when it ran.
pub fn edited_at_ms() -> i64 {
    FRAME
        .with(|f| f.borrow().as_ref().map(|f| f.meta.edited_at))
        .unwrap_or_else(now_ms)
}

/// Whether a change set is open on this thread.
pub fn is_open() -> bool {
    FRAME.with(|f| f.borrow().is_some())
}

/// How [`ChangeSets::run_with`] runs a change set.
#[derive(Debug, Clone)]
pub struct ChangeOptions {
    pub account_id: Id,
    pub device: Option<String>,
    /// The client that made the change (Z-E17-013 R8).
    pub client: Option<String>,
    /// When the edit was made; `None` for now. A set time also keeps the
    /// change set from folding into an open editing session.
    pub edited_at: Option<i64>,
    /// Whether to record revisions from the rows' changes.
    pub record: bool,
}

#[derive(Clone)]
pub struct ChangeSets {
    /// `None` when revisions are off: services built on their own in tests.
    repo: Option<Arc<dyn RevisionRepo>>,
    events: Arc<dyn EventPort>,
}

impl fmt::Debug for ChangeSets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChangeSets").finish_non_exhaustive()
    }
}

/// Ends the change set if the mutation panics, so the thread is not left
/// holding an open transaction.
struct Unwind<'a> {
    sets: &'a ChangeSets,
    armed: bool,
}

impl Drop for Unwind<'_> {
    fn drop(&mut self) {
        if self.armed {
            FRAME.with(|f| f.borrow_mut().take());
            if let Some(repo) = &self.sets.repo {
                let _ = repo.end(false);
            }
        }
    }
}

impl ChangeSets {
    pub fn new(repo: &Arc<dyn RevisionRepo>, events: &Arc<dyn EventPort>) -> Self {
        Self {
            repo: Some(Arc::clone(repo)),
            events: Arc::clone(events),
        }
    }

    /// Change sets that record nothing: `run` just runs the mutation. Only
    /// for services built on their own (unit tests); `ZealotServices` always
    /// records.
    pub fn disabled() -> Self {
        Self {
            repo: None,
            events: Arc::new(crate::ports::events::NoopEventPort),
        }
    }

    /// The event port services emit through: inside a change set it holds
    /// events until the commit, and drops them on a rollback.
    pub fn event_port(&self) -> Arc<dyn EventPort> {
        Arc::new(DeferredEvents {
            inner: Arc::clone(&self.events),
        })
    }

    pub fn repo(&self) -> Option<&Arc<dyn RevisionRepo>> {
        self.repo.as_ref()
    }

    /// Run `f` as one change set by `account`, on the device of the request
    /// being served.
    pub fn run<T, E>(&self, account: &Account, f: impl FnOnce() -> Result<T, E>) -> Result<T, E>
    where
        E: From<RepoError>,
    {
        self.run_as(account.account_id, current_device(), f)
    }

    /// Run `f` as one change set by this user on this device.
    pub fn run_as<T, E>(
        &self,
        account_id: Id,
        device: Option<String>,
        f: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<RepoError>,
    {
        self.run_with(
            ChangeOptions {
                account_id,
                device,
                client: current_client(),
                edited_at: None,
                record: true,
            },
            f,
        )
    }

    /// Run `f` as one change set with these options. Sync uses it: the hub
    /// applies a pushed change as its author at the edit's time, and a
    /// replica applies what it pulled without recording revisions of its own.
    pub fn run_with<T, E>(
        &self,
        options: ChangeOptions,
        f: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<RepoError>,
    {
        let ChangeOptions {
            account_id,
            device,
            client,
            edited_at,
            record,
        } = options;
        let Some(repo) = self.repo.as_ref() else {
            return f();
        };
        let nested = FRAME.with(|frame| {
            let mut frame = frame.borrow_mut();
            match frame.as_mut() {
                Some(open) => {
                    open.depth += 1;
                    true
                }
                None => false,
            }
        });
        if nested {
            let result = f();
            FRAME.with(|frame| {
                if let Some(open) = frame.borrow_mut().as_mut() {
                    open.depth -= 1;
                }
            });
            return result;
        }

        repo.begin()?;
        FRAME.with(|frame| {
            *frame.borrow_mut() = Some(Frame {
                meta: ChangeMeta {
                    account_id,
                    device,
                    // Rule writes record their rule, never a client.
                    client: if current_rule_id().is_some() {
                        None
                    } else {
                        client
                    },
                    rule_id: current_rule_id(),
                    edited_at: edited_at.unwrap_or_else(now_ms),
                    // An applied sync change is its own step in history.
                    fold: edited_at.is_none(),
                },
                record,
                touched: Vec::new(),
                before: HashMap::new(),
                events: Vec::new(),
                depth: 1,
            })
        });
        let mut unwind = Unwind {
            sets: self,
            armed: true,
        };

        let result = f();
        let frame = FRAME
            .with(|f| f.borrow_mut().take())
            .expect("change set frame");
        unwind.armed = false;

        let value = match result {
            Ok(value) => value,
            Err(err) => {
                let _ = repo.end(false);
                return Err(err);
            }
        };
        if frame.record
            && let Err(err) = self.finish(repo, &frame)
        {
            let _ = repo.end(false);
            return Err(err.into());
        }
        if !repo.end(true)? {
            return Err(RepoError::DatabaseError {
                err: "change set rolled back: an inner write was abandoned".into(),
            }
            .into());
        }
        for event in frame.events {
            self.events.emit(event);
        }
        Ok(value)
    }

    fn finish(&self, repo: &Arc<dyn RevisionRepo>, frame: &Frame) -> Result<(), RepoError> {
        let mut by_table: BTreeMap<SyncTable, Vec<Id>> = BTreeMap::new();
        for (table, id) in &frame.touched {
            by_table.entry(*table).or_default().push(*id);
        }
        let mut drafts = Vec::new();
        for (table, ids) in by_table {
            let after = repo.snapshot(table, &ids)?;
            for id in ids {
                let before = frame.before.get(&(table, id)).cloned().flatten();
                drafts.extend(diff(
                    table,
                    id,
                    before.as_ref(),
                    after.get(&id),
                    frame.meta.edited_at,
                ));
            }
        }
        repo.record(&frame.meta, &drafts, SESSION_IDLE_MS)
    }

    /// Note rows this change set is about to change, capturing their current
    /// fields. Touching a row twice keeps the first snapshot.
    pub fn touch(&self, table: SyncTable, ids: &[Id]) -> Result<(), RepoError> {
        let Some(repo) = self.repo.as_ref() else {
            return Ok(());
        };
        let fresh: Vec<Id> = FRAME.with(|frame| {
            let frame = frame.borrow();
            let Some(open) = frame.as_ref() else {
                return Err(RepoError::DatabaseError {
                    err: format!("write to {table} outside a change set"),
                });
            };
            Ok(ids
                .iter()
                .copied()
                .filter(|id| !open.before.contains_key(&(table, *id)))
                .collect())
        })?;
        if fresh.is_empty() {
            return Ok(());
        }
        let mut snapshots = repo.snapshot(table, &fresh)?;
        FRAME.with(|frame| {
            let mut frame = frame.borrow_mut();
            let open = frame.as_mut().expect("change set frame");
            for id in fresh {
                if open.before.contains_key(&(table, id)) {
                    continue;
                }
                open.touched.push((table, id));
                open.before.insert((table, id), snapshots.remove(&id));
            }
        });
        Ok(())
    }

    /// Note a row this change set created. Its revisions start from empty.
    pub fn created(&self, table: SyncTable, id: Id) -> Result<(), RepoError> {
        if self.repo.is_none() {
            return Ok(());
        }
        FRAME.with(|frame| {
            let mut frame = frame.borrow_mut();
            let Some(open) = frame.as_mut() else {
                return Err(RepoError::DatabaseError {
                    err: format!("write to {table} outside a change set"),
                });
            };
            if !open.before.contains_key(&(table, id)) {
                open.touched.push((table, id));
                open.before.insert((table, id), None);
            }
            Ok(())
        })
    }

    /// Close the user's open editing sessions (all, or one row's) so the next
    /// save starts a new revision. Clients call this when an editor closes.
    pub fn close_sessions(
        &self,
        account: &Account,
        row: Option<(SyncTable, Id)>,
    ) -> Result<u64, RepoError> {
        match &self.repo {
            Some(repo) => repo.close_sessions(&account.account_id, row),
            None => Ok(0),
        }
    }
}

/// The revisions that take a row from `before` to `after`.
pub fn diff(
    table: SyncTable,
    row_id: Id,
    before: Option<&RowSnapshot>,
    after: Option<&RowSnapshot>,
    edited_at_ms: i64,
) -> Vec<RevisionDraft> {
    let Some(scope_id) = after.or(before).map(|s| s.scope_id) else {
        return Vec::new();
    };
    let draft = |field: &str, before: Option<Value>, after: Option<Value>| RevisionDraft {
        table,
        row_id,
        scope_id,
        field: field.to_string(),
        before,
        after,
    };
    let mut drafts = Vec::new();
    match (before, after) {
        (None, None) => {}
        (None, Some(after)) => {
            drafts.push(draft("created", None, Some(Value::Bool(true))));
            for (field, value) in &after.fields {
                drafts.push(draft(field, None, Some(value.clone())));
            }
        }
        (Some(before), None) => {
            // Purged outright. Writes don't do this (deletes are soft), but
            // history must still show the row went away.
            if !before.fields.contains_key("deleted") {
                drafts.push(draft(
                    "deleted",
                    None,
                    Some(Value::from(edited_at_ms / 1000)),
                ));
            }
        }
        (Some(before), Some(after)) => {
            let mut fields: Vec<&String> =
                before.fields.keys().chain(after.fields.keys()).collect();
            fields.sort();
            fields.dedup();
            for field in fields {
                let old = before.fields.get(field);
                let new = after.fields.get(field);
                if old != new {
                    drafts.push(draft(field, old.cloned(), new.cloned()));
                }
            }
        }
    }
    drafts
}

/// Holds events raised inside a change set until it commits.
#[derive(Debug)]
struct DeferredEvents {
    inner: Arc<dyn EventPort>,
}

impl EventPort for DeferredEvents {
    fn emit(&self, event: ZealotEvent) {
        let deferred = FRAME.with(|frame| match frame.borrow_mut().as_mut() {
            Some(open) => {
                open.events.push(event.clone());
                true
            }
            None => false,
        });
        if !deferred {
            self.inner.emit(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn id(n: i64) -> Id {
        Id::try_from(n).unwrap()
    }

    fn snap(fields: &[(&str, Value)]) -> RowSnapshot {
        RowSnapshot {
            scope_id: id(1),
            fields: fields
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        }
    }

    #[test]
    fn create_records_created_and_each_field() {
        let after = snap(&[
            ("title", json!("A")),
            ("attr:Status", json!({"text": "To Do"})),
        ]);
        let drafts = diff(SyncTable::Item, id(5), None, Some(&after), 0);
        let fields: Vec<_> = drafts.iter().map(|d| d.field.as_str()).collect();
        assert_eq!(fields, ["created", "attr:Status", "title"]);
        assert!(drafts.iter().all(|d| d.before.is_none()));
    }

    #[test]
    fn update_records_only_changed_fields() {
        let before = snap(&[("title", json!("A")), ("content", json!("x"))]);
        let after = snap(&[
            ("title", json!("A")),
            ("content", json!("y")),
            ("deleted", json!(9)),
        ]);
        let drafts = diff(SyncTable::Item, id(5), Some(&before), Some(&after), 0);
        assert_eq!(drafts.len(), 2);
        assert_eq!(drafts[0].field, "content");
        assert_eq!(drafts[0].before, Some(json!("x")));
        assert_eq!(drafts[1].field, "deleted");
        assert_eq!(drafts[1].before, None);
    }

    #[test]
    fn unchanged_row_records_nothing() {
        let row = snap(&[("title", json!("A"))]);
        assert!(diff(SyncTable::Item, id(5), Some(&row), Some(&row), 0).is_empty());
    }
}
