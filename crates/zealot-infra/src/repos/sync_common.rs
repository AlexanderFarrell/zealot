//! What the SQLite and Postgres sync repos share.

use zealot_app::repos::{
    common::RepoError,
    sync::{IdLease, LeaseState},
};

use crate::repos::revision_common::to_id;

/// The highest ID in any synced table.
pub const MAX_SYNCED_ID_SQL: &str = "SELECT MAX(m) FROM (
    SELECT COALESCE(MAX(item_id), 0) AS m FROM item
    UNION ALL SELECT COALESCE(MAX(comment_id), 0) FROM comment
    UNION ALL SELECT COALESCE(MAX(block_id), 0) FROM time_block
    UNION ALL SELECT COALESCE(MAX(statistic_entry_id), 0) FROM statistic_entry
    UNION ALL SELECT COALESCE(MAX(repeat_id), 0) FROM repeat_entry
    UNION ALL SELECT COALESCE(MAX(type_id), 0) FROM item_type
    UNION ALL SELECT COALESCE(MAX(kind_id), 0) FROM attribute_kind
    UNION ALL SELECT COALESCE(MAX(rule_id), 0) FROM rule
    UNION ALL SELECT COALESCE(MAX(media_id), 0) FROM media_file) AS ids";

pub fn block<T>(
    f: impl std::future::Future<Output = Result<T, RepoError>>,
) -> Result<T, RepoError> {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(f))
}

pub fn refuse_on_replica() -> RepoError {
    RepoError::DatabaseError {
        err: "only the hub issues ID leases".into(),
    }
}

pub type LeaseRow = (i64, i64, i64, Option<i64>, Option<String>, String, i64);

pub fn to_lease(row: LeaseRow) -> Result<IdLease, RepoError> {
    Ok(IdLease {
        lease_id: row.0,
        start_id: row.1,
        end_id: row.2,
        account_id: row.3.map(to_id).transpose()?,
        device: row.4,
        state: LeaseState::parse(&row.5)?,
        issued_at: row.6,
    })
}

/// A manifest row as both engines read it.
pub fn to_media(
    row: (i64, i64, String, i64, String, Option<i64>),
) -> Result<zealot_app::repos::sync::MediaRow, RepoError> {
    let id = |raw: i64| {
        zealot_domain::common::id::Id::try_from(raw).map_err(|_| RepoError::DatabaseError {
            err: format!("bad id {raw}"),
        })
    };
    Ok(zealot_app::repos::sync::MediaRow {
        media_id: id(row.0)?,
        scope_id: id(row.1)?,
        path: row.2,
        size: row.3,
        hash: row.4,
        deleted: row.5,
    })
}
