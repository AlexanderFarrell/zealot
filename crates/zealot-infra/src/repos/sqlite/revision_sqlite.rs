use std::collections::HashMap;

use serde_json::Value;
use zealot_app::repos::{
    common::RepoError,
    revision::{
        ChangeMeta, LIFECYCLE_FIELDS, Revision, RevisionDraft, RevisionRepo, RowSnapshot,
        SyncTable,
    },
};
use zealot_domain::common::id::Id;

use crate::{
    db::SqliteDb,
    repos::{
        ID_CHUNK,
        revision_common::{
            Rows, is_field, json_text, parse_json, primary_key, same_value, scope_expr,
            strip_nulls, to_id,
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

type RevisionRow = (
    i64,
    i64,
    i64,
    String,
    i64,
    String,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<i64>,
    i64,
    String,
    i64,
);

const REVISION_COLUMNS: &str = "revision_id, change_set_id, scope_id, tbl, row_id, field, value_before, value_after, account_id, device, rule_id, edited_at, state, session_open";

fn to_revision(row: RevisionRow) -> Result<Revision, RepoError> {
    let parse = |text: Option<String>| text.as_deref().map(parse_json).transpose();
    Ok(Revision {
        revision_id: row.0,
        change_set_id: row.1,
        scope_id: to_id(row.2)?,
        table: row.3,
        row_id: row.4,
        field: row.5,
        before: parse(row.6)?,
        after: parse(row.7)?,
        account_id: row.8.map(to_id).transpose()?,
        device: row.9,
        rule_id: row.10,
        edited_at: row.11,
        state: row.12,
        session_open: row.13 != 0,
    })
}

/// SQLite JSON for one value row of `attribute` or `attribute_list_value`.
const VALUE_JSON: &str = "json_object('text', value_text, 'num', value_num, 'int', value_int, 'date', value_date, 'item', value_item_id)";

impl RevisionSqliteRepo {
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
            for draft in drafts {
                let row_id = i64::from(draft.row_id);
                let table = draft.table.as_str();
                let lifecycle = LIFECYCLE_FIELDS.contains(&draft.field.as_str());
                if !lifecycle {
                    // Fold into the field's open revision from the same session.
                    let open: Option<(i64, Option<String>)> = sqlx::query_as(
                        "SELECT revision_id, value_before FROM revision
                         WHERE revision_id = (SELECT MAX(revision_id) FROM revision WHERE tbl = ? AND row_id = ? AND field = ?)
                           AND session_open = 1 AND state = 'pending'
                           AND account_id = ? AND device IS ? AND rule_id IS ?
                           AND ? - edited_at < ?",
                    )
                    .bind(table)
                    .bind(row_id)
                    .bind(&draft.field)
                    .bind(account_id)
                    .bind(&meta.device)
                    .bind(rule_id)
                    .bind(meta.edited_at)
                    .bind(session_idle_ms)
                    .fetch_optional(&self.pool)
                    .await?;
                    if let Some((revision_id, before)) = open {
                        if same_value(before.as_deref(), draft.after.as_ref()) {
                            // Back where the session started: no change left.
                            sqlx::query("DELETE FROM revision WHERE revision_id = ?")
                                .bind(revision_id)
                                .execute(&self.pool)
                                .await?;
                        } else {
                            sqlx::query(
                                "UPDATE revision SET value_after = ?, edited_at = ?, change_set_id = ? WHERE revision_id = ?",
                            )
                            .bind(json_text(draft.after.as_ref()))
                            .bind(meta.edited_at)
                            .bind(change_set_id)
                            .bind(revision_id)
                            .execute(&self.pool)
                            .await?;
                        }
                        continue;
                    }
                }
                sqlx::query(
                    "INSERT INTO revision (change_set_id, scope_id, tbl, row_id, field, value_before, value_after, account_id, device, rule_id, edited_at, session_open)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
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
                .bind(if lifecycle { 0i64 } else { 1i64 })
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
}
