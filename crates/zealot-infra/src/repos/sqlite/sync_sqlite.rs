use zealot_app::repos::{
    common::RepoError,
    sync::{IdCounter, IdLease, NodeRole, SyncRepo, SystemRow},
};
use zealot_domain::common::id::Id;

use crate::{
    db::SqliteDb,
    repos::sync_common::{MAX_SYNCED_ID_SQL, block, refuse_on_replica, to_lease},
};

#[derive(Debug)]
pub struct SyncSqliteRepo {
    pool: SqliteDb,
}

impl SyncSqliteRepo {
    pub fn new(pool: impl Into<SqliteDb>) -> Self {
        Self { pool: pool.into() }
    }
}

const LEASE_COLUMNS: &str = "lease_id, start_id, end_id, account_id, device, state, issued_at";

impl SyncRepo for SyncSqliteRepo {
    fn id_counter(&self) -> Result<IdCounter, RepoError> {
        block(async {
            let (role, next_id, end_id, queued): (String, i64, Option<i64>, i64) = sqlx::query_as(
                "SELECT role, next_id, end_id,
                        (SELECT COALESCE(SUM(end_id - start_id), 0) FROM id_lease WHERE state = 'queued')
                 FROM id_counter WHERE id = 1",
            )
            .fetch_one(&self.pool)
            .await?;
            Ok(IdCounter {
                role: NodeRole::parse(&role)?,
                next_id,
                end_id,
                queued,
            })
        })
    }

    fn issue_lease(&self, account_id: &Id, device: &str, size: i64) -> Result<IdLease, RepoError> {
        if size <= 0 {
            return Err(RepoError::DatabaseError {
                err: format!("lease size must be positive, got {size}"),
            });
        }
        let account_id = i64::from(*account_id);
        block(async {
            let mut tx = self.pool.begin().await?;
            // One statement takes the block, so concurrent leases can't overlap.
            let start: Option<i64> = sqlx::query_scalar(
                "UPDATE id_counter SET next_id = next_id + ?1
                 WHERE id = 1 AND role = 'hub' RETURNING next_id - ?1",
            )
            .bind(size)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(start) = start else {
                return Err(refuse_on_replica());
            };
            let row = sqlx::query_as(&format!(
                "INSERT INTO id_lease (start_id, end_id, account_id, device, state)
                 VALUES (?, ?, ?, ?, 'issued') RETURNING {LEASE_COLUMNS}"
            ))
            .bind(start)
            .bind(start + size)
            .bind(account_id)
            .bind(device)
            .fetch_one(&mut *tx)
            .await?;
            tx.commit().await?;
            to_lease(row)
        })
    }

    fn install_lease(&self, start_id: i64, end_id: i64) -> Result<(), RepoError> {
        block(async {
            let mut tx = self.pool.begin().await?;
            sqlx::query("INSERT INTO id_lease (start_id, end_id, state) VALUES (?, ?, 'queued')")
                .bind(start_id)
                .bind(end_id)
                .execute(&mut *tx)
                .await?;
            // With no IDs left, move to it now; the counter's trigger does
            // the move (migration 0031) when next_id is written.
            sqlx::query(
                "UPDATE id_counter SET next_id = next_id
                 WHERE id = 1 AND role = 'replica' AND next_id >= end_id",
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok(())
        })
    }

    fn make_replica(&self) -> Result<(), RepoError> {
        block(async {
            sqlx::query(
                "UPDATE id_counter SET role = 'replica', next_id = 0, end_id = 0 WHERE id = 1",
            )
            .execute(&self.pool)
            .await?;
            Ok(())
        })
    }

    fn promote(&self, jump: i64) -> Result<i64, RepoError> {
        block(async {
            let mut tx = self.pool.begin().await?;
            let next: i64 = sqlx::query_scalar(&format!(
                "UPDATE id_counter SET role = 'hub', end_id = NULL,
                     next_id = MAX(next_id, ({MAX_SYNCED_ID_SQL}) + 1) + ?
                 WHERE id = 1 RETURNING next_id"
            ))
            .bind(jump)
            .fetch_one(&mut *tx)
            .await?;
            sqlx::query("UPDATE id_lease SET state = 'used' WHERE state IN ('queued', 'active')")
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            Ok(next)
        })
    }

    fn list_leases(&self) -> Result<Vec<IdLease>, RepoError> {
        block(async {
            let rows = sqlx::query_as(&format!(
                "SELECT {LEASE_COLUMNS} FROM id_lease ORDER BY lease_id"
            ))
            .fetch_all(&self.pool)
            .await?;
            rows.into_iter().map(to_lease).collect()
        })
    }

    fn system_types(&self) -> Result<Vec<SystemRow>, RepoError> {
        block(async {
            let rows: Vec<(i64, String)> = sqlx::query_as(
                "SELECT type_id, name FROM item_type WHERE scope_id IS NULL ORDER BY type_id",
            )
            .fetch_all(&self.pool)
            .await?;
            Ok(rows
                .into_iter()
                .map(|(id, name)| SystemRow { id, name })
                .collect())
        })
    }

    fn system_kinds(&self) -> Result<Vec<SystemRow>, RepoError> {
        block(async {
            let rows: Vec<(i64, String)> = sqlx::query_as(
                "SELECT kind_id, key FROM attribute_kind WHERE scope_id IS NULL ORDER BY kind_id",
            )
            .fetch_all(&self.pool)
            .await?;
            Ok(rows
                .into_iter()
                .map(|(id, name)| SystemRow { id, name })
                .collect())
        })
    }

    fn list_scope_ids(&self) -> Result<Vec<i64>, RepoError> {
        block(async {
            Ok(sqlx::query_scalar("SELECT scope_id FROM scope ORDER BY scope_id")
                .fetch_all(&self.pool)
                .await?)
        })
    }
}
