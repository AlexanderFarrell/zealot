use std::collections::HashMap;

use serde_json::Value;
use zealot_app::repos::{
    common::RepoError,
    revision::{
        ChangeMeta, LIFECYCLE_FIELDS, PendingSummary, Revision, RevisionDraft, RevisionRepo,
        RevisionState, RowSnapshot, StoredRevision, SyncTable,
    },
};
use zealot_domain::common::id::Id;

use crate::{
    db::SqliteDb,
    repos::{
        ID_CHUNK,
        revision_common::{
            FieldTarget, ITEM_CHILD_TABLES, Rows, field_target, is_field,
            item_history_condition, json_text, parse_json, primary_key, same_value, scope_expr,
            strip_nulls, to_id, value_columns, write_order,
        },
    },
};

#[derive(Debug)]
pub struct RevisionSqliteRepo {
    pool: SqliteDb,
}

impl RevisionSqliteRepo {
    pub fn new(pool: impl Into<SqliteDb>) -> Self {
        Self { pool: pool.into() }
    }
}

fn block<T>(f: impl std::future::Future<Output = Result<T, RepoError>>) -> Result<T, RepoError> {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(f))
}

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(", ")
}

#[derive(sqlx::FromRow)]
struct RevisionRow {
    revision_id: i64,
    change_set_id: i64,
    scope_id: i64,
    tbl: String,
    row_id: i64,
    field: String,
    value_before: Option<String>,
    value_after: Option<String>,
    account_id: Option<i64>,
    device: Option<String>,
    rule_id: Option<i64>,
    edited_at: i64,
    state: String,
    session_open: i64,
    base_seq: Option<i64>,
    hub_seq: Option<i64>,
    client: Option<String>,
}

const REVISION_COLUMNS: &str = "revision_id, change_set_id, scope_id, tbl, row_id, field, value_before, value_after, account_id, device, rule_id, edited_at, state, session_open, base_seq, hub_seq, client";

fn to_revision(row: RevisionRow) -> Result<Revision, RepoError> {
    let parse = |text: Option<String>| text.as_deref().map(parse_json).transpose();
    Ok(Revision {
        revision_id: row.revision_id,
        change_set_id: row.change_set_id,
        scope_id: to_id(row.scope_id)?,
        table: row.tbl,
        row_id: row.row_id,
        field: row.field,
        before: parse(row.value_before)?,
        after: parse(row.value_after)?,
        account_id: row.account_id.map(to_id).transpose()?,
        device: row.device,
        rule_id: row.rule_id,
        edited_at: row.edited_at,
        state: row.state,
        session_open: row.session_open != 0,
        base_seq: row.base_seq,
        hub_seq: row.hub_seq,
        client: row.client,
    })
}

/// SQLite JSON for one value row of `attribute` or `attribute_list_value`.
const VALUE_JSON: &str = "json_object('text', value_text, 'num', value_num, 'int', value_int, 'date', value_date, 'item', value_item_id)";

impl RevisionSqliteRepo {
    /// The scope's next hub number (on the hub).
    async fn next_seq(&self, scope_id: Id) -> Result<i64, RepoError> {
        Ok(sqlx::query_scalar("UPDATE scope SET seq = seq + 1 WHERE scope_id = ? RETURNING seq")
            .bind(i64::from(scope_id))
            .fetch_one(&self.pool)
            .await?)
    }

    async fn snapshot_chunk(
        &self,
        table: SyncTable,
        ids: &[i64],
        columns: &[String],
        rows: &mut Rows,
    ) -> Result<(), RepoError> {
        let marks = placeholders(ids.len());
        let object = columns
            .iter()
            .filter(|c| is_field(table, c))
            .map(|c| format!("'{c}', t.\"{c}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT t.{pk}, {scope}, json_object({object}) FROM {table} t WHERE t.{pk} IN ({marks})",
            pk = primary_key(table),
            scope = scope_expr(table),
            table = table.as_str(),
        );
        let mut query = sqlx::query_as::<_, (i64, Option<i64>, String)>(&sql);
        for id in ids {
            query = query.bind(*id);
        }
        for (row_id, scope_id, json) in query.fetch_all(&self.pool).await? {
            rows.add_row(table, row_id, scope_id, &json)?;
        }

        match table {
            SyncTable::Item => {
                let sql = format!(
                    "SELECT item_id, type_id FROM item_item_type_link WHERE item_id IN ({marks}) ORDER BY item_id, type_id"
                );
                let mut query = sqlx::query_as::<_, (i64, i64)>(&sql);
                for id in ids {
                    query = query.bind(*id);
                }
                for (item_id, type_id) in query.fetch_all(&self.pool).await? {
                    rows.push_field(item_id, "types".into(), Value::from(type_id))?;
                }

                let sql = format!(
                    "SELECT item_id, key, {VALUE_JSON} FROM attribute WHERE item_id IN ({marks})"
                );
                let mut query = sqlx::query_as::<_, (i64, String, String)>(&sql);
                for id in ids {
                    query = query.bind(*id);
                }
                for (item_id, key, json) in query.fetch_all(&self.pool).await? {
                    rows.set_field(item_id, format!("attr:{key}"), strip_nulls(parse_json(&json)?))?;
                }

                let sql = format!(
                    "SELECT item_id, key, {VALUE_JSON} FROM attribute_list_value WHERE item_id IN ({marks}) ORDER BY item_id, key, ordinal, alv_id"
                );
                let mut query = sqlx::query_as::<_, (i64, String, String)>(&sql);
                for id in ids {
                    query = query.bind(*id);
                }
                for (item_id, key, json) in query.fetch_all(&self.pool).await? {
                    rows.push_field(item_id, format!("attr:{key}"), strip_nulls(parse_json(&json)?))?;
                }
            }
            SyncTable::ItemType => {
                let sql = format!(
                    "SELECT item_type_id, attribute_kind_id, default_value FROM item_type_attribute_kind_link WHERE item_type_id IN ({marks}) ORDER BY item_type_id, attribute_kind_id"
                );
                let mut query = sqlx::query_as::<_, (i64, i64, Option<String>)>(&sql);
                for id in ids {
                    query = query.bind(*id);
                }
                for (type_id, kind_id, default) in query.fetch_all(&self.pool).await? {
                    rows.push_field(
                        type_id,
                        "kinds".into(),
                        Value::Array(vec![Value::from(kind_id), default.map(Value::from).unwrap_or(Value::Null)]),
                    )?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

impl RevisionRepo for RevisionSqliteRepo {
    fn begin(&self) -> Result<(), RepoError> {
        block(async {
            self.pool
                .begin_change_set("BEGIN IMMEDIATE")
                .await
                .map_err(RepoError::from)
        })
    }

    fn end(&self, commit: bool) -> Result<bool, RepoError> {
        block(async { self.pool.end_change_set(commit).await.map_err(RepoError::from) })
    }

    fn snapshot(
        &self,
        table: SyncTable,
        row_ids: &[Id],
    ) -> Result<HashMap<Id, RowSnapshot>, RepoError> {
        if row_ids.is_empty() {
            return Ok(HashMap::new());
        }
        block(async {
            let columns: Vec<String> =
                sqlx::query_scalar("SELECT name FROM pragma_table_info(?) ORDER BY cid")
                    .bind(table.as_str())
                    .fetch_all(&self.pool)
                    .await?;
            let ids: Vec<i64> = row_ids.iter().map(|id| i64::from(*id)).collect();
            let mut rows = Rows::default();
            for chunk in ids.chunks(ID_CHUNK) {
                self.snapshot_chunk(table, chunk, &columns, &mut rows).await?;
            }
            Ok(rows.rows)
        })
    }

    fn record(
        &self,
        meta: &ChangeMeta,
        drafts: &[RevisionDraft],
        session_idle_ms: i64,
    ) -> Result<(), RepoError> {
        if drafts.is_empty() {
            return Ok(());
        }
        let account_id = i64::from(meta.account_id);
        let rule_id = meta.rule_id.map(i64::from);
        block(async {
            let change_set_id: i64 =
                sqlx::query_scalar("SELECT COALESCE(MAX(change_set_id), 0) + 1 FROM revision")
                    .fetch_one(&self.pool)
                    .await?;
            // The hub accepts its own edits at once and numbers them; a
            // replica keeps them pending until they're pushed.
            let hub: bool = sqlx::query_scalar("SELECT role = 'hub' FROM id_counter WHERE id = 1")
                .fetch_one(&self.pool)
                .await?;
            let local_state = if hub { "accepted" } else { "pending" };
            let mut bases: HashMap<i64, i64> = HashMap::new();
            for draft in drafts {
                let scope_id = i64::from(draft.scope_id);
                if let std::collections::hash_map::Entry::Vacant(base) = bases.entry(scope_id) {
                    base.insert(
                        sqlx::query_scalar("SELECT seq FROM scope WHERE scope_id = ?")
                            .bind(scope_id)
                            .fetch_one(&self.pool)
                            .await?,
                    );
                }
            }
            for draft in drafts {
                let row_id = i64::from(draft.row_id);
                let table = draft.table.as_str();
                let lifecycle = LIFECYCLE_FIELDS.contains(&draft.field.as_str());
                let base_seq = bases[&i64::from(draft.scope_id)];
                if !lifecycle && meta.fold {
                    // Fold into the field's open revision from the same session.
                    let open: Option<(i64, Option<String>)> = sqlx::query_as(
                        "SELECT revision_id, value_before FROM revision
                         WHERE revision_id = (SELECT MAX(revision_id) FROM revision WHERE tbl = ? AND row_id = ? AND field = ?)
                           AND session_open = 1
                           AND account_id = ? AND device IS ? AND rule_id IS ? AND client IS ?
                           AND ? - edited_at < ? AND state = ?",
                    )
                    .bind(table)
                    .bind(row_id)
                    .bind(&draft.field)
                    .bind(account_id)
                    .bind(&meta.device)
                    .bind(rule_id)
                    .bind(&meta.client)
                    .bind(meta.edited_at)
                    .bind(session_idle_ms)
                    .bind(local_state)
                    .fetch_optional(&self.pool)
                    .await?;
                    if let Some((revision_id, before)) = open {
                        if !hub && same_value(before.as_deref(), draft.after.as_ref()) {
                            // Back where the session started: no change left.
                            // (On the hub, replicas may have pulled it, so it
                            // stays, with a new number.)
                            sqlx::query("DELETE FROM revision WHERE revision_id = ?")
                                .bind(revision_id)
                                .execute(&self.pool)
                                .await?;
                        } else {
                            let hub_seq = if hub { Some(self.next_seq(draft.scope_id).await?) } else { None };
                            sqlx::query(
                                "UPDATE revision SET value_after = ?, edited_at = ?, change_set_id = ?, hub_seq = ? WHERE revision_id = ?",
                            )
                            .bind(json_text(draft.after.as_ref()))
                            .bind(meta.edited_at)
                            .bind(change_set_id)
                            .bind(hub_seq)
                            .bind(revision_id)
                            .execute(&self.pool)
                            .await?;
                        }
                        continue;
                    }
                }
                let hub_seq = if hub { Some(self.next_seq(draft.scope_id).await?) } else { None };
                sqlx::query(
                    "INSERT INTO revision (change_set_id, scope_id, tbl, row_id, field, value_before, value_after, account_id, device, rule_id, edited_at, session_open, state, base_seq, hub_seq, client)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(change_set_id)
                .bind(i64::from(draft.scope_id))
                .bind(table)
                .bind(row_id)
                .bind(&draft.field)
                .bind(json_text(draft.before.as_ref()))
                .bind(json_text(draft.after.as_ref()))
                .bind(account_id)
                .bind(&meta.device)
                .bind(rule_id)
                .bind(meta.edited_at)
                .bind(if lifecycle || !meta.fold { 0i64 } else { 1i64 })
                .bind(local_state)
                .bind(base_seq)
                .bind(hub_seq)
                .bind(&meta.client)
                .execute(&self.pool)
                .await?;
            }

            // The session ends for every other row the user had open, and for
            // any revision idle too long.
            let mut rows: Vec<(String, i64)> = drafts
                .iter()
                .map(|d| (d.table.as_str().to_string(), i64::from(d.row_id)))
                .collect();
            rows.sort();
            rows.dedup();
            let this_rows = vec!["(tbl = ? AND row_id = ?)"; rows.len()].join(" OR ");
            let sql = format!(
                "UPDATE revision SET session_open = 0
                 WHERE session_open = 1 AND account_id = ? AND device IS ? AND rule_id IS ?
                   AND (edited_at <= ? OR NOT ({this_rows}))"
            );
            let mut query = sqlx::query(&sql)
                .bind(account_id)
                .bind(&meta.device)
                .bind(rule_id)
                .bind(meta.edited_at - session_idle_ms);
            for (table, row_id) in &rows {
                query = query.bind(table).bind(*row_id);
            }
            query.execute(&self.pool).await?;
            Ok(())
        })
    }

    fn close_sessions(
        &self,
        account_id: &Id,
        row: Option<(SyncTable, Id)>,
    ) -> Result<u64, RepoError> {
        let account_id = i64::from(*account_id);
        block(async {
            let result = match row {
                Some((table, row_id)) => sqlx::query(
                    "UPDATE revision SET session_open = 0 WHERE session_open = 1 AND account_id = ? AND tbl = ? AND row_id = ?",
                )
                .bind(account_id)
                .bind(table.as_str())
                .bind(i64::from(row_id))
                .execute(&self.pool)
                .await?,
                None => sqlx::query(
                    "UPDATE revision SET session_open = 0 WHERE session_open = 1 AND account_id = ?",
                )
                .bind(account_id)
                .execute(&self.pool)
                .await?,
            };
            Ok(result.rows_affected())
        })
    }

    fn list_for_row(&self, table: SyncTable, row_id: &Id) -> Result<Vec<Revision>, RepoError> {
        let row_id = i64::from(*row_id);
        block(async {
            let rows: Vec<RevisionRow> = sqlx::query_as(&format!(
                "SELECT {REVISION_COLUMNS} FROM revision WHERE tbl = ? AND row_id = ? ORDER BY revision_id"
            ))
            .bind(table.as_str())
            .bind(row_id)
            .fetch_all(&self.pool)
            .await?;
            rows.into_iter().map(to_revision).collect()
        })
    }

    fn get(&self, revision_id: i64) -> Result<Option<Revision>, RepoError> {
        block(async {
            let row: Option<RevisionRow> = sqlx::query_as(&format!(
                "SELECT {REVISION_COLUMNS} FROM revision WHERE revision_id = ?"
            ))
            .bind(revision_id)
            .fetch_optional(&self.pool)
            .await?;
            row.map(to_revision).transpose()
        })
    }

    fn list_accepted_after(
        &self,
        scope_id: &Id,
        after_seq: i64,
        limit: i64,
    ) -> Result<Vec<Revision>, RepoError> {
        let scope_id = i64::from(*scope_id);
        block(async {
            let rows: Vec<RevisionRow> = sqlx::query_as(&format!(
                "SELECT {REVISION_COLUMNS} FROM revision
                 WHERE scope_id = ? AND state = 'accepted' AND hub_seq > ?
                 ORDER BY hub_seq LIMIT ?"
            ))
            .bind(scope_id)
            .bind(after_seq)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
            rows.into_iter().map(to_revision).collect()
        })
    }

    fn list_for_item(&self, item_id: &Id, limit: i64) -> Result<Vec<Revision>, RepoError> {
        let item_id = i64::from(*item_id);
        block(async {
            let sql = format!(
                "SELECT {REVISION_COLUMNS} FROM revision WHERE {cond}
                 ORDER BY edited_at DESC, change_set_id DESC, revision_id DESC LIMIT ?",
                cond = item_history_condition(|_| "?".to_string()),
            );
            let mut query = sqlx::query_as::<_, RevisionRow>(&sql);
            for _ in 0..=ITEM_CHILD_TABLES.len() {
                query = query.bind(item_id);
            }
            let rows = query.bind(limit).fetch_all(&self.pool).await?;
            rows.into_iter().map(to_revision).collect()
        })
    }

    fn list_by_account(
        &self,
        account_id: &Id,
        since_ms: i64,
        scope_ids: &[Id],
    ) -> Result<Vec<Revision>, RepoError> {
        if scope_ids.is_empty() {
            return Ok(Vec::new());
        }
        let account_id = i64::from(*account_id);
        block(async {
            let sql = format!(
                "SELECT {REVISION_COLUMNS} FROM revision
                 WHERE account_id = ? AND edited_at >= ? AND scope_id IN ({marks})
                 ORDER BY edited_at, change_set_id, revision_id",
                marks = placeholders(scope_ids.len()),
            );
            let mut query = sqlx::query_as::<_, RevisionRow>(&sql)
                .bind(account_id)
                .bind(since_ms);
            for scope in scope_ids {
                query = query.bind(i64::from(*scope));
            }
            let rows = query.fetch_all(&self.pool).await?;
            rows.into_iter().map(to_revision).collect()
        })
    }

    fn list_for_rows(&self, rows: &[(SyncTable, Id)]) -> Result<Vec<Revision>, RepoError> {
        block(async {
            let mut out = Vec::new();
            for table in SyncTable::ALL {
                let ids: Vec<i64> = rows
                    .iter()
                    .filter(|(t, _)| *t == table)
                    .map(|(_, id)| i64::from(*id))
                    .collect();
                for chunk in ids.chunks(ID_CHUNK) {
                    let sql = format!(
                        "SELECT {REVISION_COLUMNS} FROM revision WHERE tbl = ? AND row_id IN ({marks})",
                        marks = placeholders(chunk.len()),
                    );
                    let mut query = sqlx::query_as::<_, RevisionRow>(&sql).bind(table.as_str());
                    for id in chunk {
                        query = query.bind(*id);
                    }
                    for row in query.fetch_all(&self.pool).await? {
                        out.push(to_revision(row)?);
                    }
                }
            }
            out.sort_by_key(|r| (r.edited_at, r.change_set_id, r.revision_id));
            Ok(out)
        })
    }

    fn store(&self, revisions: &[StoredRevision]) -> Result<Vec<i64>, RepoError> {
        if revisions.is_empty() {
            return Ok(Vec::new());
        }
        block(async {
            let change_set_id: i64 =
                sqlx::query_scalar("SELECT COALESCE(MAX(change_set_id), 0) + 1 FROM revision")
                    .fetch_one(&self.pool)
                    .await?;
            let mut ids = Vec::with_capacity(revisions.len());
            for rev in revisions {
                let account_id = match rev.account_id {
                    Some(id) => sqlx::query_scalar::<_, i64>(
                        "SELECT account_id FROM account WHERE account_id = ?",
                    )
                    .bind(i64::from(id))
                    .fetch_optional(&self.pool)
                    .await?,
                    None => None,
                };
                let id: i64 = sqlx::query_scalar(
                    "INSERT INTO revision (change_set_id, scope_id, tbl, row_id, field, value_before, value_after, account_id, device, rule_id, edited_at, session_open, state, base_seq, hub_seq, client)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, ?, ?) RETURNING revision_id",
                )
                .bind(change_set_id)
                .bind(i64::from(rev.scope_id))
                .bind(rev.table.as_str())
                .bind(i64::from(rev.row_id))
                .bind(&rev.field)
                .bind(json_text(rev.before.as_ref()))
                .bind(json_text(rev.after.as_ref()))
                .bind(account_id)
                .bind(&rev.device)
                .bind(rev.rule_id)
                .bind(rev.edited_at)
                .bind(rev.state.as_str())
                .bind(rev.base_seq)
                .bind(rev.hub_seq)
                .bind(&rev.client)
                .fetch_one(&self.pool)
                .await?;
                ids.push(id);
            }
            Ok(ids)
        })
    }

    fn settle(
        &self,
        revision_id: i64,
        state: RevisionState,
        hub_seq: Option<i64>,
    ) -> Result<(), RepoError> {
        block(async {
            sqlx::query(
                "UPDATE revision SET state = ?, hub_seq = ?, session_open = 0 WHERE revision_id = ?",
            )
            .bind(state.as_str())
            .bind(hub_seq)
            .bind(revision_id)
            .execute(&self.pool)
            .await?;
            Ok(())
        })
    }

    fn mark_lost(&self, revision_ids: &[i64]) -> Result<(), RepoError> {
        block(async {
            for chunk in revision_ids.chunks(ID_CHUNK) {
                let sql = format!(
                    "UPDATE revision SET state = 'lost', session_open = 0 WHERE revision_id IN ({})",
                    placeholders(chunk.len())
                );
                let mut query = sqlx::query(&sql);
                for id in chunk {
                    query = query.bind(*id);
                }
                query.execute(&self.pool).await?;
            }
            Ok(())
        })
    }

    fn list_pending(&self) -> Result<Vec<Revision>, RepoError> {
        block(async {
            let rows: Vec<RevisionRow> = sqlx::query_as(&format!(
                "SELECT {REVISION_COLUMNS} FROM revision WHERE state = 'pending'
                 ORDER BY change_set_id, revision_id"
            ))
            .fetch_all(&self.pool)
            .await?;
            rows.into_iter().map(to_revision).collect()
        })
    }

    fn pending_summary(&self) -> Result<PendingSummary, RepoError> {
        block(async {
            let (change_sets, last_edit): (i64, Option<i64>) = sqlx::query_as(
                "SELECT COUNT(DISTINCT change_set_id), MAX(edited_at) FROM revision WHERE state = 'pending'",
            )
            .fetch_one(&self.pool)
            .await?;
            Ok(PendingSummary {
                change_sets,
                last_edit,
            })
        })
    }

    fn list_conflicts(&self, scope_ids: &[Id], limit: i64) -> Result<Vec<Revision>, RepoError> {
        if scope_ids.is_empty() {
            return Ok(Vec::new());
        }
        block(async {
            let sql = format!(
                "SELECT {REVISION_COLUMNS} FROM revision
                 WHERE state IN ('lost', 'rejected') AND scope_id IN ({marks})
                 ORDER BY edited_at DESC, revision_id DESC LIMIT ?",
                marks = placeholders(scope_ids.len()),
            );
            let mut query = sqlx::query_as::<_, RevisionRow>(&sql);
            for scope in scope_ids {
                query = query.bind(i64::from(*scope));
            }
            let rows = query.bind(limit).fetch_all(&self.pool).await?;
            rows.into_iter().map(to_revision).collect()
        })
    }

    fn has_hub_seq(&self, scope_id: &Id, hub_seq: i64) -> Result<bool, RepoError> {
        block(async {
            Ok(sqlx::query_scalar::<_, i64>(
                "SELECT 1 FROM revision WHERE scope_id = ? AND hub_seq = ?",
            )
            .bind(i64::from(*scope_id))
            .bind(hub_seq)
            .fetch_optional(&self.pool)
            .await?
            .is_some())
        })
    }

    fn scope_seq(&self, scope_id: &Id) -> Result<i64, RepoError> {
        block(async {
            Ok(sqlx::query_scalar("SELECT seq FROM scope WHERE scope_id = ?")
                .bind(i64::from(*scope_id))
                .fetch_one(&self.pool)
                .await?)
        })
    }

    fn set_scope_seq(&self, scope_id: &Id, seq: i64) -> Result<(), RepoError> {
        block(async {
            sqlx::query("UPDATE scope SET seq = ? WHERE scope_id = ?")
                .bind(seq)
                .bind(i64::from(*scope_id))
                .execute(&self.pool)
                .await?;
            Ok(())
        })
    }

    fn create_row(
        &self,
        table: SyncTable,
        row_id: &Id,
        scope_id: &Id,
        fields: &[(String, Option<Value>)],
    ) -> Result<(), RepoError> {
        let id = i64::from(*row_id);
        block(async {
            let columns: Vec<(String, i64, Option<String>)> = sqlx::query_as(
                "SELECT name, \"notnull\", dflt_value FROM pragma_table_info(?)",
            )
            .bind(table.as_str())
            .fetch_all(&self.pool)
            .await?;
            let has = |name: &str| columns.iter().any(|(c, _, _)| c == name);
            let mut names = vec![primary_key(table).to_string()];
            let mut values: Vec<Option<String>> = vec![Some(id.to_string())];
            if has("scope_id") {
                names.push("scope_id".into());
                values.push(Some(i64::from(*scope_id).to_string()));
            }
            if has("account_id") {
                let owner: i64 = sqlx::query_scalar(
                    "SELECT account_id FROM scope_member WHERE scope_id = ? AND role = 'owner' ORDER BY account_id LIMIT 1",
                )
                .bind(i64::from(*scope_id))
                .fetch_one(&self.pool)
                .await?;
                names.push("account_id".into());
                values.push(Some(owner.to_string()));
            }
            // Timestamps the row needs but sync doesn't carry.
            for (name, not_null, default) in &columns {
                if *not_null != 0 && default.is_none() && name.ends_with("_at") && !names.contains(name) {
                    names.push(name.clone());
                    values.push(Some(chrono::Utc::now().timestamp().to_string()));
                }
            }
            let mut rest = Vec::new();
            for (field, value) in fields {
                match field_target(table, field) {
                    Ok(FieldTarget::Column(column)) if has(column) => {
                        names.push(column.to_string());
                        values.push(json_text(value.as_ref()));
                    }
                    _ => rest.push((field.clone(), value.clone())),
                }
            }
            let sql = format!(
                "INSERT INTO {t} ({cols}) VALUES ({vals})",
                t = table.as_str(),
                cols = names.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(", "),
                vals = vec!["json_extract(?, '$')"; names.len()].join(", "),
            );
            let mut query = sqlx::query(&sql);
            for value in &values {
                query = query.bind(value);
            }
            query.execute(&self.pool).await?;
            Ok::<_, RepoError>(rest)
        })
        .and_then(|rest| {
            if rest.is_empty() {
                Ok(())
            } else {
                self.write_fields(table, row_id, &rest)
            }
        })
    }

    fn write_fields(
        &self,
        table: SyncTable,
        row_id: &Id,
        fields: &[(String, Option<Value>)],
    ) -> Result<(), RepoError> {
        let row_id = i64::from(*row_id);
        block(async {
            let columns: Vec<String> =
                sqlx::query_scalar("SELECT name FROM pragma_table_info(?)")
                    .bind(table.as_str())
                    .fetch_all(&self.pool)
                    .await?;
            for (field, value) in write_order(fields) {
                match field_target(table, &field)? {
                    FieldTarget::Column(column) => {
                        if !columns.iter().any(|c| c == column) {
                            return Err(RepoError::DatabaseError {
                                err: format!("{table} has no column {column}"),
                            });
                        }
                        sqlx::query(&format!(
                            "UPDATE {t} SET \"{column}\" = json_extract(?, '$') WHERE {pk} = ?",
                            t = table.as_str(),
                            pk = primary_key(table),
                        ))
                        .bind(json_text(value.as_ref()))
                        .bind(row_id)
                        .execute(&self.pool)
                        .await?;
                    }
                    FieldTarget::Types => {
                        let wanted: Vec<i64> = match &value {
                            Some(Value::Array(ids)) => ids.iter().filter_map(Value::as_i64).collect(),
                            _ => Vec::new(),
                        };
                        let current: Vec<i64> = sqlx::query_scalar(
                            "SELECT type_id FROM item_item_type_link WHERE item_id = ?",
                        )
                        .bind(row_id)
                        .fetch_all(&self.pool)
                        .await?;
                        for type_id in current.iter().filter(|t| !wanted.contains(t)) {
                            sqlx::query("DELETE FROM item_item_type_link WHERE item_id = ? AND type_id = ?")
                                .bind(row_id)
                                .bind(type_id)
                                .execute(&self.pool)
                                .await?;
                        }
                        for type_id in wanted.iter().filter(|t| !current.contains(t)) {
                            sqlx::query("INSERT INTO item_item_type_link (item_id, type_id) VALUES (?, ?)")
                                .bind(row_id)
                                .bind(type_id)
                                .execute(&self.pool)
                                .await?;
                        }
                    }
                    FieldTarget::Kinds => {
                        sqlx::query("DELETE FROM item_type_attribute_kind_link WHERE item_type_id = ?")
                            .bind(row_id)
                            .execute(&self.pool)
                            .await?;
                        if let Some(Value::Array(links)) = &value {
                            for link in links {
                                let kind_id = link.get(0).and_then(Value::as_i64);
                                let default = link.get(1).and_then(Value::as_str);
                                if let Some(kind_id) = kind_id {
                                    sqlx::query(
                                        "INSERT INTO item_type_attribute_kind_link (attribute_kind_id, item_type_id, default_value) VALUES (?, ?, ?)",
                                    )
                                    .bind(kind_id)
                                    .bind(row_id)
                                    .bind(default)
                                    .execute(&self.pool)
                                    .await?;
                                }
                            }
                        }
                    }
                    FieldTarget::Attribute(key) => {
                        sqlx::query("DELETE FROM attribute WHERE item_id = ? AND key = ?")
                            .bind(row_id)
                            .bind(key)
                            .execute(&self.pool)
                            .await?;
                        sqlx::query("DELETE FROM attribute_list_value WHERE item_id = ? AND key = ?")
                            .bind(row_id)
                            .bind(key)
                            .execute(&self.pool)
                            .await?;
                        match &value {
                            None => {}
                            Some(Value::Array(values)) => {
                                for (ordinal, v) in values.iter().enumerate() {
                                    let cols = Value::Object(value_columns(v)).to_string();
                                    sqlx::query(
                                        "INSERT INTO attribute_list_value (item_id, key, ordinal, value_text, value_num, value_int, value_date, value_item_id)
                                         VALUES (?1, ?2, ?3, json_extract(?4, '$.value_text'), json_extract(?4, '$.value_num'), json_extract(?4, '$.value_int'), json_extract(?4, '$.value_date'), json_extract(?4, '$.value_item_id'))",
                                    )
                                    .bind(row_id)
                                    .bind(key)
                                    .bind(ordinal as i64)
                                    .bind(cols)
                                    .execute(&self.pool)
                                    .await?;
                                }
                            }
                            Some(v) => {
                                let cols = Value::Object(value_columns(v)).to_string();
                                sqlx::query(
                                    "INSERT INTO attribute (item_id, key, value_text, value_num, value_int, value_date, value_item_id)
                                     VALUES (?1, ?2, json_extract(?3, '$.value_text'), json_extract(?3, '$.value_num'), json_extract(?3, '$.value_int'), json_extract(?3, '$.value_date'), json_extract(?3, '$.value_item_id'))",
                                )
                                .bind(row_id)
                                .bind(key)
                                .bind(cols)
                                .execute(&self.pool)
                                .await?;
                            }
                        }
                    }
                }
            }
            Ok(())
        })
    }
}
