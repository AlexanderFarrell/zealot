use zealot_app::{
    repos::{
        common::RepoError,
        revision::SyncTable,
        sync::{IdCounter, IdLease, MediaRow, NodeRole, SyncRepo, SystemRow},
    },
    sync::WireMember,
};
use zealot_domain::common::id::Id;

use crate::{
    db::PgDb,
    repos::{
        revision_common::{primary_key, scope_expr},
        sync_common::{MAX_SYNCED_ID_SQL, block, refuse_on_replica, to_lease, to_media},
    },
};

/// A replica is the local daemon, which runs on SQLite (Design §2).
fn sqlite_only() -> RepoError {
    RepoError::DatabaseError {
        err: "a replica runs on SQLite; Postgres serves only as a hub".into(),
    }
}

#[derive(Debug)]
pub struct SyncPostgresRepo {
    pool: PgDb,
}

impl SyncPostgresRepo {
    pub fn new(pool: impl Into<PgDb>) -> Self {
        Self { pool: pool.into() }
    }
}

const LEASE_COLUMNS: &str = "lease_id, start_id, end_id, account_id, device, state, issued_at";

impl SyncRepo for SyncPostgresRepo {
    fn id_counter(&self) -> Result<IdCounter, RepoError> {
        block(async {
            let (role, next_id, end_id, queued): (String, i64, Option<i64>, i64) = sqlx::query_as(
                "SELECT role, next_id, end_id,
                        (SELECT COALESCE(SUM(end_id - start_id), 0)::bigint FROM id_lease WHERE state = 'queued')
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
                "UPDATE id_counter SET next_id = next_id + $1
                 WHERE id = 1 AND role = 'hub' RETURNING next_id - $1",
            )
            .bind(size)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(start) = start else {
                return Err(refuse_on_replica());
            };
            let row = sqlx::query_as(&format!(
                "INSERT INTO id_lease (start_id, end_id, account_id, device, state)
                 VALUES ($1, $2, $3, $4, 'issued') RETURNING {LEASE_COLUMNS}"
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
            sqlx::query("INSERT INTO id_lease (start_id, end_id, state) VALUES ($1, $2, 'queued')")
                .bind(start_id)
                .bind(end_id)
                .execute(&mut *tx)
                .await?;
            // zealot_next_id() moves to a queued lease when the active one is
            // used up, so nothing more to do here.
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
                     next_id = GREATEST(next_id, ({MAX_SYNCED_ID_SQL}) + 1) + $1
                 WHERE id = 1 RETURNING next_id"
            ))
            .bind(jump)
            .fetch_one(&mut *tx)
            .await?;
            sqlx::query("UPDATE id_lease SET state = 'used' WHERE state IN ('queued', 'active')")
                .execute(&mut *tx)
                .await?;
            // Devices may claim what the dead hub issued below this (R19).
            sqlx::query("UPDATE id_counter SET promoted_floor = next_id WHERE id = 1")
                .execute(&mut *tx)
                .await?;
            // Each scope's sequence jumps too, so a device that pulled past
            // this copy still pulls everything the new hub numbers.
            sqlx::query("UPDATE scope SET promoted_seq = seq, seq = seq + $1")
                .bind(jump)
                .execute(&mut *tx)
                .await?;
            // What this copy wrote and never pushed is now the hub's record.
            sqlx::query(
                "UPDATE revision SET state = 'accepted', session_open = false,
                     hub_seq = n.s, base_seq = COALESCE(revision.base_seq, n.s - 1)
                 FROM (SELECT r.revision_id,
                              sc.seq + ROW_NUMBER() OVER (PARTITION BY r.scope_id ORDER BY r.revision_id) AS s
                       FROM revision r JOIN scope sc ON sc.scope_id = r.scope_id
                       WHERE r.state = 'pending') AS n
                 WHERE revision.revision_id = n.revision_id",
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE scope SET seq = GREATEST(seq, COALESCE(
                     (SELECT MAX(hub_seq) FROM revision WHERE revision.scope_id = scope.scope_id), 0))",
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok(next)
        })
    }

    fn promoted_floor(&self) -> Result<Option<i64>, RepoError> {
        block(async {
            Ok(sqlx::query_scalar("SELECT promoted_floor FROM id_counter WHERE id = 1")
                .fetch_one(&self.pool)
                .await?)
        })
    }

    fn scope_promoted_seq(&self, scope_id: &Id) -> Result<Option<i64>, RepoError> {
        block(async {
            Ok(sqlx::query_scalar::<_, Option<i64>>("SELECT promoted_seq FROM scope WHERE scope_id = $1")
                .bind(i64::from(*scope_id))
                .fetch_optional(&self.pool)
                .await?
                .flatten())
        })
    }

    fn claim_lease(
        &self,
        account_id: &Id,
        device: &str,
        start_id: i64,
        end_id: i64,
    ) -> Result<(), RepoError> {
        block(async {
            sqlx::query(
                "INSERT INTO id_lease (start_id, end_id, account_id, device, state)
                 VALUES ($1, $2, $3, $4, 'issued')",
            )
            .bind(start_id)
            .bind(end_id)
            .bind(i64::from(*account_id))
            .bind(device)
            .execute(&self.pool)
            .await?;
            Ok(())
        })
    }

    fn retire_leases(&self) -> Result<(), RepoError> {
        block(async {
            let mut tx = self.pool.begin().await?;
            sqlx::query("UPDATE id_lease SET state = 'used' WHERE state IN ('queued', 'active')")
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE id_counter SET next_id = 0, end_id = 0 WHERE id = 1 AND role = 'replica'")
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            Ok(())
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
            Ok(sqlx::query_scalar("SELECT scope_id::bigint FROM scope ORDER BY scope_id")
                .fetch_all(&self.pool)
                .await?)
        })
    }

    fn list_scope_rows(&self, table: SyncTable, scope_id: &Id) -> Result<Vec<Id>, RepoError> {
        let sql = format!(
            "SELECT t.{pk}::bigint FROM {t} t WHERE {scope} = $1 ORDER BY t.{pk}",
            pk = primary_key(table),
            t = table.as_str(),
            scope = scope_expr(table),
        );
        block(async {
            let ids: Vec<i64> = sqlx::query_scalar(&sql)
                .bind(i64::from(*scope_id))
                .fetch_all(&self.pool)
                .await?;
            ids.into_iter()
                .map(|id| {
                    Id::try_from(id).map_err(|_| RepoError::DatabaseError {
                        err: format!("bad row id {id}"),
                    })
                })
                .collect()
        })
    }

    fn install_scope(&self, _scope_id: &Id, _name: &str) -> Result<(), RepoError> {
        Err(sqlite_only())
    }

    fn install_members(&self, _scope_id: &Id, _members: &[WireMember]) -> Result<(), RepoError> {
        Err(sqlite_only())
    }

    fn renumber_system_rows(&self) -> Result<(), RepoError> {
        Err(sqlite_only())
    }

    fn item_times(&self, item_ids: &[Id]) -> Result<Vec<(Id, i64, i64)>, RepoError> {
        let ids: Vec<i64> = item_ids.iter().map(|i| i64::from(*i)).collect();
        block(async {
            let rows: Vec<(i64, i64, i64)> = sqlx::query_as(
                "SELECT item_id::bigint, extract(epoch from created_at)::bigint, extract(epoch from updated_at)::bigint
                 FROM item WHERE item_id = ANY($1)",
            )
            .bind(&ids)
            .fetch_all(&self.pool)
            .await?;
            Ok(rows
                .into_iter()
                .filter_map(|(id, c, u)| Id::try_from(id).ok().map(|id| (id, c, u)))
                .collect())
        })
    }

    fn set_item_times(
        &self,
        item_id: &Id,
        created: i64,
        updated: Option<i64>,
    ) -> Result<(), RepoError> {
        block(async {
            sqlx::query(
                "UPDATE item SET created_at = to_timestamp($1),
                     updated_at = COALESCE(to_timestamp($2), updated_at)
                 WHERE item_id = $3",
            )
            .bind(created as f64)
            .bind(updated.map(|u| u as f64))
            .bind(i64::from(*item_id))
            .execute(&self.pool)
            .await?;
            Ok(())
        })
    }

    fn next_id(&self) -> Result<Id, RepoError> {
        block(async {
            let next: i64 = sqlx::query_scalar("SELECT zealot_next_id()")
                .fetch_one(&self.pool)
                .await?;
            Id::try_from(next).map_err(|_| RepoError::DatabaseError {
                err: format!("bad next id {next}"),
            })
        })
    }

    fn list_media(&self, scope_id: &Id) -> Result<Vec<MediaRow>, RepoError> {
        block(async {
            let rows: Vec<(i64, i64, String, i64, String, Option<i64>)> = sqlx::query_as(
                "SELECT media_id, scope_id, path, size, hash, deleted FROM media_file
                 WHERE scope_id = $1 ORDER BY path, media_id",
            )
            .bind(i64::from(*scope_id))
            .fetch_all(&self.pool)
            .await?;
            rows.into_iter().map(to_media).collect()
        })
    }

    fn get_media(&self, media_id: &Id) -> Result<Option<MediaRow>, RepoError> {
        block(async {
            let row: Option<(i64, i64, String, i64, String, Option<i64>)> = sqlx::query_as(
                "SELECT media_id, scope_id, path, size, hash, deleted FROM media_file WHERE media_id = $1",
            )
            .bind(i64::from(*media_id))
            .fetch_optional(&self.pool)
            .await?;
            row.map(to_media).transpose()
        })
    }
}
