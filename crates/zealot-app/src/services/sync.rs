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
    sync::{Arc, Mutex, RwLock},
};

use serde::Serialize;
use serde_json::Value;
use zealot_domain::{
    account::{Account, CreateAccountDto},
    common::id::Id,
    item::Item,
    scope::ScopeRole,
};

use crate::{
    change_set::{ChangeOptions, ChangeSets, now_ms},
    join::{JoinMember, JoinRequest, JoinResponse, Remap, mentions_ids},
    merge::merge3,
    ports::{events::ZealotEvent, media::MediaPort},
    repos::{
        account::AccountRepo,
        common::RepoError,
        revision::{
            LIFECYCLE_FIELDS, Revision, RevisionRepo, RevisionState, StoredRevision, SyncTable,
        },
        scope::ScopeRepo,
        sync::{
            IdCounter, IdLease, LEASE_SIZE, LeaseState, MediaRow, NodeRole, PROMOTION_JUMP,
            SyncRepo,
        },
    },
    services::item::ItemService,
    sync::{
        ChangeSetOutcome, FieldOutcome, FieldResult, PullPage, PushResult, ScopeSnapshot,
        SnapshotRow, SystemNames, WireChangeSet, WireError, WireMember, WireRevision, WireScope,
        from_wire, to_wire, value_from_wire, value_to_wire,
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
    /// This replica has no hub configured.
    #[error("this server has no hub; run `zealot-server replica init` first")]
    NoHub,
    /// The person paused sync on this replica (Z-E17-024).
    #[error("sync is paused")]
    Paused,
    /// The replica config couldn't be written.
    #[error("replica config: {0}")]
    Config(String),
    /// No such media file, or its bytes aren't here or on the hub.
    #[error("media file not found: {0}")]
    MediaMissing(String),
    /// Bytes that don't match the manifest's hash.
    #[error("media file {0} doesn't match its hash")]
    MediaHash(String),
    #[error("media: {0}")]
    Media(String),
    /// Bootstrap needs a database that holds nothing yet.
    #[error("this database already holds data; a replica starts from an empty one")]
    NotEmpty,
    /// A join the hub can't take as sent (Spec R19a).
    #[error("join: {0}")]
    Join(String),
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
    /// The hub won't take the key: revoked, or not this user's (Epic R22).
    #[error("key refused: {0}")]
    Unauthorized(String),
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
    /// The scopes the pulling user belongs to.
    fn scopes(&self) -> Result<Vec<WireScope>, HubError>;
    /// Everything in one scope, for bootstrap.
    fn snapshot(&self, scope_id: i64) -> Result<ScopeSnapshot, HubError>;
    /// A new block of IDs for this device.
    fn lease(&self) -> Result<IdLease, HubError>;
    /// A media file's bytes, by manifest row.
    fn media_get(&self, media_id: i64) -> Result<Vec<u8>, HubError>;
    /// Give the hub a media file's bytes, by manifest row.
    fn media_put(&self, media_id: i64, bytes: &[u8]) -> Result<(), HubError>;
    /// Manifest rows in the user's scopes whose bytes the hub doesn't have.
    fn media_missing(&self) -> Result<Vec<i64>, HubError>;
    /// Upload a standalone scope as a new scope on the hub (Spec R19a).
    fn join(&self, request: &JoinRequest) -> Result<JoinResponse, HubError>;
    /// On a promoted hub: claim ID ranges the dead hub issued to this
    /// device (Spec R19).
    fn claim(&self, ranges: &[(i64, i64)]) -> Result<(), HubError>;
}

/// The last sync this replica ran, for the person or app watching it.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncStatus {
    /// Whether this server is a replica with a hub to sync with.
    pub configured: bool,
    pub hub_url: Option<String>,
    /// Milliseconds since the epoch.
    pub last_run: Option<i64>,
    pub last_ok: Option<i64>,
    pub last_error: Option<String>,
    pub last_report: Option<SyncReport>,
    /// Whether the last attempt to reach the hub succeeded.
    pub hub_reachable: Option<bool>,
    /// Whether the hub keys could be read (Z-E17-013 R4a).
    pub keys_available: Option<bool>,
    /// The last failure was the hub refusing the key (Epic R22).
    pub auth_failed: bool,
    /// When the next sync is due at the latest, epoch ms.
    pub next_sync_at: Option<i64>,
    /// Seconds of backoff in force after failures.
    pub backoff_secs: Option<u64>,
    /// Change sets not yet on the hub.
    pub pending: i64,
    /// Users whose change sets are held: no hub key here, or refused.
    pub held_users: Vec<i64>,
    /// This daemon's data folder.
    pub data_dir: Option<String>,
    /// The person paused sync: no hub traffic until resumed (Z-E17-024).
    pub paused: bool,
}

/// Keeps "Pause Sync" across restarts: the daemon writes it to the replica
/// config (Z-E17-024).
pub trait PauseStore: Send + Sync {
    fn save(&self, paused: bool) -> Result<(), String>;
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
    /// This replica's hub, once the server has one configured.
    hub: RwLock<Option<(String, Arc<dyn HubPort>)>>,
    status: Mutex<SyncStatus>,
    /// One sync at a time: the loop and "Sync now" share it.
    running: Mutex<()>,
    /// Media files on this server, for the manifest's bytes.
    media: Option<Arc<dyn MediaPort>>,
    /// Download every media file after a sync (Spec R13).
    keep_all_media: std::sync::atomic::AtomicBool,
    /// Someone asked for a pull now (the hub's nudge, Z-E17-020).
    pull_requested: std::sync::atomic::AtomicBool,
    /// Sync is paused: nothing talks to the hub (Z-E17-024).
    paused: std::sync::atomic::AtomicBool,
    pause_store: RwLock<Option<Arc<dyn PauseStore>>>,
}

impl Debug for dyn PauseStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PauseStore")
    }
}

impl Debug for dyn HubPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HubPort")
    }
}

/// Snapshot tables in the order a replica creates them: types and kinds
/// before the items that use them, items before what hangs off them.
const SNAPSHOT_ORDER: [SyncTable; 9] = [
    SyncTable::ItemType,
    SyncTable::AttributeKind,
    SyncTable::Rule,
    SyncTable::Item,
    SyncTable::Comment,
    SyncTable::TimeBlock,
    SyncTable::StatisticEntry,
    SyncTable::RepeatEntry,
    SyncTable::MediaFile,
];

/// Fields that point at other rows, written once every row exists.
fn is_link_field(field: &str) -> bool {
    field == "types" || field == "kinds" || field == "deleted" || field.starts_with("attr:")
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
            hub: RwLock::new(None),
            status: Mutex::new(SyncStatus::default()),
            running: Mutex::new(()),
            media: None,
            keep_all_media: std::sync::atomic::AtomicBool::new(false),
            pull_requested: std::sync::atomic::AtomicBool::new(false),
            paused: std::sync::atomic::AtomicBool::new(false),
            pause_store: RwLock::new(None),
        }
    }

    /// The media files the manifest describes.
    pub fn with_media(mut self, media: &Arc<dyn MediaPort>) -> Self {
        self.media = Some(Arc::clone(media));
        self
    }

    /// Download every media file after each sync, not only on first open.
    pub fn set_keep_all_media(&self, keep: bool) {
        self.keep_all_media
            .store(keep, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether the person paused sync on this replica.
    pub fn is_paused(&self) -> bool {
        self.paused.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Where "Pause Sync" is kept; the daemon sets it at start.
    pub fn set_pause_store(&self, store: Arc<dyn PauseStore>) {
        *self.pause_store.write().expect("pause store lock") = Some(store);
    }

    /// Take "Pause Sync" as read from the replica config, without saving.
    pub fn load_paused(&self, paused: bool) {
        self.paused
            .store(paused, std::sync::atomic::Ordering::Relaxed);
        self.status.lock().expect("status lock").paused = paused;
    }

    /// Pause or resume sync, and keep the choice. While paused nothing talks
    /// to the hub; the daemon's loop syncs at once on resume.
    pub fn set_paused(&self, paused: bool) -> Result<(), SyncError> {
        if self.role()? != NodeRole::Replica {
            return Err(SyncError::NotReplica);
        }
        if let Some(store) = self.pause_store.read().expect("pause store lock").as_ref() {
            store.save(paused).map_err(SyncError::Config)?;
        }
        self.load_paused(paused);
        Ok(())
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

    /// Whether this server runs scheduled and event rules: the hub or a
    /// standalone install does, a replica never does (Spec R18, Design §6).
    /// Manual runs work everywhere. If the role can't be read, rules run,
    /// as they did before Sync v2.
    pub fn runs_rules(&self) -> bool {
        self.role().map_or(true, |role| role != NodeRole::Replica)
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
            members: self.wire_members(&scope)?,
        })
    }

    /// The scope's users as a replica stores them.
    fn wire_members(&self, scope: &Id) -> Result<Vec<WireMember>, SyncError> {
        let p = self.parts();
        let mut out = Vec::new();
        for m in p.scopes.list_members(scope)? {
            let Some(account) = p.accounts.get_account_by_id(&m.account_id)? else {
                continue;
            };
            out.push(WireMember {
                account_id: i64::from(m.account_id),
                username: account.username,
                email: account.email.to_string(),
                given_name: account.given_name,
                surname: account.surname,
                kind: m.kind.as_str().to_string(),
                role: m.role.as_str().to_string(),
            });
        }
        Ok(out)
    }

    /// On the hub: the scopes this user belongs to.
    pub fn scopes_for(&self, account: &Account) -> Result<Vec<WireScope>, SyncError> {
        if self.role()? != NodeRole::Hub {
            return Err(SyncError::NotHub);
        }
        self.parts()
            .scopes
            .list_scopes_for_account(&account.account_id)?
            .into_iter()
            .map(|m| {
                Ok(WireScope {
                    promoted_seq: self.repo.scope_promoted_seq(&m.scope.scope_id)?,
                    scope_id: i64::from(m.scope.scope_id),
                    name: m.scope.name,
                    role: m.role.as_str().to_string(),
                })
            })
            .collect()
    }

    /// On the hub: everything in a scope, for a member's new replica. The
    /// sequence is read first, so an edit landing meanwhile is in the rows
    /// and also pulled again after; applying it twice changes nothing.
    pub fn snapshot(&self, account: &Account, scope_id: i64) -> Result<ScopeSnapshot, SyncError> {
        if self.role()? != NodeRole::Hub {
            return Err(SyncError::NotHub);
        }
        let p = self.parts();
        let scope = Id::try_from(scope_id).map_err(|_| SyncError::NotMember(scope_id))?;
        let role = p
            .scopes
            .get_role(&scope, &account.account_id)?
            .ok_or(SyncError::NotMember(scope_id))?;
        let name = p
            .scopes
            .list_scopes_for_account(&account.account_id)?
            .into_iter()
            .find(|m| m.scope.scope_id == scope)
            .map(|m| m.scope.name)
            .unwrap_or_default();
        let seq = p.revisions.scope_seq(&scope)?;
        let members = self.wire_members(&scope)?;
        let rows = self.scope_rows(&scope)?;
        Ok(ScopeSnapshot {
            scope: WireScope {
                scope_id,
                name,
                role: role.as_str().to_string(),
                promoted_seq: None,
            },
            seq,
            members,
            rows,
        })
    }

    /// Every row of a scope as a snapshot carries it, deleted ones
    /// included, system types and kinds by name.
    fn scope_rows(&self, scope: &Id) -> Result<Vec<SnapshotRow>, SyncError> {
        let p = self.parts();
        let names = self.system_names()?;
        let mut rows = Vec::new();
        for table in SNAPSHOT_ORDER {
            let ids = self.repo.list_scope_rows(table, scope)?;
            let mut snap = p.revisions.snapshot(table, &ids)?;
            let times: HashMap<Id, (i64, i64)> = if table == SyncTable::Item {
                self.repo
                    .item_times(&ids)?
                    .into_iter()
                    .map(|(id, c, u)| (id, (c, u)))
                    .collect()
            } else {
                HashMap::new()
            };
            for id in ids {
                let Some(row) = snap.remove(&id) else {
                    continue;
                };
                let mut fields = serde_json::Map::new();
                for (field, value) in row.fields {
                    if let Some(v) = value_to_wire(&field, Some(&value), &names)? {
                        fields.insert(field, v);
                    }
                }
                rows.push(SnapshotRow {
                    table: table.as_str().to_string(),
                    row_id: i64::from(id),
                    fields,
                    times: times.get(&id).copied(),
                });
            }
        }
        Ok(rows)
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
        // Items as they were, for the events the accepted writes emit.
        let items_before: HashMap<Id, Item> = plan
            .iter()
            .filter(|rp| rp.row.table == SyncTable::Item && rp.exists && !rp.writes.is_empty())
            .filter_map(|rp| {
                p.item
                    .get_item_by_id(&rp.row.row_id, account)
                    .ok()
                    .flatten()
                    .map(|item| (rp.row.row_id, item))
            })
            .collect();
        let media_before =self.media_rows(plan.iter().map(|rp| (rp.row.table, rp.row.row_id)))?;
        let applied = p.change_sets.run_with(
            ChangeOptions {
                account_id: account.account_id,
                device: Some(device.to_string()),
                edited_at: Some(edited_at),
                record: true,
                client: cs.revisions.first().and_then(|r| r.client.clone()),
            },
            || -> Result<(), SyncError> {
                for rp in &plan {
                    let (table, row_id) = (rp.row.table, rp.row.row_id);
                    if !rp.exists {
                        p.change_sets.created(table, row_id)?;
                        p.revisions
                            .create_row(table, &row_id, &rp.row.scope_id, &rp.writes)?;
                        if table == SyncTable::Item {
                            self.repo.set_item_times(&row_id, edited_at / 1000, None)?;
                        }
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
                            client: rev.client.clone(),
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
        self.follow_media(media_before);
        self.emit_accepted(account, edited_at, &plan, &items_before);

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

    /// On the hub, after a pushed change set is applied: emit the events a
    /// local edit would have, for the writes that landed, so event rules fire
    /// once, on the hub, at the edit's time (Spec R18, S9; Design §6). Lost
    /// and rejected changes never get here. Comments, time blocks and other
    /// tables emit nothing yet, as no rule trigger needs them from a push.
    fn emit_accepted(
        &self,
        account: &Account,
        edited_at: i64,
        plan: &[RowPlan],
        before: &HashMap<Id, Item>,
    ) {
        let p = self.parts();
        for rp in plan
            .iter()
            .filter(|rp| rp.row.table == SyncTable::Item && (!rp.exists || !rp.writes.is_empty()))
        {
            let item_id = rp.row.row_id;
            let after = p.item.get_item_by_id(&item_id, account).ok().flatten();
            let written = |f: &str| rp.writes.iter().any(|(field, _)| field == f);
            if rp
                .writes
                .iter()
                .any(|(field, value)| field == "deleted" && value.as_ref().is_some_and(|v| !v.is_null()))
            {
                p.item.emit(ZealotEvent::ItemDeleted {
                    account_id: account.account_id,
                    edited_at,
                    item_id,
                });
                continue;
            }
            let Some(after) = after else { continue };
            if !rp.exists {
                p.item.emit(ZealotEvent::ItemCreated {
                    account_id: account.account_id,
                    edited_at,
                    item: after,
                });
                continue;
            }
            let Some(before) = before.get(&item_id) else {
                continue;
            };
            if written("title") || written("content") {
                p.item.emit(ZealotEvent::ItemUpdated {
                    account_id: account.account_id,
                    edited_at,
                    item: after.clone(),
                });
            }
            for (field, _) in &rp.writes {
                let Some(key) = field.strip_prefix("attr:") else {
                    continue;
                };
                p.item.emit(ZealotEvent::AttributeSet {
                    account_id: account.account_id,
                    edited_at,
                    item: after.clone(),
                    attribute_key: key.to_string(),
                    old_value: before.attributes.get(key).cloned(),
                    new_value: after.attributes.get(key).cloned(),
                });
            }
            if written("types") {
                let names = |item: &Item| -> HashSet<String> {
                    item.types.iter().map(|t| t.name.clone()).collect()
                };
                let (was, now) = (names(before), names(&after));
                for type_name in now.difference(&was) {
                    p.item.emit(ZealotEvent::TypeAssigned {
                        account_id: account.account_id,
                        edited_at,
                        item: after.clone(),
                        type_name: type_name.clone(),
                    });
                }
                for type_name in was.difference(&now) {
                    p.item.emit(ZealotEvent::TypeUnassigned {
                        account_id: account.account_id,
                        edited_at,
                        item: after.clone(),
                        type_name: type_name.clone(),
                    });
                }
            }
        }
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
                client: rev.client.clone(),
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
        self.sync_with(hub, true)
    }

    /// Pull every scope, pushing pending change sets first when `push`.
    fn sync_with(&self, hub: &dyn HubPort, push: bool) -> Result<SyncReport, SyncError> {
        if self.role()? != NodeRole::Replica {
            return Err(SyncError::NotReplica);
        }
        let names = self.system_names()?;
        let mut report = SyncReport::default();
        if push {
            self.push_pending(hub, &names, &mut report)?;
        }
        self.pull_all(hub, &names, &mut report)?;
        Ok(report)
    }

    /// What is waiting to push: cheap enough to ask every tick.
    pub fn pending(&self) -> Result<crate::repos::revision::PendingSummary, SyncError> {
        match &self.revisions {
            Some(revisions) => Ok(revisions.pending_summary()?),
            None => Ok(Default::default()),
        }
    }

    /// Ask the daemon's loop for a pull at once.
    pub fn request_pull(&self) {
        self.pull_requested
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether a pull was asked for since the last call.
    pub fn take_pull_request(&self) -> bool {
        self.pull_requested
            .swap(false, std::sync::atomic::Ordering::Relaxed)
    }

    /// The loop's plan, for status: next sync, backoff, a refused key.
    pub fn set_schedule(&self, next_sync_at: i64, backoff_secs: Option<u64>, auth_failed: bool) {
        let mut status = self.status.lock().expect("status lock");
        status.next_sync_at = Some(next_sync_at);
        status.backoff_secs = backoff_secs;
        status.auth_failed = auth_failed;
    }

    /// The daemon's data folder, for status.
    pub fn set_data_dir(&self, dir: &str) {
        self.status.lock().expect("status lock").data_dir = Some(dir.to_string());
    }

    /// Give this replica its hub. The server sets it at start from its
    /// replica config; [`SyncService::sync_configured`] then uses it.
    pub fn set_hub(&self, url: &str, hub: Arc<dyn HubPort>) {
        *self.hub.write().expect("hub lock") = Some((url.to_string(), hub));
        let mut status = self.status.lock().expect("status lock");
        status.configured = true;
        status.hub_url = Some(url.to_string());
        status.keys_available = Some(true);
    }

    /// This replica has a hub but can't read its keys yet (the keychain is
    /// locked at login, say). Local clients carry on; the daemon tries the
    /// keys again before each sync (Z-E17-013 R4a).
    pub fn set_hub_unavailable(&self, url: &str, reason: &str) {
        *self.hub.write().expect("hub lock") = None;
        let mut status = self.status.lock().expect("status lock");
        status.configured = true;
        status.hub_url = Some(url.to_string());
        status.last_error = Some(format!("hub keys unavailable: {reason}"));
        status.keys_available = Some(false);
    }

    pub fn status(&self) -> SyncStatus {
        let mut status = self.status.lock().expect("status lock").clone();
        if status.configured {
            status.pending = self.pending().map(|p| p.change_sets).unwrap_or(0);
        }
        status.held_users = status
            .last_report
            .as_ref()
            .map(|r| r.held_users.clone())
            .unwrap_or_default();
        status
    }

    /// Sync with the configured hub: renew the lease when it runs low, push,
    /// pull. Records the outcome in [`SyncService::status`]. One sync runs at
    /// a time; a call while one runs waits for it.
    pub fn sync_configured(&self) -> Result<SyncReport, SyncError> {
        self.sync_scheduled(true)
    }

    /// [`SyncService::sync_configured`], pushing only when `push`: the
    /// daemon's loop pulls more often than it pushes (Z-E17-013 R12).
    pub fn sync_scheduled(&self, push: bool) -> Result<SyncReport, SyncError> {
        if self.is_paused() {
            return Err(SyncError::Paused);
        }
        let hub = self
            .hub
            .read()
            .expect("hub lock")
            .as_ref()
            .map(|(_, h)| Arc::clone(h))
            .ok_or(SyncError::NoHub)?;
        let _one = self.running.lock().expect("sync lock");
        let started = now_ms();
        let first = status_is_new(&self.status);
        let had_media = self.pending_media()?;
        let result = self
            .renew_lease(hub.as_ref())
            .and_then(|_| self.sync_with(hub.as_ref(), push))
            .and_then(|report| {
                if first || had_media {
                    self.send_media(hub.as_ref())?;
                }
                if self
                    .keep_all_media
                    .load(std::sync::atomic::Ordering::Relaxed)
                    && (first || report.pulled > 0)
                {
                    self.fetch_all_media(hub.as_ref())?;
                }
                Ok(report)
            });
        let mut status = self.status.lock().expect("status lock");
        status.last_run = Some(started);
        match &result {
            Ok(report) => {
                status.last_ok = Some(started);
                status.last_error = None;
                status.last_report = Some(report.clone());
                status.hub_reachable = Some(true);
            }
            Err(err) => {
                status.last_error = Some(err.to_string());
                status.hub_reachable = Some(false);
            }
        }
        result
    }

    /// Ask the hub for another lease when this replica has under half a
    /// lease of IDs left, counting queued leases. Offline, it carries on
    /// with what it has (Spec R21).
    pub fn renew_lease(&self, hub: &dyn HubPort) -> Result<(), SyncError> {
        let counter = self.repo.id_counter()?;
        if counter.role != NodeRole::Replica {
            return Err(SyncError::NotReplica);
        }
        if counter.remaining().unwrap_or(0) + counter.queued >= LEASE_SIZE / 2 {
            return Ok(());
        }
        let lease = hub.lease()?;
        self.install_lease(&lease)
    }

    /// Set up a new replica from its hub (Design §4 bootstrap): take a
    /// lease, move this install's system types and kinds out of the hub's
    /// way, then install a snapshot of every scope the user belongs to.
    /// Needs a database that holds no scope yet.
    pub fn bootstrap(&self, hub: &dyn HubPort) -> Result<Vec<WireScope>, SyncError> {
        if !self.repo.list_scope_ids()?.is_empty() {
            return Err(SyncError::NotEmpty);
        }
        self.make_replica()?;
        let lease = hub.lease()?;
        self.install_lease(&lease)?;
        self.repo.renumber_system_rows()?;
        let scopes = hub.scopes()?;
        for scope in &scopes {
            let snapshot = hub.snapshot(scope.scope_id)?;
            self.install_snapshot(snapshot)?;
        }
        Ok(scopes)
    }

    /// Hold one scope as the hub sent it: users, rows, and the sequence to
    /// pull from. Writes record no revisions; history starts at the hub's.
    pub fn install_snapshot(&self, snapshot: ScopeSnapshot) -> Result<(), SyncError> {
        let scope = Id::try_from(snapshot.scope.scope_id)
            .map_err(|_| SyncError::NotMember(snapshot.scope.scope_id))?;
        self.repo.install_scope(&scope, &snapshot.scope.name)?;
        self.repo.install_members(&scope, &snapshot.members)?;
        self.install_rows(scope, snapshot.rows, Some(snapshot.seq))
    }

    /// Write a scope's rows as a snapshot carries them, without revisions,
    /// then derive what isn't synced. `seq` is where a replica pulls from.
    fn install_rows(
        &self,
        scope: Id,
        snapshot_rows: Vec<SnapshotRow>,
        seq: Option<i64>,
    ) -> Result<(), SyncError> {
        let p = self.parts();
        let names = self.system_names()?;
        let owner = self.scope_owner(scope)?;

        // Rows first with their own columns, then the fields that point at
        // other rows, once every row exists.
        let mut rows: Vec<(SyncTable, Id, Writes, Writes)> = Vec::new();
        let mut times = Vec::new();
        for row in snapshot_rows {
            let (Some(table), Ok(row_id)) =
                (SyncTable::from_name(&row.table), Id::try_from(row.row_id))
            else {
                continue;
            };
            let (mut own, mut links) = (Writes::new(), Writes::new());
            for (field, value) in row.fields {
                let value = value_from_wire(&field, Some(&value), &names)?;
                if is_link_field(&field) {
                    links.push((field, value));
                } else {
                    own.push((field, value));
                }
            }
            if let Some((created, updated)) = row.times {
                times.push((row_id, created, updated));
            }
            rows.push((table, row_id, own, links));
        }
        p.change_sets.run_with(
            ChangeOptions {
                account_id: owner.account_id,
                device: None,
                edited_at: Some(now_ms()),
                record: false,
                client: None,
            },
            || -> Result<(), SyncError> {
                for (table, row_id, own, _) in &rows {
                    p.revisions.create_row(*table, row_id, &scope, own)?;
                }
                for (table, row_id, _, links) in &rows {
                    if !links.is_empty() {
                        p.revisions.write_fields(*table, row_id, links)?;
                    }
                }
                if let Some(seq) = seq {
                    p.revisions.set_scope_seq(&scope, seq)?;
                }
                Ok(())
            },
        )?;
        // Headings, links and counts are derived here, not synced (Design §8).
        for (table, row_id, _, _) in &rows {
            if *table == SyncTable::Item {
                self.resync(row_id, &owner)?;
            }
        }
        for (item, created, updated) in times {
            self.repo.set_item_times(&item, created, Some(updated))?;
        }
        Ok(())
    }

    // ----- Promote and re-point (Spec R19, S4) -----

    /// On a promoted hub: take ID ranges the dead hub issued to this
    /// device, so what it made offline in them pushes. Only ranges below the
    /// new hub's own IDs are taken. Returns how many.
    pub fn claim_ids(
        &self,
        account: &Account,
        device: Option<&str>,
        ranges: &[(i64, i64)],
    ) -> Result<usize, SyncError> {
        let device = device.ok_or(SyncError::NoDevice)?;
        if self.role()? != NodeRole::Hub {
            return Err(SyncError::NotHub);
        }
        let floor = self
            .repo
            .promoted_floor()?
            .ok_or_else(|| SyncError::Join("this hub was never promoted; there is nothing to claim".into()))?;
        for &(start, end) in ranges {
            if start <= 0 || start >= end || end > floor {
                return Err(SyncError::Join(format!(
                    "IDs {start}..{end} are not below this hub's first own ID {floor}"
                )));
            }
        }
        for &(start, end) in ranges {
            self.repo.claim_lease(&account.account_id, device, start, end)?;
        }
        Ok(ranges.len())
    }

    /// On a replica whose hub was lost: move to the promoted hub `hub`
    /// (Spec R19, S4). Claims the ID ranges it holds from the dead hub,
    /// swaps its lease for one from the new hub, and queues to re-send what
    /// it pulled from the dead hub past the point the promoted copy had
    /// reached, as `account`'s edits from `device`. The next sync pushes it
    /// with whatever was pending.
    pub fn repoint(
        &self,
        hub: &dyn HubPort,
        account: &Id,
        device: &str,
    ) -> Result<RepointReport, SyncError> {
        if self.role()? != NodeRole::Replica {
            return Err(SyncError::NotReplica);
        }
        let p = self.parts();
        let held: HashSet<i64> = self.repo.list_scope_ids()?.into_iter().collect();

        // What this device pulled from the dead hub that the new hub lacks.
        let mut gap: BTreeMap<(usize, i64), (SyncTable, Id, Vec<Revision>)> = BTreeMap::new();
        for scope in hub.scopes()? {
            let (Some(promoted), true) = (scope.promoted_seq, held.contains(&scope.scope_id)) else {
                continue;
            };
            let scope_id = Id::try_from(scope.scope_id).map_err(|_| SyncError::NotMember(scope.scope_id))?;
            let mut after = promoted;
            loop {
                let page = p.revisions.list_accepted_after(&scope_id, after, PULL_PAGE)?;
                let Some(last) = page.last() else { break };
                after = last.hub_seq.unwrap_or(after + 1).max(after + 1);
                for rev in page {
                    let (Some(table), Ok(row)) = (SyncTable::from_name(&rev.table), Id::try_from(rev.row_id)) else {
                        continue;
                    };
                    let order = SNAPSHOT_ORDER.iter().position(|t| *t == table).unwrap_or(usize::MAX);
                    gap.entry((order, rev.row_id))
                        .or_insert_with(|| (table, row, Vec::new()))
                        .2
                        .push(rev);
                }
            }
        }

        // IDs: every range this device held, and rows made in the gap.
        let mut ranges: Vec<(i64, i64)> = self
            .repo
            .list_leases()?
            .iter()
            .map(|l| (l.start_id, l.end_id))
            .collect();
        for (_, row, revs) in gap.values() {
            if revs.iter().any(|r| r.field == "created") {
                let id = i64::from(*row);
                if !ranges.iter().any(|&(s, e)| s <= id && id < e) {
                    ranges.push((id, id + 1));
                }
            }
        }
        if !ranges.is_empty() {
            hub.claim(&ranges)?;
        }
        self.repo.retire_leases()?;
        let lease = hub.lease()?;
        self.install_lease(&lease)?;

        // Queue the gap as this device's edits: one change set per row.
        let mut resent = 0;
        for (table, row, revs) in gap.into_values() {
            let Some(current) = p.revisions.snapshot(table, &[row])?.remove(&row) else {
                continue;
            };
            let edited_at = revs.iter().map(|r| r.edited_at).max().unwrap_or_else(now_ms);
            let mut out = Vec::new();
            let pending = |field: &str, before: Option<Value>, after: Option<Value>| StoredRevision {
                scope_id: current.scope_id,
                table,
                row_id: row,
                field: field.to_string(),
                before,
                after,
                account_id: Some(*account),
                device: Some(device.to_string()),
                rule_id: None,
                edited_at,
                state: RevisionState::Pending,
                base_seq: None,
                hub_seq: None,
                client: None,
            };
            if let Some(created) = revs.iter().find(|r| r.field == "created") {
                out.push(pending("created", None, created.after.clone()));
                for (field, value) in &current.fields {
                    out.push(pending(field, None, Some(value.clone())));
                }
            } else {
                let mut seen = HashSet::new();
                for rev in &revs {
                    if seen.insert(rev.field.clone()) {
                        out.push(pending(
                            &rev.field,
                            rev.before.clone(),
                            current.fields.get(&rev.field).cloned(),
                        ));
                    }
                }
            }
            p.revisions.store(&out)?;
            resent += 1;
        }
        Ok(RepointReport {
            claimed: ranges.len(),
            resent_rows: resent,
            lease_start: lease.start_id,
        })
    }

    // ----- Join (Spec R19a) -----

    /// On a standalone install: each scope `person` belongs to, ready to
    /// upload to a hub as a new scope. `maps` names the hub user for a
    /// local username (Design §2); others become new hub users.
    pub fn join_requests(
        &self,
        person: &Account,
        maps: &HashMap<String, String>,
    ) -> Result<Vec<(Id, JoinRequest)>, SyncError> {
        if self.role()? != NodeRole::Hub {
            return Err(SyncError::NotHub);
        }
        let p = self.parts();
        let mut out = Vec::new();
        for m in p.scopes.list_scopes_for_account(&person.account_id)? {
            let scope = m.scope.scope_id;
            let members = self
                .wire_members(&scope)?
                .into_iter()
                .map(|w| JoinMember {
                    map_to: maps.get(&w.username).cloned(),
                    account_id: w.account_id,
                    username: w.username,
                    email: w.email,
                    given_name: w.given_name,
                    surname: w.surname,
                    kind: w.kind,
                    role: w.role,
                })
                .collect();
            out.push((
                scope,
                JoinRequest {
                    name: m.scope.name,
                    local_account_id: i64::from(person.account_id),
                    members,
                    rows: self.scope_rows(&scope)?,
                },
            ));
        }
        Ok(out)
    }

    /// On the hub: take a standalone scope as a new scope owned by
    /// `account` (Spec R19a). Every row gets a new ID from this hub's
    /// counter and what points at rows is rewritten; local users map to hub
    /// users. Nothing else on the hub changes (S6).
    pub fn join(
        &self,
        account: &Account,
        device: Option<&str>,
        req: JoinRequest,
    ) -> Result<JoinResponse, SyncError> {
        let device = device.ok_or(SyncError::NoDevice)?;
        if self.role()? != NodeRole::Hub {
            return Err(SyncError::NotHub);
        }
        let p = self.parts();
        if !req
            .members
            .iter()
            .any(|m| m.account_id == req.local_account_id)
        {
            return Err(SyncError::Join(
                "the person signing in is not a user of the scope".into(),
            ));
        }

        // Who each local user becomes, settled before anything is written.
        enum Who {
            Signer,
            Rules,
            Existing(Account),
            New,
        }
        let mut plan = Vec::new();
        for m in &req.members {
            let who = if m.account_id == req.local_account_id {
                Who::Signer
            } else if let Some(name) = &m.map_to {
                Who::Existing(
                    p.accounts
                        .get_account_by_username(name)?
                        .ok_or_else(|| SyncError::Join(format!("no user {name:?} on the hub")))?,
                )
            } else if m.kind == "rules" {
                Who::Rules
            } else if p.accounts.get_account_by_username(&m.username)?.is_some() {
                return Err(SyncError::Join(format!(
                    "{0:?} is already a user on the hub; map them with --map {0}=<hub user>",
                    m.username
                )));
            } else {
                Who::New
            };
            plan.push((m, who));
        }

        // New IDs: one block from the counter, in snapshot order.
        let mut ids = HashMap::new();
        if !req.rows.is_empty() {
            let lease =
                self.repo
                    .issue_lease(&account.account_id, device, req.rows.len() as i64)?;
            for (i, row) in req.rows.iter().enumerate() {
                ids.insert(row.row_id, lease.start_id + i as i64);
            }
        }
        let item_keys: HashSet<String> = std::iter::once("Parent".to_string())
            .chain(
                req.rows
                    .iter()
                    .filter(|r| r.table == "attribute_kind")
                    .filter_map(|r| {
                        let config = r
                            .fields
                            .get("config")
                            .map(|c| c.as_str().map_or_else(|| c.to_string(), String::from))
                            .unwrap_or_default()
                            .replace([' ', '\\'], "");
                        let item_valued = r.fields.get("base_type").and_then(Value::as_str)
                            == Some("item")
                            || config.contains("\"list_type\":\"item\"");
                        item_valued
                            .then(|| {
                                r.fields
                                    .get("key")
                                    .and_then(Value::as_str)
                                    .map(String::from)
                            })
                            .flatten()
                    }),
            )
            .collect();
        let remap = Remap::new(ids, item_keys);

        let scope = p
            .scopes
            .create_scope(&req.name, &account.account_id)?
            .scope_id;
        let mut accounts = Vec::new();
        for (m, who) in plan {
            let role = m.role.parse::<ScopeRole>().unwrap_or(ScopeRole::Editor);
            let hub_id = match who {
                Who::Signer => account.account_id,
                Who::Rules => p.accounts.rules_user(&scope)?,
                Who::Existing(a) => {
                    p.scopes.set_member(&scope, &a.account_id, role)?;
                    a.account_id
                }
                Who::New if m.kind == "agent" => {
                    let a = p.accounts.create_agent(&account.account_id, &m.username)?;
                    // Made an editor of the owner's home scope; this scope only.
                    for other in p.scopes.list_scopes_for_account(&a.account_id)? {
                        p.scopes
                            .remove_member(&other.scope.scope_id, &a.account_id)?;
                    }
                    p.scopes.set_member(&scope, &a.account_id, role)?;
                    a.account_id
                }
                Who::New => {
                    let a = p.accounts.add_account(&CreateAccountDto {
                        username: m.username.clone(),
                        password_hash: "!".into(),
                        email: m.email.clone(),
                        given_name: m.given_name.clone(),
                        surname: m.surname.clone(),
                    })?;
                    p.scopes.set_member(&scope, &a.account_id, role)?;
                    a.account_id
                }
            };
            accounts.push((m.account_id, i64::from(hub_id)));
        }

        // Rows renumbered; a row hanging off an item the scope lacks goes.
        let mut rows = Vec::new();
        let mut flagged = Vec::new();
        for row in req.rows {
            let Some(table) = SyncTable::from_name(&row.table) else {
                continue;
            };
            let Some(new_id) = remap.id(row.row_id) else {
                continue;
            };
            let mut fields = serde_json::Map::new();
            let mut orphan = false;
            for (field, value) in &row.fields {
                match remap.field(table, field, value) {
                    Some(v) => {
                        fields.insert(field.clone(), v);
                    }
                    None if field == "item_id" => orphan = true,
                    None => {}
                }
            }
            if orphan {
                continue;
            }
            if table == SyncTable::Rule
                && ["script", "trigger_config"].iter().any(|f| {
                    row.fields.get(*f).is_some_and(|v| {
                        mentions_ids(
                            &v.as_str().map_or_else(|| v.to_string(), String::from),
                            &remap.ids,
                        )
                    })
                })
            {
                flagged.push(new_id);
            }
            rows.push(SnapshotRow {
                table: row.table,
                row_id: new_id,
                fields,
                times: row.times,
            });
        }
        self.install_rows(scope, rows, None)?;
        self.flag_rules(&scope, &account.account_id, &flagged)?;
        Ok(JoinResponse {
            scope: WireScope {
                scope_id: i64::from(scope),
                name: req.name,
                role: ScopeRole::Owner.as_str().to_string(),
                promoted_seq: None,
            },
            ids: remap.ids.into_iter().collect(),
            accounts,
            flagged_rules: flagged,
        })
    }

    /// List rules in Conflicts for a person to check: their code names IDs
    /// a join renumbered. Kept as a lost revision of the script, unchanged.
    fn flag_rules(&self, scope: &Id, account_id: &Id, rules: &[i64]) -> Result<(), SyncError> {
        let p = self.parts();
        for rule in rules {
            let Ok(rule_id) = Id::try_from(*rule) else {
                continue;
            };
            let script = p
                .revisions
                .snapshot(SyncTable::Rule, &[rule_id])?
                .remove(&rule_id)
                .and_then(|r| r.fields.get("script").cloned());
            p.revisions.store(&[StoredRevision {
                scope_id: *scope,
                table: SyncTable::Rule,
                row_id: rule_id,
                field: "script".into(),
                before: script.clone(),
                after: script,
                account_id: Some(*account_id),
                device: Some("join: check the IDs in this rule".into()),
                rule_id: None,
                edited_at: now_ms(),
                state: RevisionState::Lost,
                base_seq: None,
                hub_seq: None,
                client: None,
            }])?;
        }
        Ok(())
    }

    /// On a device that just joined and was rebuilt as a replica: copy its
    /// history from the old database, renumbered as the hub renumbered the
    /// rows, by the hub users the local users became (S6). Returns how many
    /// revisions it kept.
    pub fn adopt_history(
        &self,
        old: &SyncService,
        old_scope: &Id,
        joined: &JoinResponse,
    ) -> Result<usize, SyncError> {
        let p = self.parts();
        let old_names = old.system_names()?;
        let names = self.system_names()?;
        let remap = Remap::new(
            joined.ids.iter().copied().collect(),
            HashSet::from(["Parent".to_string()]),
        );
        let users: HashMap<i64, i64> = joined.accounts.iter().copied().collect();
        let scope = Id::try_from(joined.scope.scope_id)
            .map_err(|_| SyncError::NotMember(joined.scope.scope_id))?;

        let mut rows = Vec::new();
        for table in SNAPSHOT_ORDER {
            for id in old.repo.list_scope_rows(table, old_scope)? {
                rows.push((table, id));
            }
        }
        let mut sets: BTreeMap<i64, Vec<Revision>> = BTreeMap::new();
        for chunk in rows.chunks(500) {
            for rev in old.parts().revisions.list_for_rows(chunk)? {
                sets.entry(rev.change_set_id).or_default().push(rev);
            }
        }
        let value = |table: SyncTable,
                     field: &str,
                     v: Option<&Value>|
         -> Result<Option<Value>, SyncError> {
            let Some(wire) = value_to_wire(field, v, &old_names)? else {
                return Ok(None);
            };
            let mapped = remap.field(table, field, &wire);
            Ok(value_from_wire(field, mapped.as_ref(), &names)?)
        };
        let mut kept = 0;
        for (_, revs) in sets {
            let mut batch = Vec::new();
            for rev in revs {
                let Some(table) = SyncTable::from_name(&rev.table) else {
                    continue;
                };
                let Some(row) = remap.id(rev.row_id).and_then(|r| Id::try_from(r).ok()) else {
                    continue;
                };
                let state = match rev.state.as_str() {
                    "lost" => RevisionState::Lost,
                    "rejected" => RevisionState::Rejected,
                    _ => RevisionState::Accepted,
                };
                batch.push(StoredRevision {
                    scope_id: scope,
                    table,
                    row_id: row,
                    before: value(table, &rev.field, rev.before.as_ref())?,
                    after: value(table, &rev.field, rev.after.as_ref())?,
                    field: rev.field,
                    account_id: rev
                        .account_id
                        .and_then(|a| users.get(&i64::from(a)))
                        .and_then(|a| Id::try_from(*a).ok()),
                    device: rev.device,
                    rule_id: rev.rule_id.and_then(|r| remap.id(r)),
                    edited_at: rev.edited_at,
                    state,
                    base_seq: None,
                    hub_seq: None,
                    client: rev.client,
                });
            }
            kept += p.revisions.store(&batch)?.len();
        }
        let owner = self.scope_owner(scope)?;
        self.flag_rules(&scope, &owner.account_id, &joined.flagged_rules)?;
        Ok(kept)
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
            Err(HubError::NoKey(_) | HubError::Refused(_) | HubError::Unauthorized(_)) => {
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
                client: None,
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
                if !page.members.is_empty() {
                    self.repo.install_members(&scope, &page.members)?;
                }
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
            // Rows with, when the group creates them, the time they were made.
            let mut rows: Vec<(SyncTable, Id, Option<i64>, Writes)> = Vec::new();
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
                    client: rev.client.clone(),
                });
                let idx = match rows
                    .iter()
                    .position(|(t, r, _, _)| *t == table && *r == row_id)
                {
                    Some(i) => i,
                    None => {
                        rows.push((table, row_id, None, Vec::new()));
                        rows.len() - 1
                    }
                };
                if rev.field == "created" {
                    rows[idx].2 = Some(rev.edited_at);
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
            let media_before = self.media_rows(rows.iter().map(|(t, r, _, _)| (*t, *r)))?;
            p.change_sets.run_with(
                ChangeOptions {
                    account_id: owner.account_id,
                    device: None,
                    edited_at: Some(now_ms()),
                    record: false,
                    client: None,
                },
                || -> Result<(), SyncError> {
                    let mut items = Vec::new();
                    for (table, row_id, creates, writes) in &rows {
                        let exists = p
                            .revisions
                            .snapshot(*table, &[*row_id])?
                            .contains_key(row_id);
                        if let (false, Some(made)) = (exists, creates) {
                            p.revisions.create_row(*table, row_id, &scope, writes)?;
                            if *table == SyncTable::Item {
                                self.repo.set_item_times(row_id, made / 1000, None)?;
                            }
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
            self.follow_media(media_before);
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

    // ----- Media manifest (Design §5) -----

    fn media_port(&self) -> Result<&Arc<dyn MediaPort>, SyncError> {
        self.media
            .as_ref()
            .ok_or_else(|| SyncError::Media("no media store".into()))
    }

    /// The scope a user's media belongs to: the one they own. Users who own
    /// none (agents) keep files outside the manifest.
    fn media_scope(&self, account: &Account) -> Result<Option<Id>, SyncError> {
        Ok(self
            .parts()
            .scopes
            .get_home_scope(&account.account_id)?
            .map(|s| s.scope_id))
    }

    /// Record a file just written: a new manifest row, or the existing one's
    /// new size and hash.
    pub fn media_written(
        &self,
        account: &Account,
        path: &str,
        bytes: &[u8],
    ) -> Result<(), SyncError> {
        let Some(scope) = self.media_scope(account)? else {
            return Ok(());
        };
        let p = self.parts();
        let size = bytes.len() as i64;
        let hash = sha256(bytes);
        let existing = self
            .repo
            .list_media(&scope)?
            .into_iter()
            .find(|m| m.path == path);
        p.change_sets.run(account, || -> Result<(), SyncError> {
            let mut writes: Writes = vec![
                ("size".into(), Some(Value::from(size))),
                ("hash".into(), Some(Value::from(hash.clone()))),
            ];
            match existing {
                Some(row) => {
                    if row.deleted.is_some() {
                        writes.push(("deleted".into(), None));
                    } else if row.size == size && row.hash == hash {
                        return Ok(());
                    }
                    p.change_sets.touch(SyncTable::MediaFile, &[row.media_id])?;
                    p.revisions
                        .write_fields(SyncTable::MediaFile, &row.media_id, &writes)?;
                }
                None => {
                    let id = self.repo.next_id()?;
                    p.change_sets.created(SyncTable::MediaFile, id)?;
                    writes.insert(0, ("path".into(), Some(Value::from(path))));
                    p.revisions
                        .create_row(SyncTable::MediaFile, &id, &scope, &writes)?;
                }
            }
            Ok(())
        })
    }

    /// Record a move: the file, or every file under the folder.
    pub fn media_moved(&self, account: &Account, from: &str, to: &str) -> Result<(), SyncError> {
        let Some(scope) = self.media_scope(account)? else {
            return Ok(());
        };
        let p = self.parts();
        let moved: Vec<(Id, String)> = self
            .repo
            .list_media(&scope)?
            .into_iter()
            .filter(|m| m.deleted.is_none())
            .filter_map(|m| under(&m.path, from).map(|rest| (m.media_id, format!("{to}{rest}"))))
            .collect();
        if moved.is_empty() {
            return Ok(());
        }
        p.change_sets.run(account, || -> Result<(), SyncError> {
            let ids: Vec<Id> = moved.iter().map(|(id, _)| *id).collect();
            p.change_sets.touch(SyncTable::MediaFile, &ids)?;
            for (id, path) in &moved {
                p.revisions.write_fields(
                    SyncTable::MediaFile,
                    id,
                    &[("path".into(), Some(Value::from(path.clone())))],
                )?;
            }
            Ok(())
        })
    }

    /// Record a delete: the file, or every file under the folder.
    pub fn media_removed(&self, account: &Account, path: &str) -> Result<(), SyncError> {
        let Some(scope) = self.media_scope(account)? else {
            return Ok(());
        };
        let p = self.parts();
        let gone: Vec<Id> = self
            .repo
            .list_media(&scope)?
            .into_iter()
            .filter(|m| m.deleted.is_none() && under(&m.path, path).is_some())
            .map(|m| m.media_id)
            .collect();
        if gone.is_empty() {
            return Ok(());
        }
        p.change_sets.run(account, || -> Result<(), SyncError> {
            p.change_sets.touch(SyncTable::MediaFile, &gone)?;
            for id in &gone {
                p.revisions.write_fields(
                    SyncTable::MediaFile,
                    id,
                    &[("deleted".into(), Some(Value::from(now_ms() / 1000)))],
                )?;
            }
            Ok(())
        })
    }

    /// Add every file in the owner's media folder that the manifest doesn't
    /// list yet, or lists with another size: files from before the manifest,
    /// or copied in by hand. Returns how many rows changed.
    pub fn scan_media(&self, owner: &Account) -> Result<usize, SyncError> {
        let Some(scope) = self.media_scope(owner)? else {
            return Ok(0);
        };
        let port = self.media_port()?;
        let known: HashMap<String, MediaRow> = self
            .repo
            .list_media(&scope)?
            .into_iter()
            .filter(|m| m.deleted.is_none())
            .map(|m| (m.path.clone(), m))
            .collect();
        let mut changed = 0;
        let mut folders = vec![std::path::PathBuf::new()];
        while let Some(folder) = folders.pop() {
            let stats = port
                .get(&folder, owner)
                .map_err(|e| SyncError::Media(e.to_string()))?;
            for stat in stats {
                let rel = stat.path().to_path_buf();
                if stat.is_folder() {
                    folders.push(rel);
                    continue;
                }
                let path = rel.to_string_lossy().replace('\\', "/");
                if known
                    .get(&path)
                    .is_some_and(|m| m.size == stat.size_bytes())
                {
                    continue;
                }
                let Some(file) = port
                    .download(&rel, owner)
                    .map_err(|e| SyncError::Media(e.to_string()))?
                else {
                    continue;
                };
                self.media_written(owner, &path, &file.bytes)?;
                changed += 1;
            }
        }
        Ok(changed)
    }

    /// Scan every scope's media folder into the manifest (the hub, or a
    /// standalone install, at start). Returns how many rows changed.
    pub fn scan_all_media(&self) -> Result<usize, SyncError> {
        let mut changed = 0;
        for scope in self.repo.list_scope_ids()? {
            let Ok(scope) = Id::try_from(scope) else {
                continue;
            };
            changed += self.scan_media(&self.scope_owner(scope)?)?;
        }
        Ok(changed)
    }

    fn scope_owner_media(&self, row: &MediaRow) -> Result<Account, SyncError> {
        self.scope_owner(row.scope_id)
    }

    /// On the hub: a manifest row's bytes, for a member of its scope.
    pub fn media_bytes(&self, account: &Account, media_id: i64) -> Result<Vec<u8>, SyncError> {
        let row = self.member_media(account, media_id, false)?;
        let owner = self.scope_owner_media(&row)?;
        self.media_port()?
            .download(std::path::Path::new(&row.path), &owner)
            .map_err(|e| SyncError::Media(e.to_string()))?
            .map(|f| f.bytes)
            .ok_or(SyncError::MediaMissing(row.path))
    }

    /// On the hub: keep the bytes a replica sends for a manifest row, when
    /// they match its hash. Editors and owners only.
    pub fn store_media_bytes(
        &self,
        account: &Account,
        media_id: i64,
        bytes: &[u8],
    ) -> Result<(), SyncError> {
        let row = self.member_media(account, media_id, true)?;
        if sha256(bytes) != row.hash {
            return Err(SyncError::MediaHash(row.path));
        }
        let owner = self.scope_owner_media(&row)?;
        self.write_media_file(&row.path, bytes, &owner)
    }

    /// On the hub: live manifest rows in the user's scopes with no bytes here.
    pub fn missing_media(&self, account: &Account) -> Result<Vec<i64>, SyncError> {
        let p = self.parts();
        let port = self.media_port()?;
        let mut out = Vec::new();
        for m in p.scopes.list_scopes_for_account(&account.account_id)? {
            let owner = self.scope_owner(m.scope.scope_id)?;
            for row in self.repo.list_media(&m.scope.scope_id)? {
                if row.deleted.is_some() {
                    continue;
                }
                let here = port
                    .exists(std::path::Path::new(&row.path), &owner)
                    .map_err(|e| SyncError::Media(e.to_string()))?;
                if !here {
                    out.push(i64::from(row.media_id));
                }
            }
        }
        Ok(out)
    }

    fn member_media(
        &self,
        account: &Account,
        media_id: i64,
        write: bool,
    ) -> Result<MediaRow, SyncError> {
        let id =
            Id::try_from(media_id).map_err(|_| SyncError::MediaMissing(media_id.to_string()))?;
        let row = self
            .repo
            .get_media(&id)?
            .filter(|r| r.deleted.is_none())
            .ok_or_else(|| SyncError::MediaMissing(media_id.to_string()))?;
        let role = self
            .parts()
            .scopes
            .get_role(&row.scope_id, &account.account_id)?
            .ok_or(SyncError::NotMember(i64::from(row.scope_id)))?;
        if write && role == ScopeRole::Viewer {
            return Err(SyncError::NotMember(i64::from(row.scope_id)));
        }
        Ok(row)
    }

    fn write_media_file(&self, path: &str, bytes: &[u8], owner: &Account) -> Result<(), SyncError> {
        self.media_port()?
            .upload(std::path::Path::new(path), &bytes.to_vec(), owner)
            .map_err(|e| SyncError::Media(e.to_string()))?;
        Ok(())
    }

    /// On a replica: bring a file's bytes from the hub when the manifest
    /// lists it and it isn't here. Returns whether it fetched.
    pub fn fetch_media(&self, account: &Account, path: &str) -> Result<bool, SyncError> {
        if self.is_paused() {
            return Err(SyncError::Paused);
        }
        let hub = self
            .hub
            .read()
            .expect("hub lock")
            .as_ref()
            .map(|(_, h)| Arc::clone(h))
            .ok_or(SyncError::NoHub)?;
        let Some(scope) = self.media_scope(account)? else {
            return Ok(false);
        };
        let Some(row) = self
            .repo
            .list_media(&scope)?
            .into_iter()
            .find(|m| m.path == path && m.deleted.is_none())
        else {
            return Ok(false);
        };
        self.fetch_row(hub.as_ref(), &row)?;
        Ok(true)
    }

    fn fetch_row(&self, hub: &dyn HubPort, row: &MediaRow) -> Result<(), SyncError> {
        let bytes = hub.media_get(i64::from(row.media_id))?;
        if sha256(&bytes) != row.hash {
            return Err(SyncError::MediaHash(row.path.clone()));
        }
        let owner = self.scope_owner(row.scope_id)?;
        self.write_media_file(&row.path, &bytes, &owner)
    }

    /// On a replica: every live file the manifest lists that isn't here
    /// with the right size ("keep all media"). Returns how many it fetched.
    pub fn fetch_all_media(&self, hub: &dyn HubPort) -> Result<usize, SyncError> {
        let port = self.media_port()?;
        let mut fetched = 0;
        for scope in self.repo.list_scope_ids()? {
            let Ok(scope) = Id::try_from(scope) else {
                continue;
            };
            let owner = self.scope_owner(scope)?;
            for row in self.repo.list_media(&scope)? {
                if row.deleted.is_some() {
                    continue;
                }
                let have = port
                    .get(std::path::Path::new(&row.path), &owner)
                    .ok()
                    .and_then(|s| s.into_iter().next())
                    .is_some_and(|s| !s.is_folder() && s.size_bytes() == row.size);
                if !have {
                    self.fetch_row(hub, &row)?;
                    fetched += 1;
                }
            }
        }
        Ok(fetched)
    }

    /// Manifest rows among these rows as they are now (`None`: not here yet).
    fn media_rows(
        &self,
        rows: impl Iterator<Item = (SyncTable, Id)>,
    ) -> Result<Vec<(Id, Option<MediaRow>)>, SyncError> {
        let mut out = Vec::new();
        for (table, id) in rows {
            if table == SyncTable::MediaFile {
                out.push((id, self.repo.get_media(&id)?));
            }
        }
        Ok(out)
    }

    /// Make the files follow manifest changes that arrived by sync: a moved
    /// file moves, a deleted one goes, and bytes whose hash changed go too,
    /// to be fetched (or sent) again. Best effort: a file that isn't here
    /// needs nothing.
    fn follow_media(&self, before: Vec<(Id, Option<MediaRow>)>) {
        let Some(port) = self.media.as_ref() else {
            return;
        };
        for (id, old) in before {
            let Ok(Some(new)) = self.repo.get_media(&id) else {
                continue;
            };
            let Some(old) = old else { continue };
            let Ok(owner) = self.scope_owner(new.scope_id) else {
                continue;
            };
            let (from, to) = (
                std::path::Path::new(&old.path),
                std::path::Path::new(&new.path),
            );
            let here = |p: &std::path::Path| port.exists(p, &owner).unwrap_or(false);
            if new.deleted.is_some() && old.deleted.is_none() {
                if here(from) {
                    let _ = port.delete(from, &owner);
                }
                continue;
            }
            if old.path != new.path && here(from) && !here(to) {
                if let Some(parent) = to.parent().filter(|p| !p.as_os_str().is_empty()) {
                    let _ = port.make_folder(parent, &owner);
                }
                let _ = port.rename(from, to, &owner);
            }
            if old.hash != new.hash && here(to) {
                let _ = port.delete(to, &owner);
            }
        }
    }

    /// Whether any manifest change waits to be pushed.
    fn pending_media(&self) -> Result<bool, SyncError> {
        Ok(self
            .parts()
            .revisions
            .list_pending()?
            .iter()
            .any(|r| r.table == SyncTable::MediaFile.as_str()))
    }

    /// On a replica: give the hub the bytes it lacks that this replica has,
    /// matching the manifest. Returns how many it sent.
    pub fn send_media(&self, hub: &dyn HubPort) -> Result<usize, SyncError> {
        if self.media.is_none() {
            return Ok(0);
        }
        let port = self.media_port()?;
        let mut sent = 0;
        for media_id in hub.media_missing()? {
            let Some(row) = Id::try_from(media_id)
                .ok()
                .map(|id| self.repo.get_media(&id))
                .transpose()?
                .flatten()
            else {
                continue;
            };
            let owner = self.scope_owner(row.scope_id)?;
            let Some(file) = port
                .download(std::path::Path::new(&row.path), &owner)
                .map_err(|e| SyncError::Media(e.to_string()))?
            else {
                continue;
            };
            if sha256(&file.bytes) != row.hash {
                continue; // changed here since; the next push carries it
            }
            hub.media_put(media_id, &file.bytes)?;
            sent += 1;
        }
        Ok(sent)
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

/// What re-pointing to a promoted hub did.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RepointReport {
    /// ID ranges from the dead hub claimed on the new one.
    pub claimed: usize,
    /// Rows pulled from the dead hub past the promoted copy, queued to send.
    pub resent_rows: usize,
    /// Where the new hub's lease starts.
    pub lease_start: i64,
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

fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

/// The rest of `path` when it is `prefix` or lies under the folder `prefix`.
fn under<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let prefix = prefix.trim_end_matches('/');
    if path == prefix {
        Some("")
    } else {
        path.strip_prefix(prefix)
            .filter(|rest| rest.starts_with('/'))
    }
}

/// Whether no sync has run yet since the server started.
fn status_is_new(status: &Mutex<SyncStatus>) -> bool {
    status.lock().expect("status lock").last_run.is_none()
}

#[cfg(test)]
mod media_tests {
    use super::under;

    #[test]
    fn under_matches_the_file_and_the_folder() {
        assert_eq!(under("a/b.png", "a/b.png"), Some(""));
        assert_eq!(under("a/b.png", "a"), Some("/b.png"));
        assert_eq!(under("a/b.png", "a/"), Some("/b.png"));
        assert_eq!(under("ab/c.png", "a"), None);
    }
}
