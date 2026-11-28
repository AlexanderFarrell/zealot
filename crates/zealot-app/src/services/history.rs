//! History, restore and rollback by user (Spec R9, R10; Design §3).
//!
//! Everything here reads revisions and writes old values back through one
//! change set run as whoever asked, so a restore or a rollback is itself new
//! history and nothing is rewritten.

use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    sync::Arc,
};

use serde::Serialize;
use serde_json::Value;
use zealot_domain::{account::Account, common::id::Id, scope::ScopeRole};

use crate::{
    change_set::{ChangeSets, now_ms},
    repos::{
        account::AccountRepo,
        common::RepoError,
        revision::{Fields, Revision, RevisionRepo, SyncTable},
        scope::ScopeRepo,
    },
    services::item::{ItemService, ItemServiceError},
};

/// How many revisions an item's history reads at most.
pub const HISTORY_LIMIT: i64 = 2000;

#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error("not found")]
    NotFound,
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("invalid: {0}")]
    Invalid(String),
    #[error(transparent)]
    Repo(#[from] RepoError),
    #[error(transparent)]
    Item(#[from] ItemServiceError),
}

/// One field change in an item's history.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct HistoryChange {
    pub revision_id: i64,
    pub table: String,
    pub row_id: i64,
    pub field: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
}

/// One change set in an item's history: who, when, and what changed.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct HistoryEntry {
    pub change_set_id: i64,
    /// Milliseconds since the Unix epoch.
    pub edited_at: i64,
    pub account_id: Option<Id>,
    pub username: Option<String>,
    pub device: Option<String>,
    /// The client that made it: `cli`, `mcp: claude-code`, `web`...
    pub client: Option<String>,
    pub rule_id: Option<i64>,
    pub changes: Vec<HistoryChange>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RollbackStatus {
    /// Every field the user changed goes back.
    Restored,
    /// Some fields go back; others were changed later by someone else and stay.
    Partial,
    /// Everything the user changed here was changed later by someone else.
    Skipped,
}

/// A field rollback leaves alone because someone else changed it later.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct KeptField {
    pub field: String,
    pub by: Option<String>,
}

/// What rollback does to one row.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RollbackRow {
    pub table: String,
    pub row_id: i64,
    /// The row's item: itself for an item, its owner for a comment or entry.
    pub item_id: Option<i64>,
    pub label: String,
    pub status: RollbackStatus,
    /// Fields that go back. `created` means the row the user created is
    /// deleted; `deleted` means a row the user deleted comes back.
    pub restored: Vec<String>,
    pub kept: Vec<KeptField>,
    #[serde(skip)]
    pub writes: Vec<(String, Option<Value>)>,
}

/// A rollback's preview, and after `apply`, its result.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RollbackPlan {
    pub user: String,
    pub since: i64,
    pub restored: usize,
    pub partial: usize,
    pub skipped: usize,
    pub rows: Vec<RollbackRow>,
    pub applied: bool,
}

pub struct HistoryService {
    revisions: Arc<dyn RevisionRepo>,
    scopes: Arc<dyn ScopeRepo>,
    accounts: Arc<dyn AccountRepo>,
    item: Arc<ItemService>,
    change_sets: Arc<ChangeSets>,
}

impl fmt::Debug for HistoryService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistoryService").finish_non_exhaustive()
    }
}

/// Orders revisions in time: by edit time, then by change set.
fn when(r: &Revision) -> (i64, i64) {
    (r.edited_at, r.change_set_id)
}

impl HistoryService {
    pub fn new(
        revisions: &Arc<dyn RevisionRepo>,
        scopes: &Arc<dyn ScopeRepo>,
        accounts: &Arc<dyn AccountRepo>,
        item: &Arc<ItemService>,
        change_sets: &Arc<ChangeSets>,
    ) -> Self {
        Self {
            revisions: Arc::clone(revisions),
            scopes: Arc::clone(scopes),
            accounts: Arc::clone(accounts),
            item: Arc::clone(item),
            change_sets: Arc::clone(change_sets),
        }
    }

    /// Scopes where the user may write: owner or editor.
    fn writable_scopes(&self, account: &Account) -> Result<Vec<Id>, HistoryError> {
        Ok(self
            .scopes
            .list_scopes_for_account(&account.account_id)?
            .into_iter()
            .filter(|m| matches!(m.role, ScopeRole::Owner | ScopeRole::Editor))
            .map(|m| m.scope.scope_id)
            .collect())
    }

    fn usernames(&self, ids: impl IntoIterator<Item = Id>) -> Result<HashMap<Id, String>, HistoryError> {
        let mut names = HashMap::new();
        for id in ids {
            if names.contains_key(&id) {
                continue;
            }
            if let Some(account) = self.accounts.get_account_by_id(&id)? {
                names.insert(id, account.username);
            }
        }
        Ok(names)
    }

    /// An item's history, newest change first: its own fields and those of
    /// its comments, time blocks, statistic and repeat entries.
    pub fn item_history(
        &self,
        item_id: &Id,
        account: &Account,
    ) -> Result<Vec<HistoryEntry>, HistoryError> {
        if self.item.get_item_by_id(item_id, account)?.is_none()
            && !self.is_deleted_item_visible(item_id, account)?
        {
            return Err(HistoryError::NotFound);
        }
        let revisions = self.revisions.list_for_item(item_id, HISTORY_LIMIT)?;
        let names = self.usernames(revisions.iter().filter_map(|r| r.account_id))?;
        let mut entries: Vec<HistoryEntry> = Vec::new();
        for r in revisions {
            // A session typed back to where it started (kept on the hub so
            // replicas pull the value back) changed nothing.
            if r.before == r.after {
                continue;
            }
            let change = HistoryChange {
                revision_id: r.revision_id,
                table: r.table.clone(),
                row_id: r.row_id,
                field: r.field.clone(),
                before: r.before.clone(),
                after: r.after.clone(),
            };
            match entries.last_mut() {
                Some(entry) if entry.change_set_id == r.change_set_id => entry.changes.push(change),
                _ => entries.push(HistoryEntry {
                    change_set_id: r.change_set_id,
                    edited_at: r.edited_at,
                    account_id: r.account_id,
                    username: r.account_id.and_then(|id| names.get(&id).cloned()),
                    device: r.device.clone(),
                    client: r.client.clone(),
                    rule_id: r.rule_id,
                    changes: vec![change],
                }),
            }
        }
        Ok(entries)
    }

    /// A deleted item has history too: visible when its scope is one of the
    /// user's.
    fn is_deleted_item_visible(&self, item_id: &Id, account: &Account) -> Result<bool, HistoryError> {
        let snapshot = self.revisions.snapshot(SyncTable::Item, &[*item_id])?;
        let Some(row) = snapshot.get(item_id) else {
            return Ok(false);
        };
        let scopes = self.scopes.list_scopes_for_account(&account.account_id)?;
        Ok(scopes.iter().any(|m| m.scope.scope_id == row.scope_id))
    }

    fn revision_for_write(
        &self,
        revision_id: i64,
        account: &Account,
    ) -> Result<(Revision, SyncTable, Id), HistoryError> {
        let revision = self.revisions.get(revision_id)?.ok_or(HistoryError::NotFound)?;
        if !self.writable_scopes(account)?.contains(&revision.scope_id) {
            return Err(HistoryError::Forbidden(
                "you can't edit the scope this revision belongs to".into(),
            ));
        }
        let table = SyncTable::from_name(&revision.table)
            .ok_or_else(|| HistoryError::Invalid(format!("unknown table {}", revision.table)))?;
        let row_id = Id::try_from(revision.row_id)
            .map_err(|e| HistoryError::Invalid(e.to_string()))?;
        Ok((revision, table, row_id))
    }

    /// Restore a row to how it was right after this revision's change set:
    /// every field, deleted or not. Returns the fields written.
    pub fn restore_version(
        &self,
        revision_id: i64,
        account: &Account,
    ) -> Result<Vec<String>, HistoryError> {
        let (revision, table, row_id) = self.revision_for_write(revision_id, account)?;
        let history = self.revisions.list_for_rows(&[(table, row_id)])?;
        let current = self.current_fields(table, row_id)?;
        let target = state_at(&history, when(&revision), &current);
        let writes = changed_fields(&current, &target);
        self.write(account, vec![(table, row_id, writes.clone())])?;
        Ok(writes.into_iter().map(|(f, _)| f).collect())
    }

    /// Put one field back to how it was before this revision. Reverting a
    /// creation deletes the row.
    pub fn revert_field(
        &self,
        revision_id: i64,
        account: &Account,
    ) -> Result<Vec<String>, HistoryError> {
        let (revision, table, row_id) = self.revision_for_write(revision_id, account)?;
        let current = self.current_fields(table, row_id)?;
        let write = if revision.field == "created" {
            ("deleted".to_string(), Some(Value::from(now_ms() / 1000)))
        } else {
            (revision.field.clone(), revision.before.clone())
        };
        if current.get(&write.0) == write.1.as_ref() {
            return Ok(Vec::new());
        }
        if write.0 == "deleted" && current.contains_key("deleted") {
            return Ok(Vec::new());
        }
        let field = write.0.clone();
        self.write(account, vec![(table, row_id, vec![write])])?;
        Ok(vec![field])
    }

    fn current_fields(&self, table: SyncTable, row_id: Id) -> Result<Fields, HistoryError> {
        Ok(self
            .revisions
            .snapshot(table, &[row_id])?
            .remove(&row_id)
            .map(|row| row.fields)
            .unwrap_or_default())
    }

    /// Preview undoing everything `user` changed since `since_ms`, in the
    /// scopes the caller can edit. Nothing changes.
    pub fn rollback_preview(
        &self,
        user: &str,
        since_ms: i64,
        account: &Account,
    ) -> Result<RollbackPlan, HistoryError> {
        let target = self
            .accounts
            .get_account_by_username(user)?
            .ok_or_else(|| HistoryError::Invalid(format!("no user named {user}")))?;
        let scopes = self.writable_scopes(account)?;
        let by_user = self.revisions.list_by_account(&target.account_id, since_ms, &scopes)?;
        let mut rows: Vec<(SyncTable, Id)> = Vec::new();
        for r in &by_user {
            let Some(table) = SyncTable::from_name(&r.table) else { continue };
            let Ok(id) = Id::try_from(r.row_id) else { continue };
            if !rows.contains(&(table, id)) {
                rows.push((table, id));
            }
        }
        let all = self.revisions.list_for_rows(&rows)?;
        let mut by_table: BTreeMap<SyncTable, Vec<Id>> = BTreeMap::new();
        for (table, id) in &rows {
            by_table.entry(*table).or_default().push(*id);
        }
        let mut current: HashMap<(SyncTable, Id), Fields> = HashMap::new();
        for (table, ids) in by_table {
            for (id, row) in self.revisions.snapshot(table, &ids)? {
                current.insert((table, id), row.fields);
            }
        }
        let names = self.usernames(all.iter().filter_map(|r| r.account_id))?;
        let mut plan_rows = Vec::new();
        for (table, id) in rows {
            let fields = current.remove(&(table, id)).unwrap_or_default();
            let history: Vec<&Revision> = all
                .iter()
                .filter(|r| r.table == table.as_str() && r.row_id == i64::from(id))
                .collect();
            if let Some(row) = plan_row(table, id, &history, &fields, target.account_id, since_ms, &names) {
                plan_rows.push(row);
            }
        }
        let count = |s: RollbackStatus| plan_rows.iter().filter(|r| r.status == s).count();
        Ok(RollbackPlan {
            user: target.username,
            since: since_ms,
            restored: count(RollbackStatus::Restored),
            partial: count(RollbackStatus::Partial),
            skipped: count(RollbackStatus::Skipped),
            rows: plan_rows,
            applied: false,
        })
    }

    /// Run the rollback the preview describes, as one change set by the
    /// caller.
    pub fn rollback_apply(
        &self,
        user: &str,
        since_ms: i64,
        account: &Account,
    ) -> Result<RollbackPlan, HistoryError> {
        let mut plan = self.rollback_preview(user, since_ms, account)?;
        let writes = plan
            .rows
            .iter()
            .filter(|r| !r.writes.is_empty())
            .filter_map(|r| {
                let table = SyncTable::from_name(&r.table)?;
                Some((table, Id::try_from(r.row_id).ok()?, r.writes.clone()))
            })
            .collect();
        self.write(account, writes)?;
        plan.applied = true;
        Ok(plan)
    }

    /// Write fields back onto rows as one change set by `account`. The
    /// caller's open editing sessions close first and after, so a restore is
    /// its own step in history and never folds into an edit.
    fn write(
        &self,
        account: &Account,
        rows: Vec<(SyncTable, Id, Vec<(String, Option<Value>)>)>,
    ) -> Result<(), HistoryError> {
        let rows: Vec<_> = rows.into_iter().filter(|(_, _, w)| !w.is_empty()).collect();
        if rows.is_empty() {
            return Ok(());
        }
        self.change_sets.close_sessions(account, None)?;
        self.change_sets.run(account, || -> Result<(), HistoryError> {
            for (table, row_id, writes) in &rows {
                self.change_sets.touch(*table, &[*row_id])?;
                self.revisions.write_fields(*table, row_id, writes)?;
            }
            for (table, row_id, _) in &rows {
                if *table == SyncTable::Item {
                    self.item.resync_after_restore(row_id, account)?;
                }
            }
            Ok(())
        })?;
        self.change_sets.close_sessions(account, None)?;
        Ok(())
    }
}

/// A row's fields as they stood right after the change set at `point`:
/// for each field, the newest value at or before it, else the value before
/// the first change after it, else what the row holds now.
pub fn state_at(history: &[Revision], point: (i64, i64), current: &Fields) -> Fields {
    let mut fields: Vec<&str> = history.iter().map(|r| r.field.as_str()).collect();
    fields.extend(current.keys().map(String::as_str));
    fields.sort_unstable();
    fields.dedup();
    let mut state = Fields::new();
    for field in fields {
        if field == "created" {
            continue;
        }
        let mut revs: Vec<&Revision> = history.iter().filter(|r| r.field == field).collect();
        revs.sort_by_key(|r| (when(r), r.revision_id));
        let value = match revs.iter().rev().find(|r| when(r) <= point) {
            Some(r) => r.after.clone(),
            None => match revs.iter().find(|r| when(r) > point) {
                Some(r) => r.before.clone(),
                None => current.get(field).cloned(),
            },
        };
        if let Some(value) = value {
            state.insert(field.to_string(), value);
        }
    }
    state
}

/// A rollback's start: milliseconds since the epoch, or an RFC 3339 time.
pub fn parse_since(raw: &str) -> Result<i64, HistoryError> {
    if let Ok(ms) = raw.trim().parse::<i64>() {
        return Ok(ms);
    }
    chrono::DateTime::parse_from_rfc3339(raw.trim())
        .map(|t| t.timestamp_millis())
        .map_err(|_| HistoryError::Invalid(format!("since must be milliseconds or RFC 3339, got {raw}")))
}

/// The writes that take `current` to `target`.
pub fn changed_fields(current: &Fields, target: &Fields) -> Vec<(String, Option<Value>)> {
    let mut fields: Vec<&String> = current.keys().chain(target.keys()).collect();
    fields.sort();
    fields.dedup();
    fields
        .into_iter()
        .filter(|f| current.get(*f) != target.get(*f))
        .map(|f| (f.clone(), target.get(f).cloned()))
        .collect()
}

fn label(table: SyncTable, row_id: Id, fields: &Fields) -> String {
    for key in ["title", "name", "key"] {
        if let Some(Value::String(s)) = fields.get(key) {
            return s.clone();
        }
    }
    if let Some(Value::String(s)) = fields.get("content") {
        let line = s.lines().next().unwrap_or_default();
        let short: String = line.chars().take(60).collect();
        if !short.is_empty() {
            return short;
        }
    }
    format!("{table} {}", i64::from(row_id))
}

/// What rollback does to one row the user changed, from the row's whole
/// history (oldest first) and its current fields.
///
/// - A row the user created in the window is deleted, unless someone else
///   changed it since, then it's skipped.
/// - Otherwise each field the user changed goes back to its value before the
///   user's latest run of edits, unless its newest revision is someone
///   else's: that field stays.
pub fn plan_row(
    table: SyncTable,
    row_id: Id,
    history: &[&Revision],
    current: &Fields,
    user: Id,
    since_ms: i64,
    names: &HashMap<Id, String>,
) -> Option<RollbackRow> {
    let mine = |r: &Revision| r.account_id == Some(user) && r.edited_at >= since_ms;
    let name = |r: &Revision| r.account_id.and_then(|id| names.get(&id).cloned());
    let item_id = match table {
        SyncTable::Item => Some(i64::from(row_id)),
        _ => current.get("item_id").and_then(Value::as_i64),
    };
    let mut row = RollbackRow {
        table: table.as_str().to_string(),
        row_id: i64::from(row_id),
        item_id,
        label: label(table, row_id, current),
        status: RollbackStatus::Restored,
        restored: Vec::new(),
        kept: Vec::new(),
        writes: Vec::new(),
    };

    if let Some(created) = history.iter().find(|r| r.field == "created" && mine(r)) {
        let others: Vec<&&Revision> = history
            .iter()
            .filter(|r| when(r) > when(created) && r.account_id != Some(user))
            .collect();
        if others.is_empty() {
            if current.contains_key("deleted") {
                return None;
            }
            // Undoing a creation: the row the user made goes away.
            row.restored.push("created".into());
            row.writes.push(("deleted".into(), Some(Value::from(now_ms() / 1000))));
        } else {
            row.status = RollbackStatus::Skipped;
            let mut seen = Vec::new();
            for r in others {
                if !seen.contains(&r.field) {
                    seen.push(r.field.clone());
                    row.kept.push(KeptField { field: r.field.clone(), by: name(r) });
                }
            }
        }
        return Some(row);
    }

    let mut fields: Vec<&str> = history
        .iter()
        .filter(|r| mine(r) && r.field != "created")
        .map(|r| r.field.as_str())
        .collect();
    fields.sort_unstable();
    fields.dedup();
    for field in fields {
        let revs: Vec<&&Revision> = history.iter().filter(|r| r.field == field).collect();
        let Some(newest) = revs.last() else { continue };
        // The user's latest run of edits to this field, and the value before it.
        let run: Vec<&&&Revision> = revs
            .iter()
            .rev()
            .skip_while(|r| !mine(r))
            .take_while(|r| mine(r))
            .collect();
        let Some(run_start) = run.last() else { continue };
        let value = run_start.before.clone();
        if current.get(field) == value.as_ref() {
            // Already back where it was (a rollback ran before): nothing to do.
            continue;
        }
        if !mine(newest) {
            row.kept.push(KeptField { field: field.to_string(), by: name(newest) });
            continue;
        }
        row.restored.push(field.to_string());
        row.writes.push((field.to_string(), value));
    }
    row.status = match (row.restored.is_empty(), row.kept.is_empty()) {
        (true, true) => return None,
        (false, true) => RollbackStatus::Restored,
        (false, false) => RollbackStatus::Partial,
        (true, false) => RollbackStatus::Skipped,
    };
    Some(row)
}
