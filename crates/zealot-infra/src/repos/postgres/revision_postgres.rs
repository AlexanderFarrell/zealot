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
    db::PgDb,
    repos::{
        revision_common::{
            Rows, json_text, parse_json, primary_key, same_value, scope_expr,
            strip_nulls, to_id,
        },
    },
};

#[derive(Debug)]
pub struct RevisionPostgresRepo {
    pool: PgDb,
}

impl RevisionPostgresRepo {
    pub fn new(pool: impl Into<PgDb>) -> Self {
        Self { pool: pool.into() }
    }
}

fn block<T>(f: impl std::future::Future<Output = Result<T, RepoError>>) -> Result<T, RepoError> {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(f))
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
    bool,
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
        session_open: row.13,
    })
}

/// SQLite JSON for one value row of `attribute` or `attribute_list_value`.
const VALUE_JSON: &str = "jsonb_build_object('text', value_text, 'num', value_num, 'int', value_int, 'date', value_date, 'item', value_item_id)::text";

impl RevisionPostgresRepo {
    async fn snapshot_ids(
        &self,
        table: SyncTable,
        ids: &[i64],
        rows: &mut Rows,
    ) -> Result<(), RepoError> {
        let sql = format!(
            "SELECT t.{pk}, {scope}, to_jsonb(t)::text FROM {table} t WHERE t.{pk} = ANY($1)",
            pk = primary_key(table),
            scope = scope_expr(table),
            table = table.as_str(),
        );
        for (row_id, scope_id, json) in sqlx::query_as::<_, (i64, Option<i64>, String)>(&sql)
            .bind(ids)
            .fetch_all(&self.pool)
            .await?
        {
            rows.add_row(table, row_id, scope_id, &json)?;
        }

        match table {
            SyncTable::Item => {
                for (item_id, type_id) in sqlx::query_as::<_, (i64, i64)>(
                    "SELECT item_id, type_id FROM item_item_type_link WHERE item_id = ANY($1) ORDER BY item_id, type_id",
                )
                .bind(ids)
                .fetch_all(&self.pool)
                .await?
                {
                    rows.push_field(item_id, "types".into(), Value::from(type_id))?;
                }
                for (item_id, key, json) in sqlx::query_as::<_, (i64, String, String)>(&format!(
                    "SELECT item_id, key, {VALUE_JSON} FROM attribute WHERE item_id = ANY($1)"
                ))
                .bind(ids)
                .fetch_all(&self.pool)
                .await?
                {
                    rows.set_field(item_id, format!("attr:{key}"), strip_nulls(parse_json(&json)?))?;
                }
                for (item_id, key, json) in sqlx::query_as::<_, (i64, String, String)>(&format!(
                    "SELECT item_id, key, {VALUE_JSON} FROM attribute_list_value WHERE item_id = ANY($1) ORDER BY item_id, key, ordinal, alv_id"
                ))
                .bind(ids)
                .fetch_all(&self.pool)
                .await?
                {
                    rows.push_field(item_id, format!("attr:{key}"), strip_nulls(parse_json(&json)?))?;
                }
            }
            SyncTable::ItemType => {
                for (type_id, kind_id, default) in sqlx::query_as::<_, (i64, i64, Option<String>)>(
                    "SELECT item_type_id, attribute_kind_id, default_value::text FROM item_type_attribute_kind_link WHERE item_type_id = ANY($1) ORDER BY item_type_id, attribute_kind_id",
                )
                .bind(ids)
                .fetch_all(&self.pool)
                .await?
                {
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

impl RevisionRepo for RevisionPostgresRepo {
    fn begin(&self) -> Result<(), RepoError> {
        block(async {
            self.pool
                .begin_change_set("BEGIN")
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
            let ids: Vec<i64> = row_ids.iter().map(|id| i64::from(*id)).collect();
            let mut rows = Rows::default();
            self.snapshot_ids(table, &ids, &mut rows).await?;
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
                sqlx::query_scalar("SELECT nextval('revision_change_set_seq')")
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
                         WHERE revision_id = (SELECT MAX(revision_id) FROM revision WHERE tbl = $1 AND row_id = $2 AND field = $3)
                           AND session_open AND state = 'pending'
                           AND account_id = $4 AND device IS NOT DISTINCT FROM $5 AND rule_id IS NOT DISTINCT FROM $6
                           AND $7 - edited_at < $8",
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
                            sqlx::query("DELETE FROM revision WHERE revision_id = $1")
                                .bind(revision_id)
                                .execute(&self.pool)
                                .await?;
                        } else {
                            sqlx::query(
                                "UPDATE revision SET value_after = $1, edited_at = $2, change_set_id = $3 WHERE revision_id = $4",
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
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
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
                .bind(!lifecycle)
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
            let this_rows = (0..rows.len())
                .map(|i| format!("(tbl = ${} AND row_id = ${})", 5 + 2 * i, 6 + 2 * i))
                .collect::<Vec<_>>()
                .join(" OR ");
            let sql = format!(
                "UPDATE revision SET session_open = false
                 WHERE session_open AND account_id = $1 AND device IS NOT DISTINCT FROM $2 AND rule_id IS NOT DISTINCT FROM $3
                   AND (edited_at <= $4 OR NOT ({this_rows}))"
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
                    "UPDATE revision SET session_open = false WHERE session_open AND account_id = $1 AND tbl = $2 AND row_id = $3",
                )
                .bind(account_id)
                .bind(table.as_str())
                .bind(i64::from(row_id))
                .execute(&self.pool)
                .await?,
                None => sqlx::query(
                    "UPDATE revision SET session_open = false WHERE session_open AND account_id = $1",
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
                "SELECT {REVISION_COLUMNS} FROM revision WHERE tbl = $1 AND row_id = $2 ORDER BY revision_id"
            ))
            .bind(table.as_str())
            .bind(row_id)
            .fetch_all(&self.pool)
            .await?;
            rows.into_iter().map(to_revision).collect()
        })
    }
}
