//! The ID counter and ID leases (Sync v2, Design §1).
//!
//! Every synced table takes its IDs from one counter, so an ID names the same
//! row on every copy. The hub's counter is unbounded and hands out leases;
//! a replica's counter runs inside the lease it holds. The database enforces
//! this on every insert (migration 0031); this repo reads and moves the
//! counter.

use std::fmt::Debug;

use crate::{repos::revision::SyncTable, sync::WireMember};
use zealot_domain::common::id::Id;

use crate::repos::common::RepoError;

/// IDs in one lease: months of use for one device.
pub const LEASE_SIZE: i64 = 10_000;

/// How far a promoted replica's counter jumps past the highest ID it holds,
/// to clear the leases the lost hub gave out that it never heard of.
pub const PROMOTION_JUMP: i64 = 10_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeRole {
    /// Owns the counter and issues leases. A standalone install is a hub.
    Hub,
    /// Takes IDs from leases the hub issued.
    Replica,
}

impl NodeRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            NodeRole::Hub => "hub",
            NodeRole::Replica => "replica",
        }
    }

    pub fn parse(text: &str) -> Result<Self, RepoError> {
        match text {
            "hub" => Ok(NodeRole::Hub),
            "replica" => Ok(NodeRole::Replica),
            other => Err(RepoError::DatabaseError {
                err: format!("unknown id_counter role {other:?}"),
            }),
        }
    }
}

/// Where this database's next ID comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdCounter {
    pub role: NodeRole,
    /// The next ID an insert takes.
    pub next_id: i64,
    /// The end of the active lease (exclusive); `None` on the hub.
    pub end_id: Option<i64>,
    /// IDs waiting in queued leases (replica only).
    pub queued: i64,
}

impl IdCounter {
    /// IDs left before inserts stop; `None` on the hub, which never runs out.
    pub fn remaining(&self) -> Option<i64> {
        self.end_id
            .map(|end| (end - self.next_id).max(0) + self.queued)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseState {
    /// On the hub: given to a device.
    Issued,
    /// On a replica: received, waiting for the active lease to run out.
    Queued,
    /// On a replica: the lease inserts take IDs from now.
    Active,
    /// On a replica: run out, or left behind by a promotion.
    Used,
}

impl LeaseState {
    pub fn as_str(&self) -> &'static str {
        match self {
            LeaseState::Issued => "issued",
            LeaseState::Queued => "queued",
            LeaseState::Active => "active",
            LeaseState::Used => "used",
        }
    }

    pub fn parse(text: &str) -> Result<Self, RepoError> {
        match text {
            "issued" => Ok(LeaseState::Issued),
            "queued" => Ok(LeaseState::Queued),
            "active" => Ok(LeaseState::Active),
            "used" => Ok(LeaseState::Used),
            other => Err(RepoError::DatabaseError {
                err: format!("unknown id_lease state {other:?}"),
            }),
        }
    }
}

/// A block of IDs, from `start_id` up to, not including, `end_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdLease {
    pub lease_id: i64,
    pub start_id: i64,
    pub end_id: i64,
    /// On the hub, the user and device it went to.
    pub account_id: Option<Id>,
    pub device: Option<String>,
    pub state: LeaseState,
    /// Seconds since the Unix epoch.
    pub issued_at: i64,
}

/// A system type or kind: same name on every install, maybe not the same ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemRow {
    pub id: i64,
    pub name: String,
}

/// One file in the media manifest (Design §5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaRow {
    pub media_id: Id,
    pub scope_id: Id,
    /// Relative to the scope owner's media folder.
    pub path: String,
    pub size: i64,
    /// SHA-256, lower-case hex.
    pub hash: String,
    /// Unix seconds when deleted; `None` while live.
    pub deleted: Option<i64>,
}

pub trait SyncRepo: Debug + Send + Sync {
    fn id_counter(&self) -> Result<IdCounter, RepoError>;

    /// On the hub: take `size` IDs off the counter for this user's device.
    /// Concurrent calls never overlap. A replica can't issue leases.
    fn issue_lease(&self, account_id: &Id, device: &str, size: i64) -> Result<IdLease, RepoError>;

    /// On a replica: keep a lease the hub issued. It becomes active at once
    /// when the replica has no IDs left, otherwise when the active one runs
    /// out.
    fn install_lease(&self, start_id: i64, end_id: i64) -> Result<(), RepoError>;

    /// Make this database a replica with no IDs of its own until its first
    /// lease arrives. Used when a device bootstraps from a hub.
    fn make_replica(&self) -> Result<(), RepoError>;

    /// Make this database the hub: the counter starts `jump` past the highest
    /// ID in any synced table, and the leases it held are used. Returns the
    /// new counter.
    fn promote(&self, jump: i64) -> Result<i64, RepoError>;

    /// Every lease, oldest first.
    fn list_leases(&self) -> Result<Vec<IdLease>, RepoError>;

    /// On a promoted hub: its first own ID. The dead hub issued every ID
    /// below it. `None` on a hub that was never promoted.
    fn promoted_floor(&self) -> Result<Option<i64>, RepoError>;

    /// On a promoted hub: the scope's sequence when the copy was promoted.
    fn scope_promoted_seq(&self, scope_id: &Id) -> Result<Option<i64>, RepoError>;

    /// On a promoted hub: record a range the dead hub issued, as issued to
    /// this user's device, so its creations in that range push.
    fn claim_lease(&self, account_id: &Id, device: &str, start_id: i64, end_id: i64)
    -> Result<(), RepoError>;

    /// On a replica re-pointing to a new hub: its leases are used and it
    /// has no IDs until the new hub's first lease.
    fn retire_leases(&self) -> Result<(), RepoError>;

    /// The system item types (no scope), by ID and name.
    fn system_types(&self) -> Result<Vec<SystemRow>, RepoError>;

    /// The system attribute kinds (no scope), by ID and key.
    fn system_kinds(&self) -> Result<Vec<SystemRow>, RepoError>;

    /// Every scope this database holds: what a replica pulls.
    fn list_scope_ids(&self) -> Result<Vec<i64>, RepoError>;

    /// IDs of the scope's rows in one synced table, deleted ones included:
    /// what a snapshot carries.
    fn list_scope_rows(&self, table: SyncTable, scope_id: &Id) -> Result<Vec<Id>, RepoError>;

    /// On a replica: hold this scope, under the hub's ID and name.
    fn install_scope(&self, scope_id: &Id, name: &str) -> Result<(), RepoError>;

    /// On a replica: make the scope's users and roles the hub's. Users are
    /// created with the hub's IDs and no password; members the hub no longer
    /// lists leave the scope.
    fn install_members(&self, scope_id: &Id, members: &[WireMember]) -> Result<(), RepoError>;

    /// On a new replica, before its first snapshot: move this install's
    /// system types and kinds to IDs from its lease, so the hub's
    /// scope-owned types and kinds keep theirs. Needs a database with no
    /// items.
    fn renumber_system_rows(&self) -> Result<(), RepoError>;

    /// Items' created and updated times, in Unix seconds.
    fn item_times(&self, item_ids: &[Id]) -> Result<Vec<(Id, i64, i64)>, RepoError>;

    /// Set an item's created time, and its updated time when given, in Unix
    /// seconds: a row made by sync keeps the time it was made, not the time
    /// it arrived.
    fn set_item_times(&self, item_id: &Id, created: i64, updated: Option<i64>)
    -> Result<(), RepoError>;

    /// The next ID from the counter, for a row made outside a repo's own
    /// insert. The insert moves the counter past it.
    fn next_id(&self) -> Result<Id, RepoError>;

    /// Manifest rows of a scope, deleted ones included, by path.
    fn list_media(&self, scope_id: &Id) -> Result<Vec<MediaRow>, RepoError>;

    fn get_media(&self, media_id: &Id) -> Result<Option<MediaRow>, RepoError>;
}
