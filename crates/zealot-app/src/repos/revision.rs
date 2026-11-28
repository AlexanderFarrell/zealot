//! Revisions: one row per field changed by a change set (Design §3).

use std::{collections::BTreeMap, fmt, fmt::Debug};

use serde_json::Value;
use zealot_domain::common::id::Id;

use crate::repos::common::RepoError;

/// A synced table: its rows have their own ID and travel as rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SyncTable {
    Item,
    Comment,
    TimeBlock,
    StatisticEntry,
    RepeatEntry,
    ItemType,
    AttributeKind,
    Rule,
    /// The media manifest (Design §5): a file's path, size and hash.
    MediaFile,
}

impl SyncTable {
    pub const ALL: [SyncTable; 9] = [
        SyncTable::Item,
        SyncTable::Comment,
        SyncTable::TimeBlock,
        SyncTable::StatisticEntry,
        SyncTable::RepeatEntry,
        SyncTable::ItemType,
        SyncTable::AttributeKind,
        SyncTable::Rule,
        SyncTable::MediaFile,
    ];

    /// The SQL table name, also stored in `revision.tbl`.
    pub fn as_str(&self) -> &'static str {
        match self {
            SyncTable::Item => "item",
            SyncTable::Comment => "comment",
            SyncTable::TimeBlock => "time_block",
            SyncTable::StatisticEntry => "statistic_entry",
            SyncTable::RepeatEntry => "repeat_entry",
            SyncTable::ItemType => "item_type",
            SyncTable::AttributeKind => "attribute_kind",
            SyncTable::Rule => "rule",
            SyncTable::MediaFile => "media_file",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        SyncTable::ALL.into_iter().find(|t| t.as_str() == name)
    }
}

impl fmt::Display for SyncTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A row's synced fields, by field name. Empty fields are absent.
pub type Fields = BTreeMap<String, Value>;

/// One row as the change set sees it: its scope and its fields.
#[derive(Debug, Clone, PartialEq)]
pub struct RowSnapshot {
    pub scope_id: Id,
    pub fields: Fields,
}

/// Who made a change set, from where, as which rule, and when.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangeMeta {
    pub account_id: Id,
    pub device: Option<String>,
    pub rule_id: Option<Id>,
    /// The client that made the change (`cli`, `mcp: claude-code`...), from
    /// the request's `X-Zealot-Client` header (Z-E17-013 R8).
    pub client: Option<String>,
    /// Milliseconds since the Unix epoch.
    pub edited_at: i64,
    /// Whether these revisions may fold into the user's open editing
    /// session (R8). Sync applies changes as steps of their own.
    pub fold: bool,
}

/// A field change waiting to be stored.
#[derive(Debug, Clone, PartialEq)]
pub struct RevisionDraft {
    pub table: SyncTable,
    pub row_id: Id,
    pub scope_id: Id,
    pub field: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
}

/// A stored revision.
#[derive(Debug, Clone, PartialEq)]
pub struct Revision {
    pub revision_id: i64,
    pub change_set_id: i64,
    pub scope_id: Id,
    pub table: String,
    pub row_id: i64,
    pub field: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub account_id: Option<Id>,
    pub device: Option<String>,
    pub rule_id: Option<i64>,
    pub edited_at: i64,
    pub state: String,
    pub session_open: bool,
    /// The hub sequence of the scope when the edit was made.
    pub base_seq: Option<i64>,
    /// The hub's number for this revision once accepted; on the hub, set as
    /// soon as it's recorded.
    pub hub_seq: Option<i64>,
    /// The client that made it (Z-E17-013 R8).
    pub client: Option<String>,
}

/// A revision stored as given rather than diffed from a change set: one a
/// replica pulled, or one the hub keeps as lost or rejected.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredRevision {
    pub scope_id: Id,
    pub table: SyncTable,
    pub row_id: Id,
    pub field: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
    /// Stored empty when this database has no such user.
    pub account_id: Option<Id>,
    pub device: Option<String>,
    pub rule_id: Option<i64>,
    pub edited_at: i64,
    pub state: RevisionState,
    pub base_seq: Option<i64>,
    pub hub_seq: Option<i64>,
    pub client: Option<String>,
}

/// Where a revision stands in sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevisionState {
    /// Made on a replica, not yet accepted by the hub.
    Pending,
    /// On the hub's record (on the hub, numbered in the scope's sequence).
    Accepted,
    /// The hub refused its change set (role or schema). Kept, never applied.
    Rejected,
    /// Lost a conflict to a later edit of the same field. Kept in history.
    Lost,
}

impl RevisionState {
    pub fn as_str(&self) -> &'static str {
        match self {
            RevisionState::Pending => "pending",
            RevisionState::Accepted => "accepted",
            RevisionState::Rejected => "rejected",
            RevisionState::Lost => "lost",
        }
    }
}

/// Fields never folded into an open revision: a create or a delete is its
/// own step in history.
pub const LIFECYCLE_FIELDS: [&str; 2] = ["created", "deleted"];

/// What a replica has waiting to push.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PendingSummary {
    pub change_sets: i64,
    /// The latest pending save, epoch milliseconds.
    pub last_edit: Option<i64>,
}

pub trait RevisionRepo: Debug + Send + Sync {
    /// Open the change set's transaction on this thread, or join the open one.
    fn begin(&self) -> Result<(), RepoError>;
    /// Leave the change set; the outermost end commits or rolls back. Returns
    /// whether it committed.
    fn end(&self, commit: bool) -> Result<bool, RepoError>;

    /// Current synced fields of these rows, deleted rows included. Rows with
    /// no scope (system types and kinds) are left out: they don't sync.
    fn snapshot(
        &self,
        table: SyncTable,
        row_ids: &[Id],
    ) -> Result<std::collections::HashMap<Id, RowSnapshot>, RepoError>;

    /// Store the drafts as one change set. On the hub they are accepted at
    /// once and numbered in their scope's sequence; on a replica they wait,
    /// pending, to be pushed. Each records the scope's sequence as its base.
    /// A draft folds into the field's
    /// newest revision when that revision is still open, not yet sent (on the
    /// hub: accepted; it takes a new number, so replicas pull it again), by
    /// the same user, device and rule, and was saved less than
    /// `session_idle_ms` ago.
    /// Then the user's other open revisions close: those on rows this change
    /// set didn't touch, and those idle for `session_idle_ms` or more.
    fn record(
        &self,
        meta: &ChangeMeta,
        drafts: &[RevisionDraft],
        session_idle_ms: i64,
    ) -> Result<(), RepoError>;

    /// Close the user's open revisions, all of them or one row's. Returns how
    /// many closed.
    fn close_sessions(
        &self,
        account_id: &Id,
        row: Option<(SyncTable, Id)>,
    ) -> Result<u64, RepoError>;

    /// A row's revisions, oldest first.
    fn list_for_row(&self, table: SyncTable, row_id: &Id) -> Result<Vec<Revision>, RepoError>;

    /// One revision by ID.
    fn get(&self, revision_id: i64) -> Result<Option<Revision>, RepoError>;

    /// Revisions of an item and of the rows that hang off it (comments, time
    /// blocks, statistic and repeat entries), newest first.
    fn list_for_item(&self, item_id: &Id, limit: i64) -> Result<Vec<Revision>, RepoError>;

    /// Revisions by this user at or after `since_ms` in these scopes, oldest
    /// first.
    fn list_by_account(
        &self,
        account_id: &Id,
        since_ms: i64,
        scope_ids: &[Id],
    ) -> Result<Vec<Revision>, RepoError>;

    /// Every revision of these rows, oldest first: what rollback needs to see
    /// whether someone else changed a field later.
    fn list_for_rows(&self, rows: &[(SyncTable, Id)]) -> Result<Vec<Revision>, RepoError>;

    /// Accepted revisions in the scope numbered after `after_seq`, in hub
    /// order, at most `limit`: what a replica pulls.
    fn list_accepted_after(
        &self,
        scope_id: &Id,
        after_seq: i64,
        limit: i64,
    ) -> Result<Vec<Revision>, RepoError>;

    /// Store revisions as given, as one new local change set, never open for
    /// folding. Returns their IDs in order.
    fn store(&self, revisions: &[StoredRevision]) -> Result<Vec<i64>, RepoError>;

    /// Settle a revision this replica pushed: its new state, and its hub
    /// number when the hub took its value as it was.
    fn settle(
        &self,
        revision_id: i64,
        state: RevisionState,
        hub_seq: Option<i64>,
    ) -> Result<(), RepoError>;

    /// Mark revisions lost: an accepted edit that a later one overwrote.
    fn mark_lost(&self, revision_ids: &[i64]) -> Result<(), RepoError>;

    /// Pending revisions, oldest change set first: what a replica pushes.
    fn list_pending(&self) -> Result<Vec<Revision>, RepoError>;

    /// How much is waiting to push: the number of pending change sets and
    /// the latest pending save (epoch ms). Cheap; the daemon asks often.
    fn pending_summary(&self) -> Result<PendingSummary, RepoError> {
        let pending = self.list_pending()?;
        let mut sets: Vec<i64> = pending.iter().map(|r| r.change_set_id).collect();
        sets.dedup();
        Ok(PendingSummary {
            change_sets: sets.len() as i64,
            last_edit: pending.iter().map(|r| r.edited_at).max(),
        })
    }

    /// Lost and rejected revisions in these scopes, newest first: the
    /// Conflicts view.
    fn list_conflicts(&self, scope_ids: &[Id], limit: i64) -> Result<Vec<Revision>, RepoError>;

    /// Whether a revision with this hub number is already stored here.
    fn has_hub_seq(&self, scope_id: &Id, hub_seq: i64) -> Result<bool, RepoError>;

    /// The scope's sequence: on the hub, the last number given; on a
    /// replica, the last number pulled.
    fn scope_seq(&self, scope_id: &Id) -> Result<i64, RepoError>;

    /// On a replica: record how far it has pulled.
    fn set_scope_seq(&self, scope_id: &Id, seq: i64) -> Result<(), RepoError>;

    /// Insert a row with this ID in this scope and write its fields, as
    /// [`RevisionRepo::write_fields`] would. Ownership columns the row needs
    /// go to the scope's owner. Runs inside the caller's change set.
    fn create_row(
        &self,
        table: SyncTable,
        row_id: &Id,
        scope_id: &Id,
        fields: &[(String, Option<Value>)],
    ) -> Result<(), RepoError>;

    /// Write fields back onto a row exactly as revisions store them: a column,
    /// `types`, `kinds`, `attr:<key>` or `deleted`. `None` empties the field.
    /// `created` is not writable and is ignored. Runs inside the caller's
    /// change set, which records the revisions.
    fn write_fields(
        &self,
        table: SyncTable,
        row_id: &Id,
        fields: &[(String, Option<Value>)],
    ) -> Result<(), RepoError>;
}
