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
        SyncTable::MediaFile => "media_id",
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

/// Tables whose rows hang off an item by `item_id`.
pub const ITEM_CHILD_TABLES: [SyncTable; 4] = [
    SyncTable::Comment,
    SyncTable::TimeBlock,
    SyncTable::StatisticEntry,
    SyncTable::RepeatEntry,
];

/// The order to write fields back in, without `created`. A row coming back
/// clears `deleted` first and a row going away sets it last, so the type
/// count triggers see links change only on a live item.
pub fn write_order(fields: &[(String, Option<Value>)]) -> Vec<(String, Option<Value>)> {
    let mut first = Vec::new();
    let mut middle = Vec::new();
    let mut last = Vec::new();
    for (field, value) in fields {
        match field.as_str() {
            "created" => {}
            "deleted" if value.is_none() => first.push((field.clone(), None)),
            "deleted" => last.push((field.clone(), value.clone())),
            _ => middle.push((field.clone(), value.clone())),
        }
    }
    first.into_iter().chain(middle).chain(last).collect()
}

/// Synced columns holding a moment. SQLite stores Unix seconds, Postgres a
/// `timestamptz`; on the wire and in revisions both are Unix seconds, so a
/// hub and a replica on different engines agree.
pub const EPOCH_COLUMNS: [(SyncTable, &str); 2] = [
    (SyncTable::Comment, "time"),
    (SyncTable::StatisticEntry, "occurred_at"),
];

/// Unix seconds as the RFC 3339 text Postgres reads into a `timestamptz`.
/// Anything else (already text, null) passes through.
pub fn epoch_to_timestamp(value: Value) -> Value {
    match value.as_i64().and_then(|s| chrono::DateTime::from_timestamp(s, 0)) {
        Some(at) => Value::from(at.to_rfc3339()),
        None => value,
    }
}

/// A stored attribute value (`{"text": .., "int": ..}`) as the value columns
/// it came from.
pub fn value_columns(value: &Value) -> Map<String, Value> {
    let mut columns = Map::new();
    if let Value::Object(map) = value {
        for (short, column) in [
            ("text", "value_text"),
            ("num", "value_num"),
            ("int", "value_int"),
            ("date", "value_date"),
            ("item", "value_item_id"),
        ] {
            if let Some(v) = map.get(short) {
                columns.insert(column.to_string(), v.clone());
            }
        }
    }
    columns
}

/// A composite field the row's own columns don't hold.
pub enum FieldTarget<'a> {
    Column(&'a str),
    Types,
    Kinds,
    Attribute(&'a str),
}

pub fn field_target(table: SyncTable, field: &str) -> Result<FieldTarget<'_>, RepoError> {
    let bad = || RepoError::DatabaseError {
        err: format!("{table} has no writable field {field}"),
    };
    match (table, field) {
        (SyncTable::Item, "types") => Ok(FieldTarget::Types),
        (SyncTable::ItemType, "kinds") => Ok(FieldTarget::Kinds),
        (SyncTable::Item, f) if f.starts_with("attr:") => Ok(FieldTarget::Attribute(&f[5..])),
        (_, f) if is_field(table, f)
            && f.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') =>
        {
            Ok(FieldTarget::Column(f))
        }
        _ => Err(bad()),
    }
}

/// Revisions of the item and its child rows: the SQL condition, with the
/// item ID bound once per table (five times).
pub fn item_history_condition(mark: impl Fn(usize) -> String) -> String {
    let mut parts = vec![format!("(tbl = 'item' AND row_id = {})", mark(0))];
    for (i, table) in ITEM_CHILD_TABLES.iter().enumerate() {
        parts.push(format!(
            "(tbl = '{t}' AND row_id IN (SELECT {pk} FROM {t} WHERE item_id = {m}))",
            t = table.as_str(),
            pk = primary_key(*table),
            m = mark(i + 1),
        ));
    }
    parts.join(" OR ")
}
