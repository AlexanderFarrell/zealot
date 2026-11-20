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
    db::SqliteDb,
    repos::{
        revision_common::{primary_key, scope_expr},
        sync_common::{MAX_SYNCED_ID_SQL, block, refuse_on_replica, to_lease, to_media},
    },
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
            // Devices may claim what the dead hub issued below this (R19).
            sqlx::query("UPDATE id_counter SET promoted_floor = next_id WHERE id = 1")
                .execute(&mut *tx)
                .await?;
            // Each scope's sequence jumps too, so a device that pulled past
            // this copy still pulls everything the new hub numbers.
            sqlx::query("UPDATE scope SET promoted_seq = seq, seq = seq + ?")
                .bind(jump)
                .execute(&mut *tx)
                .await?;
            // What this copy wrote and never pushed is now the hub's record.
            sqlx::query(
                "UPDATE revision SET state = 'accepted', session_open = 0,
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
                "UPDATE scope SET seq = MAX(seq, COALESCE(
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
            Ok(sqlx::query_scalar::<_, Option<i64>>("SELECT promoted_seq FROM scope WHERE scope_id = ?")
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
                 VALUES (?, ?, ?, ?, 'issued')",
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
            Ok(sqlx::query_scalar("SELECT scope_id FROM scope ORDER BY scope_id")
                .fetch_all(&self.pool)
                .await?)
        })
    }

    fn list_scope_rows(&self, table: SyncTable, scope_id: &Id) -> Result<Vec<Id>, RepoError> {
        let sql = format!(
            "SELECT t.{pk} FROM {t} t WHERE {scope} = ? ORDER BY t.{pk}",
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

    fn install_scope(&self, scope_id: &Id, name: &str) -> Result<(), RepoError> {
        block(async {
            sqlx::query(
                "INSERT INTO scope (scope_id, name) VALUES (?, ?)
                 ON CONFLICT (scope_id) DO UPDATE SET name = excluded.name",
            )
            .bind(i64::from(*scope_id))
            .bind(name)
            .execute(&self.pool)
            .await?;
            Ok(())
        })
    }

    fn install_members(&self, scope_id: &Id, members: &[WireMember]) -> Result<(), RepoError> {
        let scope = i64::from(*scope_id);
        block(async {
            let mut tx = self.pool.begin().await?;
            for m in members {
                // A new person gets a home scope by trigger; on a replica,
                // scopes come only from the hub, so that one goes again.
                let before: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(scope_id), 0) FROM scope")
                    .fetch_one(&mut *tx)
                    .await?;
                sqlx::query(
                    "INSERT INTO account (account_id, username, email, password, given_name, surname, kind)
                     VALUES (?, ?, ?, '!', ?, ?, ?)
                     ON CONFLICT (account_id) DO UPDATE SET username = excluded.username,
                         email = excluded.email, given_name = excluded.given_name,
                         surname = excluded.surname, kind = excluded.kind",
                )
                .bind(m.account_id)
                .bind(&m.username)
                .bind(&m.email)
                .bind(&m.given_name)
                .bind(&m.surname)
                .bind(&m.kind)
                .execute(&mut *tx)
                .await?;
                sqlx::query("DELETE FROM scope WHERE scope_id > ?")
                    .bind(before)
                    .execute(&mut *tx)
                    .await?;
            }
            sqlx::query("DELETE FROM scope_member WHERE scope_id = ?")
                .bind(scope)
                .execute(&mut *tx)
                .await?;
            for m in members {
                sqlx::query("INSERT INTO scope_member (scope_id, account_id, role) VALUES (?, ?, ?)")
                    .bind(scope)
                    .bind(m.account_id)
                    .bind(&m.role)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
            Ok(())
        })
    }

    fn renumber_system_rows(&self) -> Result<(), RepoError> {
        block(async {
            let mut tx = self.pool.begin().await?;
            let items: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM item")
                .fetch_one(&mut *tx)
                .await?;
            if items > 0 {
                return Err(RepoError::DatabaseError {
                    err: "system rows are renumbered only in an empty database".into(),
                });
            }
            let types: Vec<i64> =
                sqlx::query_scalar("SELECT type_id FROM item_type WHERE scope_id IS NULL ORDER BY type_id")
                    .fetch_all(&mut *tx)
                    .await?;
            let kinds: Vec<i64> = sqlx::query_scalar(
                "SELECT kind_id FROM attribute_kind WHERE scope_id IS NULL ORDER BY kind_id",
            )
            .fetch_all(&mut *tx)
            .await?;
            let (next, end): (i64, Option<i64>) =
                sqlx::query_as("SELECT next_id, end_id FROM id_counter WHERE id = 1")
                    .fetch_one(&mut *tx)
                    .await?;
            let needed = (types.len() + kinds.len()) as i64;
            if end.is_some_and(|end| next + needed > end) {
                return Err(RepoError::DatabaseError {
                    err: "the lease is too small to renumber system rows".into(),
                });
            }
            sqlx::query("PRAGMA defer_foreign_keys = ON")
                .execute(&mut *tx)
                .await?;
            let mut id = next;
            for old in types {
                for sql in [
                    "UPDATE item_type SET type_id = ?1 WHERE type_id = ?2",
                    "UPDATE item_item_type_link SET type_id = ?1 WHERE type_id = ?2",
                    "UPDATE item_type_attribute_kind_link SET item_type_id = ?1 WHERE item_type_id = ?2",
                    "UPDATE item_type_count SET type_id = ?1 WHERE type_id = ?2",
                ] {
                    sqlx::query(sql).bind(id).bind(old).execute(&mut *tx).await?;
                }
                id += 1;
            }
            for old in kinds {
                for sql in [
                    "UPDATE attribute_kind SET kind_id = ?1 WHERE kind_id = ?2",
                    "UPDATE item_type_attribute_kind_link SET attribute_kind_id = ?1 WHERE attribute_kind_id = ?2",
                ] {
                    sqlx::query(sql).bind(id).bind(old).execute(&mut *tx).await?;
                }
                id += 1;
            }
            sqlx::query("UPDATE id_counter SET next_id = ? WHERE id = 1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            Ok(())
        })
    }

    fn item_times(&self, item_ids: &[Id]) -> Result<Vec<(Id, i64, i64)>, RepoError> {
        let ids: Vec<i64> = item_ids.iter().map(|i| i64::from(*i)).collect();
        block(async {
            let mut out = Vec::new();
            for chunk in ids.chunks(500) {
                let marks = vec!["?"; chunk.len()].join(", ");
                let sql = format!(
                    "SELECT item_id, created_at, updated_at FROM item WHERE item_id IN ({marks})"
                );
                let mut query = sqlx::query_as::<_, (i64, i64, i64)>(&sql);
                for id in chunk {
                    query = query.bind(*id);
                }
                for (id, created, updated) in query.fetch_all(&self.pool).await? {
                    if let Ok(id) = Id::try_from(id) {
                        out.push((id, created, updated));
                    }
                }
            }
            Ok(out)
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
                "UPDATE item SET created_at = ?, updated_at = COALESCE(?, updated_at) WHERE item_id = ?",
            )
            .bind(created)
            .bind(updated)
            .bind(i64::from(*item_id))
            .execute(&self.pool)
            .await?;
            Ok(())
        })
    }

    fn next_id(&self) -> Result<Id, RepoError> {
        block(async {
            let next: Option<i64> = sqlx::query_scalar(
                "SELECT next_id FROM id_counter WHERE id = 1 AND (end_id IS NULL OR next_id < end_id)",
            )
            .fetch_optional(&self.pool)
            .await?;
            let next = match next {
                Some(n) => n,
                // The active lease is used up: the next queued one starts.
                None => sqlx::query_scalar(
                    "SELECT start_id FROM id_lease WHERE state = 'queued' ORDER BY start_id LIMIT 1",
                )
                .fetch_optional(&self.pool)
                .await?
                .ok_or_else(|| RepoError::DatabaseError {
                    err: "ID lease used up: the hub must issue a new one".into(),
                })?,
            };
            Id::try_from(next).map_err(|_| RepoError::DatabaseError {
                err: format!("bad next id {next}"),
            })
        })
    }

    fn list_media(&self, scope_id: &Id) -> Result<Vec<MediaRow>, RepoError> {
        block(async {
            let rows: Vec<(i64, i64, String, i64, String, Option<i64>)> = sqlx::query_as(
                "SELECT media_id, scope_id, path, size, hash, deleted FROM media_file
                 WHERE scope_id = ? ORDER BY path, media_id",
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
                "SELECT media_id, scope_id, path, size, hash, deleted FROM media_file WHERE media_id = ?",
            )
            .bind(i64::from(*media_id))
            .fetch_optional(&self.pool)
            .await?;
            row.map(to_media).transpose()
        })
    }
}
