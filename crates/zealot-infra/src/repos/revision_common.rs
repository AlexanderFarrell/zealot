//! What the SQLite and Postgres revision repos share: which columns of each
//! synced table are fields, and how raw rows become field maps.

use std::collections::HashMap;

use serde_json::{Map, Value};
use zealot_app::repos::{
    common::RepoError,
    revision::{Fields, RowSnapshot, SyncTable},
};
use zealot_domain::common::id::Id;

/// Columns that are not synced fields: the row's own ID, ownership, and
/// timestamps the database keeps for itself. A rule's last run, error and
/// output are written only by the runner and stay local (Design §6).
pub const NOT_FIELDS: [&str; 10] = [
    "account_id",
    "scope_id",
    "created_at",
    "updated_at",
    "created_on",
    "last_updated",
    "last_run_at",
    "last_error",
    "last_output",
    "is_system",
];

pub fn primary_key(table: SyncTable) -> &'static str {
    match table {
        SyncTable::Item => "item_id",
        SyncTable::Comment => "comment_id",
        SyncTable::TimeBlock => "block_id",
        SyncTable::StatisticEntry => "statistic_entry_id",
        SyncTable::RepeatEntry => "repeat_id",
        SyncTable::ItemType => "type_id",
        SyncTable::AttributeKind => "kind_id",
        SyncTable::Rule => "rule_id",
    }
}

/// SQL for the row's scope: its own column, or its item's.
pub fn scope_expr(table: SyncTable) -> &'static str {
    match table {
        SyncTable::Comment | SyncTable::RepeatEntry => {
            "(SELECT si.scope_id FROM item si WHERE si.item_id = t.item_id)"
        }
        _ => "t.scope_id",
    }
}

pub fn is_field(table: SyncTable, column: &str) -> bool {
    column != primary_key(table) && !NOT_FIELDS.contains(&column)
}

/// Drop JSON nulls from an object: an empty field is an absent field.
pub fn strip_nulls(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k, strip_nulls(v)))
                .collect::<Map<_, _>>(),
        ),
        other => other,
    }
}

pub fn parse_json(text: &str) -> Result<Value, RepoError> {
    serde_json::from_str(text).map_err(|e| RepoError::DatabaseError {
        err: format!("bad JSON in snapshot: {e}"),
    })
}

pub fn to_id(id: i64) -> Result<Id, RepoError> {
    Id::try_from(id).map_err(|e| RepoError::DatabaseError { err: e.to_string() })
}

/// Raw rows for one table, before composite fields are added.
#[derive(Default)]
pub struct Rows {
    pub rows: HashMap<Id, RowSnapshot>,
}

impl Rows {
    /// Add a base row from its JSON object of columns.
    pub fn add_row(
        &mut self,
        table: SyncTable,
        row_id: i64,
        scope_id: Option<i64>,
        columns: &str,
    ) -> Result<(), RepoError> {
        // System types and kinds have no scope; they don't sync.
        let Some(scope_id) = scope_id else {
            return Ok(());
        };
        let Value::Object(columns) = parse_json(columns)? else {
            return Err(RepoError::DatabaseError {
                err: "snapshot row is not an object".into(),
            });
        };
        let fields: Fields = columns
            .into_iter()
            .filter(|(column, value)| is_field(table, column) && !value.is_null())
            .collect();
        self.rows.insert(
            to_id(row_id)?,
            RowSnapshot {
                scope_id: to_id(scope_id)?,
                fields,
            },
        );
        Ok(())
    }

    /// Set a composite field (`types`, `kinds`, `attr:<key>`) on a row
    /// already present.
    pub fn set_field(&mut self, row_id: i64, field: String, value: Value) -> Result<(), RepoError> {
        if let Some(row) = self.rows.get_mut(&to_id(row_id)?) {
            row.fields.insert(field, value);
        }
        Ok(())
    }

    /// Append to a list-valued composite field.
    pub fn push_field(&mut self, row_id: i64, field: String, value: Value) -> Result<(), RepoError> {
        if let Some(row) = self.rows.get_mut(&to_id(row_id)?) {
            let entry = row
                .fields
                .entry(field)
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(list) = entry {
                list.push(value);
            }
        }
        Ok(())
    }
}

/// Whether a stored JSON value equals a draft value (both may be empty).
pub fn same_value(stored: Option<&str>, value: Option<&Value>) -> bool {
    match (stored, value) {
        (None, None) => true,
        (Some(text), Some(value)) => serde_json::from_str::<Value>(text).ok().as_ref() == Some(value),
        _ => false,
    }
}

pub fn json_text(value: Option<&Value>) -> Option<String> {
    value.map(|v| v.to_string())
}
