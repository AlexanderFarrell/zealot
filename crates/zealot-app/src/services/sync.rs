//! Sync v2 between a replica and its hub (Design §1, §4): ID leases,
//! promotion, push, pull and per-field merge.
//!
//! **Push** (on the hub): a replica sends its pending change sets under each
//! author's key. Per field, the hub compares the pushed revision's `before`
//! with what it holds now. Unchanged: the edit lands. Changed on both sides:
//! an item body is merged by line (two appends both survive); otherwise the
//! edit made later wins, by edit time clamped to the hub's clock, and the
//! other side is kept as a lost revision. A role or schema failure rejects
//! the whole change set, which the hub keeps as rejected revisions.
//!
//! **Pull** (on the replica): accepted revisions after the last number the
//! replica saw, applied in hub order and stored in its history. A field with
//! a pending local edit keeps the local value; that edit is pushed next.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt::Debug,
    sync::Arc,
};

use serde::Serialize;
use serde_json::Value;
use zealot_domain::{account::Account, common::id::Id, scope::ScopeRole};

use crate::{
    change_set::{ChangeOptions, ChangeSets, now_ms},
    merge::merge3,
    repos::{
        account::AccountRepo,
        common::RepoError,
        revision::{
            LIFECYCLE_FIELDS, Revision, RevisionRepo, RevisionState, StoredRevision, SyncTable,
        },
        scope::ScopeRepo,
        sync::{IdCounter, IdLease, LEASE_SIZE, LeaseState, NodeRole, PROMOTION_JUMP, SyncRepo},
    },
    services::item::ItemService,
    sync::{
        ChangeSetOutcome, FieldOutcome, FieldResult, PullPage, PushResult, SystemNames,
        WireChangeSet, WireError, WireRevision, from_wire, to_wire, value_from_wire, value_to_wire,
    },
};

/// Revisions per pull page.
pub const PULL_PAGE: i64 = 500;

/// Change sets per push request.
pub const PUSH_BATCH: usize = 50;

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    /// A lease belongs to one user's device, so it needs a device key.
    #[error("an ID lease is issued to a device key, not a browser session")]
    NoDevice,
    /// Only the hub owns the counter, takes pushes and serves pulls.
    #[error("this server is a replica; ask its hub")]
    NotHub,
    /// Only a replica pushes and pulls.
    #[error("this server is a hub; only a replica syncs with a hub")]
    NotReplica,
    #[error("not a member of scope {0}")]
    NotMember(i64),
    #[error("hub: {0}")]
    Hub(#[from] HubError),
    #[error(transparent)]
    Wire(#[from] WireError),
    #[error(transparent)]
    Repo(#[from] RepoError),
}

/// What went wrong talking to the hub.
#[derive(Debug, Clone, thiserror::Error)]
pub enum HubError {
    /// This replica holds no hub key for the user.
    #[error("no hub key for user {0}")]
    NoKey(i64),
    /// The hub answered with an error (revoked key, not a member...).
    #[error("refused: {0}")]
    Refused(String),
    #[error("unreachable: {0}")]
    Unreachable(String),
}

/// The replica's way to its hub. The server talks HTTP with a key per local
/// user; tests call a hub's service directly.
pub trait HubPort: Send + Sync {
    /// Push one user's change sets under that user's key.
    fn push(
        &self,
        account_id: i64,
        change_sets: &[WireChangeSet],
    ) -> Result<Vec<PushResult>, HubError>;
    /// Accepted revisions of a scope after `after`.
    fn pull(&self, scope_id: i64, after: i64, limit: i64) -> Result<PullPage, HubError>;
}

/// What one sync did, for the person who ran it.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SyncReport {
    pub pushed: usize,
    pub accepted: usize,
    pub merged: usize,
    pub lost: usize,
    pub rejected: usize,
    /// Change sets left pending: users with no hub key here, or refused.
    pub held: usize,
    pub held_users: Vec<i64>,
    pub pulled: usize,
    /// Pulled fields not applied because a local edit is waiting to push.
    pub kept_local: usize,
}

#[derive(Debug)]
pub struct SyncService {
    repo: Arc<dyn SyncRepo>,
    revisions: Option<Arc<dyn RevisionRepo>>,
    scopes: Option<Arc<dyn ScopeRepo>>,
    accounts: Option<Arc<dyn AccountRepo>>,
    item: Option<Arc<ItemService>>,
    change_sets: Option<Arc<ChangeSets>>,
}

/// A row's fields as written by sync, in order.
type Writes = Vec<(String, Option<Value>)>;

impl SyncService {
    pub fn new(repo: &Arc<dyn SyncRepo>) -> Self {
        Self {
            repo: Arc::clone(repo),
            revisions: None,
            scopes: None,
            accounts: None,
            item: None,
            change_sets: None,
        }
    }

    /// Push and pull need the revisions and the write path.
    pub fn with_sync(
        mut self,
        revisions: &Arc<dyn RevisionRepo>,
        scopes: &Arc<dyn ScopeRepo>,
        accounts: &Arc<dyn AccountRepo>,
        item: &Arc<ItemService>,
        change_sets: &Arc<ChangeSets>,
    ) -> Self {
        self.revisions = Some(Arc::clone(revisions));
        self.scopes = Some(Arc::clone(scopes));
        self.accounts = Some(Arc::clone(accounts));
        self.item = Some(Arc::clone(item));
        self.change_sets = Some(Arc::clone(change_sets));
        self
    }

    fn parts(&self) -> Parts<'_> {
        Parts {
            revisions: self.revisions.as_ref().expect("SyncService::with_sync"),
            scopes: self.scopes.as_ref().expect("SyncService::with_sync"),
            accounts: self.accounts.as_ref().expect("SyncService::with_sync"),
            item: self.item.as_ref().expect("SyncService::with_sync"),
            change_sets: self.change_sets.as_ref().expect("SyncService::with_sync"),
        }
    }

    pub fn id_counter(&self) -> Result<IdCounter, SyncError> {
        Ok(self.repo.id_counter()?)
    }

    fn role(&self) -> Result<NodeRole, SyncError> {
        Ok(self.repo.id_counter()?.role)
    }

    /// On the hub: a lease of [`LEASE_SIZE`] IDs for the caller's device.
    pub fn issue_lease(
        &self,
        account: &Account,
        device: Option<&str>,
    ) -> Result<IdLease, SyncError> {
        let device = device.ok_or(SyncError::NoDevice)?;
        if self.role()? != NodeRole::Hub {
            return Err(SyncError::NotHub);
        }
        Ok(self
            .repo
            .issue_lease(&account.account_id, device, LEASE_SIZE)?)
    }

    /// On a replica: keep a lease the hub issued.
    pub fn install_lease(&self, lease: &IdLease) -> Result<(), SyncError> {
        Ok(self.repo.install_lease(lease.start_id, lease.end_id)?)
    }

    /// Make this database a replica of a hub. Used when a device is set up
    /// from a copy of the hub's database; it takes IDs only from leases.
    pub fn make_replica(&self) -> Result<(), SyncError> {
        Ok(self.repo.make_replica()?)
    }

    /// Make this database the hub (R19). Its counter jumps
    /// [`PROMOTION_JUMP`] past the highest ID it holds. Returns the new
    /// counter.
    pub fn promote(&self) -> Result<i64, SyncError> {
        Ok(self.repo.promote(PROMOTION_JUMP)?)
    }

    /// This install's system types and kinds, for the wire.
    pub fn system_names(&self) -> Result<SystemNames, SyncError> {
        Ok(SystemNames::new(
            &self.repo.system_types()?,
            &self.repo.system_kinds()?,
        ))
    }

    // ----- Hub -----

    /// On the hub: accepted revisions of a scope after `after`, for a member.
    pub fn pull(
        &self,
        account: &Account,
        scope_id: i64,
        after: i64,
        limit: i64,
    ) -> Result<PullPage, SyncError> {
        if self.role()? != NodeRole::Hub {
            return Err(SyncError::NotHub);
        }
        let p = self.parts();
        let scope = Id::try_from(scope_id).map_err(|_| SyncError::NotMember(scope_id))?;
        if p.scopes.get_role(&scope, &account.account_id)?.is_none() {
            return Err(SyncError::NotMember(scope_id));
        }
        let names = self.system_names()?;
        let seq = p.revisions.scope_seq(&scope)?;
        let revisions = p
            .revisions
            .list_accepted_after(&scope, after, limit.clamp(1, PULL_PAGE))?
            .iter()
            .map(|r| to_wire(r, &names))
            .collect::<Result<_, _>>()?;
        Ok(PullPage {
            scope_id,
            revisions,
            seq,
        })
    }

    /// On the hub: take change sets pushed under `account`'s key from
    /// `device`, in order.
    pub fn push(
        &self,
        account: &Account,
        device: Option<&str>,
        change_sets: Vec<WireChangeSet>,
    ) -> Result<Vec<PushResult>, SyncError> {
        let device = device.ok_or(SyncError::NoDevice)?;
        if self.role()? != NodeRole::Hub {
            return Err(SyncError::NotHub);
        }
        let names = self.system_names()?;
        let leases: Vec<IdLease> = self
            .repo
            .list_leases()?
            .into_iter()
            .filter(|l| l.state == LeaseState::Issued && l.device.as_deref() == Some(device))
            .collect();
        change_sets
            .into_iter()
            .map(|cs| self.push_one(account, device, &names, &leases, cs))
            .collect()
    }

    fn push_one(
        &self,
        account: &Account,
        device: &str,
        names: &SystemNames,
        leases: &[IdLease],
        cs: WireChangeSet,
    ) -> Result<PushResult, SyncError> {
        let p = self.parts();
        if cs.account_id != i64::from(account.account_id) {
            return Ok(PushResult {
                change_set_id: cs.change_set_id,
                outcome: ChangeSetOutcome::Refused,
                reason: Some(
                    "the change set belongs to another user; push it under their key".into(),
                ),
                fields: Vec::new(),
            });
        }
        // R15a: the edit's own time, but never in the hub's future.
        let edited_at = cs.edited_at.min(now_ms());
        let incoming = match self.check(account, leases, names, &cs) {
            Ok(rows) => rows,
            Err(reason) => return self.reject(&cs, edited_at, device, names, reason),
        };

        // Settle each field against what the hub holds now.
        let mut plan: Vec<RowPlan> = Vec::new();
        for row in incoming {
            let current = p
                .revisions
                .snapshot(row.table, &[row.row_id])?
                .remove(&row.row_id);
            let history = p.revisions.list_for_row(row.table, &row.row_id)?;
            let mut writes = Writes::new();
            let mut fields = Vec::new();
            let mut overwritten = Vec::new();
            let mut lost = Vec::new();
            for rev in &row.revisions {
                if rev.field == "created" {
                    continue;
                }
                let now = current
                    .as_ref()
                    .and_then(|c| c.fields.get(&rev.field))
                    .cloned();
                let latest = history
                    .iter()
                    .rev()
                    .find(|h| h.field == rev.field && h.state == "accepted");
                // Already applied: the same push arrived before.
                if latest.is_some_and(|h| {
                    h.device.as_deref() == Some(device)
                        && h.edited_at == edited_at
                        && h.after == rev.after
                }) {
                    fields.push((rev.field.clone(), FieldOutcome::Accepted));
                    continue;
                }
                let outcome = if current.is_none() || now == rev.before || now == rev.after {
                    writes.push((rev.field.clone(), rev.after.clone()));
                    FieldOutcome::Accepted
                } else if let Some(merged) = merge_body(&rev.field, &rev.before, &now, &rev.after) {
                    writes.push((rev.field.clone(), Some(merged)));
                    FieldOutcome::Merged
                } else if latest.is_none_or(|h| edited_at >= h.edited_at) {
                    // Later edit wins; ties go to arrival order (R15a).
                    writes.push((rev.field.clone(), rev.after.clone()));
                    if let Some(h) = latest {
                        overwritten.push(h.revision_id);
                    }
                    FieldOutcome::Accepted
                } else {
                    lost.push(rev.clone());
                    FieldOutcome::Lost
                };
                fields.push((rev.field.clone(), outcome));
            }
            plan.push(RowPlan {
                row,
                exists: current.is_some(),
                writes,
                fields,
                overwritten,
                lost,
            });
        }

        let author = account.clone();
        let applied = p.change_sets.run_with(
            ChangeOptions {
                account_id: account.account_id,
                device: Some(device.to_string()),
                edited_at: Some(edited_at),
                record: true,
            },
            || -> Result<(), SyncError> {
                for rp in &plan {
                    let (table, row_id) = (rp.row.table, rp.row.row_id);
                    if !rp.exists {
                        p.change_sets.created(table, row_id)?;
                        p.revisions
                            .create_row(table, &row_id, &rp.row.scope_id, &rp.writes)?;
                    } else if !rp.writes.is_empty() {
                        p.change_sets.touch(table, &[row_id])?;
                        p.revisions.write_fields(table, &row_id, &rp.writes)?;
                    }
                }
                for rp in &plan {
                    if rp.row.table == SyncTable::Item && (!rp.writes.is_empty() || !rp.exists) {
                        p.item
                            .resync_after_restore(&rp.row.row_id, &author)
                            .map_err(|e| RepoError::DatabaseError { err: e.to_string() })?;
                    }
                }
                let lost: Vec<StoredRevision> = plan
                    .iter()
                    .flat_map(|rp| {
                        rp.lost.iter().map(|rev| StoredRevision {
                            scope_id: rp.row.scope_id,
                            table: rp.row.table,
                            row_id: rp.row.row_id,
                            field: rev.field.clone(),
                            before: rev.before.clone(),
                            after: rev.after.clone(),
                            account_id: Some(account.account_id),
                            device: Some(device.to_string()),
                            rule_id: rev.rule_id,
                            edited_at,
                            state: RevisionState::Lost,
                            base_seq: rev.base_seq,
                            hub_seq: None,
                        })
                    })
                    .collect();
                p.revisions.store(&lost)?;
                let overwritten: Vec<i64> = plan
                    .iter()
                    .flat_map(|rp| rp.overwritten.iter().copied())
                    .collect();
                p.revisions.mark_lost(&overwritten)?;
                Ok(())
            },
        );
        if let Err(err) = applied {
            // A write the schema refused: the whole change set is rejected.
            return self.reject(&cs, edited_at, device, names, err.to_string());
        }

        let mut results = Vec::new();
        for rp in &plan {
            let (table, row_id) = (rp.row.table, rp.row.row_id);
            let now = p.revisions.snapshot(table, &[row_id])?.remove(&row_id);
            let history = p.revisions.list_for_row(table, &row_id)?;
            let mut outcomes: Vec<(String, FieldOutcome)> = rp.fields.clone();
            if rp.row.revisions.iter().any(|r| r.field == "created") {
                outcomes.insert(0, ("created".into(), FieldOutcome::Accepted));
            }
            for (field, outcome) in outcomes {
                let hub_seq = history
                    .iter()
                    .rev()
                    .find(|h| h.field == field && h.state == "accepted")
                    .and_then(|h| h.hub_seq);
                let value = now.as_ref().and_then(|n| n.fields.get(&field));
                results.push(FieldResult {
                    table: table.as_str().into(),
                    row_id: i64::from(row_id),
                    value: value_to_wire(&field, value, names)?,
                    field,
                    outcome,
                    hub_seq,
                    row_exists: now.is_some(),
                });
            }
        }
        Ok(PushResult {
            change_set_id: cs.change_set_id,
            outcome: ChangeSetOutcome::Accepted,
            reason: None,
            fields: results,
        })
    }

    /// Validate a pushed change set: tables and rows known, the user may
    /// write every scope it touches (R5), rows stay in their scope, and new
    /// rows take IDs from a lease this device holds. Returns its rows, or why
    /// it is rejected.
    fn check(
        &self,
        account: &Account,
        leases: &[IdLease],
        names: &SystemNames,
        cs: &WireChangeSet,
    ) -> Result<Vec<IncomingRow>, String> {
        let p = self.parts();
        let mut rows: Vec<IncomingRow> = Vec::new();
        for wire in &cs.revisions {
            let rev = from_wire(wire.clone(), names).map_err(|e| e.to_string())?;
            let table = SyncTable::from_name(&rev.table)
                .ok_or_else(|| format!("unknown table {}", rev.table))?;
            let row_id = Id::try_from(rev.row_id).map_err(|e| e.to_string())?;
            let scope_id = Id::try_from(rev.scope_id).map_err(|e| e.to_string())?;
            match rows
                .iter_mut()
                .find(|r| r.table == table && r.row_id == row_id)
            {
                Some(row) if row.scope_id == scope_id => row.revisions.push(rev),
                Some(_) => return Err(format!("{table} {} is in two scopes", i64::from(row_id))),
                None => rows.push(IncomingRow {
                    table,
                    row_id,
                    scope_id,
                    revisions: vec![rev],
                }),
            }
        }
        let mut roles: HashMap<Id, Option<ScopeRole>> = HashMap::new();
        for row in &rows {
            let role = match roles.get(&row.scope_id) {
                Some(role) => *role,
                None => {
                    let role = p
                        .scopes
                        .get_role(&row.scope_id, &account.account_id)
                        .map_err(|e| e.to_string())?;
                    roles.insert(row.scope_id, role);
                    role
                }
            };
            match role {
                Some(ScopeRole::Owner | ScopeRole::Editor) => {}
                Some(ScopeRole::Viewer) => {
                    return Err(format!(
                        "viewer of scope {} cannot edit",
                        i64::from(row.scope_id)
                    ));
                }
                None => return Err(format!("not a member of scope {}", i64::from(row.scope_id))),
            }
            let existing = p
                .revisions
                .snapshot(row.table, &[row.row_id])
                .map_err(|e| e.to_string())?
                .remove(&row.row_id);
            let creates = row.revisions.iter().any(|r| r.field == "created");
            match existing {
                Some(snap) if snap.scope_id != row.scope_id => {
                    return Err(format!(
                        "{} {} is not in scope {}",
                        row.table,
                        i64::from(row.row_id),
                        i64::from(row.scope_id)
                    ));
                }
                Some(_) => {}
                None if !creates => {
                    return Err(format!(
                        "{} {} does not exist",
                        row.table,
                        i64::from(row.row_id)
                    ));
                }
                None => {
                    let id = i64::from(row.row_id);
                    if !leases.iter().any(|l| l.start_id <= id && id < l.end_id) {
                        return Err(format!(
                            "{} {} is not in an ID lease issued to this device",
                            row.table,
                            i64::from(row.row_id)
                        ));
                    }
                }
            }
        }
        Ok(rows)
    }

    /// Keep a rejected change set on the hub (R16) and tell the replica what
    /// the hub holds instead.
    fn reject(
        &self,
        cs: &WireChangeSet,
        edited_at: i64,
        device: &str,
        names: &SystemNames,
        reason: String,
    ) -> Result<PushResult, SyncError> {
        let p = self.parts();
        let mut stored = Vec::new();
        let mut fields = Vec::new();
        for wire in &cs.revisions {
            // Kept as sent when the names don't resolve here.
            let rev = from_wire(wire.clone(), names).unwrap_or_else(|_| wire.clone());
            let (Some(table), Ok(row_id), Ok(scope_id)) = (
                SyncTable::from_name(&rev.table),
                Id::try_from(rev.row_id),
                Id::try_from(rev.scope_id),
            ) else {
                continue;
            };
            let now = p.revisions.snapshot(table, &[row_id])?.remove(&row_id);
            fields.push(FieldResult {
                table: rev.table.clone(),
                row_id: rev.row_id,
                field: rev.field.clone(),
                outcome: FieldOutcome::Rejected,
                hub_seq: None,
                value: value_to_wire(
                    &rev.field,
                    now.as_ref().and_then(|n| n.fields.get(&rev.field)),
                    names,
                )?,
                row_exists: now.is_some(),
            });
            stored.push(StoredRevision {
                scope_id,
                table,
                row_id,
                field: rev.field,
                before: rev.before,
                after: rev.after,
                account_id: Id::try_from(cs.account_id).ok(),
                device: Some(device.to_string()),
                rule_id: rev.rule_id,
                edited_at,
                state: RevisionState::Rejected,
                base_seq: rev.base_seq,
                hub_seq: None,
            });
        }
        // A scope the hub doesn't have can't hold the revisions.
        stored.retain(|s| p.revisions.scope_seq(&s.scope_id).is_ok());
        p.revisions.store(&stored)?;
        Ok(PushResult {
            change_set_id: cs.change_set_id,
            outcome: ChangeSetOutcome::Rejected,
            reason: Some(reason),
            fields,
        })
    }

    // ----- Replica -----

    /// On a replica: push every pending change set, then pull every scope
    /// this replica holds.
    pub fn sync_now(&self, hub: &dyn HubPort) -> Result<SyncReport, SyncError> {
        if self.role()? != NodeRole::Replica {
            return Err(SyncError::NotReplica);
        }
        let names = self.system_names()?;
        let mut report = SyncReport::default();
        self.push_pending(hub, &names, &mut report)?;
        self.pull_all(hub, &names, &mut report)?;
        Ok(report)
    }

    fn push_pending(
        &self,
        hub: &dyn HubPort,
        names: &SystemNames,
        report: &mut SyncReport,
    ) -> Result<(), SyncError> {
        let p = self.parts();
        let pending = p.revisions.list_pending()?;
        // Change sets in order, by author.
        let mut by_set: BTreeMap<i64, Vec<Revision>> = BTreeMap::new();
        for rev in pending {
            by_set.entry(rev.change_set_id).or_default().push(rev);
        }
        let mut by_user: Vec<(i64, Vec<WireChangeSet>)> = Vec::new();
        let mut local: HashMap<i64, Vec<Revision>> = HashMap::new();
        for (change_set_id, revs) in by_set {
            let Some(account_id) = revs[0].account_id.map(i64::from) else {
                continue;
            };
            let cs = WireChangeSet {
                change_set_id,
                account_id,
                device: revs[0].device.clone(),
                edited_at: revs.iter().map(|r| r.edited_at).max().unwrap_or(0),
                revisions: revs
                    .iter()
                    .map(|r| to_wire(r, names))
                    .collect::<Result<_, _>>()?,
            };
            local.insert(change_set_id, revs);
            match by_user.iter_mut().find(|(a, _)| *a == account_id) {
                Some((_, sets)) => sets.push(cs),
                None => by_user.push((account_id, vec![cs])),
            }
        }

        for (account_id, sets) in by_user {
            for batch in sets.chunks(PUSH_BATCH) {
                self.push_batch(hub, account_id, batch, &local, names, report)?;
            }
        }
        Ok(())
    }

    fn push_batch(
        &self,
        hub: &dyn HubPort,
        account_id: i64,
        sets: &[WireChangeSet],
        local: &HashMap<i64, Vec<Revision>>,
        names: &SystemNames,
        report: &mut SyncReport,
    ) -> Result<(), SyncError> {
        let results = match hub.push(account_id, sets) {
            Ok(results) => results,
            Err(HubError::NoKey(_) | HubError::Refused(_)) => {
                report.held += sets.len();
                if !report.held_users.contains(&account_id) {
                    report.held_users.push(account_id);
                }
                return Ok(());
            }
            Err(err) => return Err(err.into()),
        };
        report.pushed += sets.len();
        for result in results {
            let Some(revs) = local.get(&result.change_set_id) else {
                continue;
            };
            self.settle(revs, &result, names, report)?;
        }
        Ok(())
    }

    /// Take the hub's answer for one pushed change set: mark the local
    /// revisions, and where the hub holds something else (merged, lost,
    /// rejected), write the hub's value without recording a new edit.
    fn settle(
        &self,
        revs: &[Revision],
        result: &PushResult,
        names: &SystemNames,
        report: &mut SyncReport,
    ) -> Result<(), SyncError> {
        let p = self.parts();
        if result.outcome == ChangeSetOutcome::Refused {
            report.held += 1;
            return Ok(());
        }
        let pending_after: HashSet<(String, i64, String)> = p
            .revisions
            .list_pending()?
            .into_iter()
            .filter(|r| r.change_set_id != revs[0].change_set_id)
            .map(|r| (r.table, r.row_id, r.field))
            .collect();
        let mut fixes: Vec<(SyncTable, Id, Id, Writes)> = Vec::new();
        for rev in revs {
            let found = result
                .fields
                .iter()
                .find(|f| f.table == rev.table && f.row_id == rev.row_id && f.field == rev.field);
            let (state, hub_seq, take_hub) = match found.map(|f| f.outcome) {
                Some(FieldOutcome::Accepted) | None
                    if result.outcome == ChangeSetOutcome::Accepted =>
                {
                    report.accepted += 1;
                    (
                        RevisionState::Accepted,
                        found.and_then(|f| f.hub_seq),
                        false,
                    )
                }
                Some(FieldOutcome::Merged) => {
                    report.merged += 1;
                    (RevisionState::Accepted, found.and_then(|f| f.hub_seq), true)
                }
                Some(FieldOutcome::Lost) => {
                    report.lost += 1;
                    (RevisionState::Lost, None, true)
                }
                _ => {
                    report.rejected += 1;
                    (RevisionState::Rejected, None, true)
                }
            };
            // The hub number is unique per scope; a re-push may carry one
            // this replica already holds.
            let hub_seq = match hub_seq {
                Some(seq) if !p.revisions.has_hub_seq(&rev.scope_id, seq)? => Some(seq),
                _ => None,
            };
            p.revisions.settle(rev.revision_id, state, hub_seq)?;
            let Some(f) = found.filter(|_| take_hub) else {
                continue;
            };
            if pending_after.contains(&(rev.table.clone(), rev.row_id, rev.field.clone())) {
                continue; // a newer local edit will be pushed next
            }
            let (Some(table), Ok(row_id)) =
                (SyncTable::from_name(&rev.table), Id::try_from(rev.row_id))
            else {
                continue;
            };
            let write = if !f.row_exists {
                // A row the hub never took: it goes away here too.
                if rev.field != "created" {
                    continue;
                }
                ("deleted".to_string(), Some(Value::from(now_ms() / 1000)))
            } else {
                (
                    rev.field.clone(),
                    value_from_wire(&rev.field, f.value.as_ref(), names)?,
                )
            };
            if write.0 == "created" {
                continue;
            }
            match fixes
                .iter_mut()
                .find(|(t, r, _, _)| *t == table && *r == row_id)
            {
                Some((_, _, _, w)) => w.push(write),
                None => fixes.push((table, row_id, rev.scope_id, vec![write])),
            }
        }
        self.write_quietly(&fixes)?;
        Ok(())
    }

    /// Write fields without recording revisions: the replica taking the
    /// hub's value, which its history already has (or will on the next pull).
    fn write_quietly(&self, rows: &[(SyncTable, Id, Id, Writes)]) -> Result<(), SyncError> {
        if rows.is_empty() {
            return Ok(());
        }
        let p = self.parts();
        let owner = self.scope_owner(rows[0].2)?;
        p.change_sets.run_with(
            ChangeOptions {
                account_id: owner.account_id,
                device: None,
                edited_at: Some(now_ms()),
                record: false,
            },
            || -> Result<(), SyncError> {
                for (table, row_id, _, writes) in rows {
                    p.revisions.write_fields(*table, row_id, writes)?;
                }
                for (table, row_id, _, _) in rows {
                    if *table == SyncTable::Item {
                        self.resync(row_id, &owner)?;
                    }
                }
                Ok(())
            },
        )
    }

    fn resync(&self, item_id: &Id, owner: &Account) -> Result<(), SyncError> {
        self.parts()
            .item
            .resync_after_restore(item_id, owner)
            .map_err(|e| RepoError::DatabaseError { err: e.to_string() }.into())
    }

    /// The account rows and resyncs run as when the change isn't the local
    /// user's own: the scope's owner.
    fn scope_owner(&self, scope_id: Id) -> Result<Account, SyncError> {
        let p = self.parts();
        let owner = p
            .scopes
            .list_members(&scope_id)?
            .into_iter()
            .find(|m| m.role == ScopeRole::Owner)
            .ok_or(SyncError::NotMember(i64::from(scope_id)))?;
        p.accounts
            .get_account_by_id(&owner.account_id)?
            .ok_or(SyncError::NotMember(i64::from(scope_id)))
    }

    fn pull_all(
        &self,
        hub: &dyn HubPort,
        names: &SystemNames,
        report: &mut SyncReport,
    ) -> Result<(), SyncError> {
        let p = self.parts();
        for scope in self.repo.list_scope_ids()? {
            let Ok(scope) = Id::try_from(scope) else {
                continue;
            };
            loop {
                let after = p.revisions.scope_seq(&scope)?;
                let page = hub.pull(i64::from(scope), after, PULL_PAGE)?;
                if page.revisions.is_empty() {
                    break;
                }
                let last = page
                    .revisions
                    .iter()
                    .filter_map(|r| r.hub_seq)
                    .max()
                    .unwrap_or(after);
                self.apply_pulled(scope, page.revisions, names, report)?;
                p.revisions.set_scope_seq(&scope, last)?;
                if last >= page.seq {
                    break;
                }
            }
        }
        Ok(())
    }

    /// Apply pulled revisions in hub order, one hub change set at a time,
    /// and store them in history as the hub numbered them.
    fn apply_pulled(
        &self,
        scope: Id,
        revisions: Vec<WireRevision>,
        names: &SystemNames,
        report: &mut SyncReport,
    ) -> Result<(), SyncError> {
        let p = self.parts();
        let pending: HashSet<(String, i64, String)> = p
            .revisions
            .list_pending()?
            .into_iter()
            .map(|r| (r.table, r.row_id, r.field))
            .collect();
        let owner = self.scope_owner(scope)?;

        // Consecutive revisions of one hub change set go together.
        let mut groups: Vec<Vec<WireRevision>> = Vec::new();
        for wire in revisions {
            let Some(seq) = wire.hub_seq else { continue };
            if p.revisions.has_hub_seq(&scope, seq)? {
                continue; // this replica's own push, already settled
            }
            let wire = from_wire(wire, names)?;
            match groups.last_mut() {
                Some(g) if g[0].change_set_id == wire.change_set_id => g.push(wire),
                _ => groups.push(vec![wire]),
            }
        }

        let mut seen: HashMap<(SyncTable, Id), Vec<Revision>> = HashMap::new();
        for group in groups {
            report.pulled += group.len();
            // Rows in first-seen order, with the fields to write.
            let mut rows: Vec<(SyncTable, Id, bool, Writes)> = Vec::new();
            let mut stored = Vec::new();
            for rev in &group {
                let (Some(table), Ok(row_id)) =
                    (SyncTable::from_name(&rev.table), Id::try_from(rev.row_id))
                else {
                    continue;
                };
                stored.push(StoredRevision {
                    scope_id: scope,
                    table,
                    row_id,
                    field: rev.field.clone(),
                    before: rev.before.clone(),
                    after: rev.after.clone(),
                    account_id: rev.account_id.and_then(|a| Id::try_from(a).ok()),
                    device: rev.device.clone(),
                    rule_id: rev.rule_id,
                    edited_at: rev.edited_at,
                    state: RevisionState::Accepted,
                    base_seq: rev.base_seq,
                    hub_seq: rev.hub_seq,
                });
                let idx = match rows
                    .iter()
                    .position(|(t, r, _, _)| *t == table && *r == row_id)
                {
                    Some(i) => i,
                    None => {
                        rows.push((table, row_id, false, Vec::new()));
                        rows.len() - 1
                    }
                };
                if rev.field == "created" {
                    rows[idx].2 = true;
                    continue;
                }
                if pending.contains(&(rev.table.clone(), rev.row_id, rev.field.clone())) {
                    report.kept_local += 1;
                    continue;
                }
                // Already holds a later hub value (its own push, merged).
                if rev.hub_seq < self.local_hub_seq(table, row_id, &rev.field, &mut seen)? {
                    continue;
                }
                let writes = &mut rows[idx].3;
                writes.retain(|(f, _)| *f != rev.field);
                writes.push((rev.field.clone(), rev.after.clone()));
            }
            p.change_sets.run_with(
                ChangeOptions {
                    account_id: owner.account_id,
                    device: None,
                    edited_at: Some(now_ms()),
                    record: false,
                },
                || -> Result<(), SyncError> {
                    let mut items = Vec::new();
                    for (table, row_id, creates, writes) in &rows {
                        let exists = p
                            .revisions
                            .snapshot(*table, &[*row_id])?
                            .contains_key(row_id);
                        if !exists && *creates {
                            p.revisions.create_row(*table, row_id, &scope, writes)?;
                        } else if exists && !writes.is_empty() {
                            p.revisions.write_fields(*table, row_id, writes)?;
                        } else {
                            continue;
                        }
                        if *table == SyncTable::Item {
                            items.push(*row_id);
                        }
                    }
                    for item in items {
                        self.resync(&item, &owner)?;
                    }
                    p.revisions.store(&stored)?;
                    Ok(())
                },
            )?;
        }
        Ok(())
    }

    /// The newest hub number this replica holds for a field, if any.
    fn local_hub_seq(
        &self,
        table: SyncTable,
        row_id: Id,
        field: &str,
        seen: &mut HashMap<(SyncTable, Id), Vec<Revision>>,
    ) -> Result<Option<i64>, SyncError> {
        let history = match seen.entry((table, row_id)) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(self.parts().revisions.list_for_row(table, &row_id)?)
            }
        };
        Ok(history
            .iter()
            .filter(|r| r.field == field && r.state == "accepted")
            .filter_map(|r| r.hub_seq)
            .max())
    }

    // ----- Conflicts -----

    /// Lost and rejected revisions in the caller's scopes, newest first, with
    /// what the field holds now.
    pub fn conflicts(&self, account: &Account, limit: i64) -> Result<Vec<Conflict>, SyncError> {
        let p = self.parts();
        let scopes: Vec<Id> = p
            .scopes
            .list_scopes_for_account(&account.account_id)?
            .into_iter()
            .map(|m| m.scope.scope_id)
            .collect();
        let revisions = p.revisions.list_conflicts(&scopes, limit.clamp(1, 1000))?;
        let mut users: HashMap<Id, Option<String>> = HashMap::new();
        let mut out = Vec::with_capacity(revisions.len());
        for rev in revisions {
            let table = SyncTable::from_name(&rev.table);
            let row = match (table, Id::try_from(rev.row_id)) {
                (Some(t), Ok(id)) => p.revisions.snapshot(t, &[id])?.remove(&id),
                _ => None,
            };
            let item_id = match table {
                Some(SyncTable::Item) => Some(rev.row_id),
                _ => row
                    .as_ref()
                    .and_then(|r| r.fields.get("item_id"))
                    .and_then(Value::as_i64),
            };
            let item_title = match item_id.and_then(|i| Id::try_from(i).ok()) {
                Some(i) => p
                    .revisions
                    .snapshot(SyncTable::Item, &[i])?
                    .remove(&i)
                    .and_then(|r| {
                        r.fields
                            .get("title")
                            .and_then(Value::as_str)
                            .map(String::from)
                    }),
                None => None,
            };
            let user = match rev.account_id {
                Some(a) => match users.get(&a) {
                    Some(u) => u.clone(),
                    None => {
                        let u = p.accounts.get_account_by_id(&a)?.map(|x| x.username);
                        users.insert(a, u.clone());
                        u
                    }
                },
                None => None,
            };
            out.push(Conflict {
                revision_id: rev.revision_id,
                state: rev.state.clone(),
                table: rev.table.clone(),
                row_id: rev.row_id,
                item_id,
                item_title,
                field: rev.field.clone(),
                current: row.as_ref().and_then(|r| r.fields.get(&rev.field)).cloned(),
                before: rev.before,
                after: rev.after,
                user,
                device: rev.device,
                edited_at: rev.edited_at,
            });
        }
        Ok(out)
    }
}

/// One edit that didn't win: lost to a later edit, or rejected by the hub.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Conflict {
    pub revision_id: i64,
    /// `lost` or `rejected`.
    pub state: String,
    pub table: String,
    pub row_id: i64,
    /// The item the row is, or belongs to.
    pub item_id: Option<i64>,
    pub item_title: Option<String>,
    pub field: String,
    /// What the field holds now: the value that won.
    pub current: Option<Value>,
    pub before: Option<Value>,
    /// The value that didn't land.
    pub after: Option<Value>,
    pub user: Option<String>,
    pub device: Option<String>,
    /// Milliseconds since the epoch.
    pub edited_at: i64,
}

struct Parts<'a> {
    revisions: &'a Arc<dyn RevisionRepo>,
    scopes: &'a Arc<dyn ScopeRepo>,
    accounts: &'a Arc<dyn AccountRepo>,
    item: &'a Arc<ItemService>,
    change_sets: &'a Arc<ChangeSets>,
}

struct IncomingRow {
    table: SyncTable,
    row_id: Id,
    scope_id: Id,
    revisions: Vec<WireRevision>,
}

struct RowPlan {
    row: IncomingRow,
    exists: bool,
    writes: Writes,
    fields: Vec<(String, FieldOutcome)>,
    overwritten: Vec<i64>,
    lost: Vec<WireRevision>,
}

/// The three-way merge of an item body changed on both sides, when it
/// merges cleanly.
fn merge_body(
    field: &str,
    base: &Option<Value>,
    ours: &Option<Value>,
    theirs: &Option<Value>,
) -> Option<Value> {
    if field != "content" || LIFECYCLE_FIELDS.contains(&field) {
        return None;
    }
    let text = |v: &Option<Value>| v.as_ref().and_then(Value::as_str).unwrap_or("").to_string();
    merge3(&text(base), &text(ours), &text(theirs)).map(Value::from)
}
