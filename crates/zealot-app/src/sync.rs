//! Revisions on the wire between a replica and its hub (Design §1, §4).
//!
//! IDs mean the same row on every copy, with one exception: system item
//! types and attribute kinds (Plan, Statistic, Status...) came from
//! migrations that inserted them only if missing, so their IDs differ between
//! installs. On the wire they are named instead: a system type or kind ID
//! inside a `types` or `kinds` value becomes `{"system": "<name>"}`, and the
//! receiver turns the name back into its own ID. Scope-owned types and kinds
//! travel by ID like every other row.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::repos::{revision::Revision, sync::SystemRow};

/// One revision as it travels: the stored revision minus local bookkeeping
/// (its local ID and editing-session flag).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireRevision {
    pub change_set_id: i64,
    pub scope_id: i64,
    pub table: String,
    pub row_id: i64,
    pub field: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub account_id: Option<i64>,
    pub device: Option<String>,
    pub rule_id: Option<i64>,
    pub edited_at: i64,
    /// The hub sequence the edit was made on.
    pub base_seq: Option<i64>,
    /// The hub's number for it, once accepted.
    pub hub_seq: Option<i64>,
    /// The client that made it (Z-E17-013 R8). Older peers send none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WireError {
    /// The other side names a system type or kind this install doesn't have:
    /// the two run different versions.
    #[error("unknown system {what} {name:?}")]
    UnknownSystem { what: &'static str, name: String },
    #[error("malformed {field} value: {detail}")]
    Malformed { field: String, detail: String },
}

/// This install's system types and kinds, both ways.
#[derive(Debug, Clone, Default)]
pub struct SystemNames {
    type_names: HashMap<i64, String>,
    type_ids: HashMap<String, i64>,
    kind_names: HashMap<i64, String>,
    kind_ids: HashMap<String, i64>,
}

impl SystemNames {
    pub fn new(types: &[SystemRow], kinds: &[SystemRow]) -> Self {
        let mut names = Self::default();
        for row in types {
            names.type_names.insert(row.id, row.name.clone());
            names.type_ids.insert(row.name.clone(), row.id);
        }
        for row in kinds {
            names.kind_names.insert(row.id, row.name.clone());
            names.kind_ids.insert(row.name.clone(), row.id);
        }
        names
    }
}

#[derive(Clone, Copy)]
enum System {
    Type,
    Kind,
}

impl System {
    fn what(self) -> &'static str {
        match self {
            System::Type => "type",
            System::Kind => "kind",
        }
    }

    fn name(self, names: &SystemNames, id: i64) -> Option<&String> {
        match self {
            System::Type => names.type_names.get(&id),
            System::Kind => names.kind_names.get(&id),
        }
    }

    fn id(self, names: &SystemNames, name: &str) -> Option<i64> {
        match self {
            System::Type => names.type_ids.get(name).copied(),
            System::Kind => names.kind_ids.get(name).copied(),
        }
    }
}

fn malformed(field: &str, detail: impl Into<String>) -> WireError {
    WireError::Malformed {
        field: field.to_string(),
        detail: detail.into(),
    }
}

/// One type or kind reference, outgoing: a system ID becomes its name.
fn name_ref(
    field: &str,
    value: &Value,
    system: System,
    names: &SystemNames,
) -> Result<Value, WireError> {
    let id = value
        .as_i64()
        .ok_or_else(|| malformed(field, format!("expected an ID, got {value}")))?;
    Ok(match system.name(names, id) {
        Some(name) => json!({ "system": name }),
        None => value.clone(),
    })
}

/// One type or kind reference, incoming: a name becomes this install's ID.
fn id_ref(
    field: &str,
    value: &Value,
    system: System,
    names: &SystemNames,
) -> Result<Value, WireError> {
    match value {
        Value::Number(_) => Ok(value.clone()),
        Value::Object(map) => {
            let name = map.get("system").and_then(Value::as_str).ok_or_else(|| {
                malformed(field, format!("expected {{\"system\": name}}, got {value}"))
            })?;
            system
                .id(names, name)
                .map(Value::from)
                .ok_or_else(|| WireError::UnknownSystem {
                    what: system.what(),
                    name: name.to_string(),
                })
        }
        other => Err(malformed(
            field,
            format!("expected an ID or a name, got {other}"),
        )),
    }
}

type MapRef = fn(&str, &Value, System, &SystemNames) -> Result<Value, WireError>;

/// Apply `map` to every type or kind reference in a field's value. `types`
/// is a list of type IDs; `kinds` a list of `[kind ID, default]` pairs.
/// Other fields hold no type or kind IDs.
fn map_value(
    field: &str,
    value: &Value,
    names: &SystemNames,
    map: MapRef,
) -> Result<Value, WireError> {
    let list = |value: &Value| {
        value
            .as_array()
            .cloned()
            .ok_or_else(|| malformed(field, format!("expected a list, got {value}")))
    };
    match field {
        "types" => Ok(Value::Array(
            list(value)?
                .iter()
                .map(|id| map(field, id, System::Type, names))
                .collect::<Result<_, _>>()?,
        )),
        "kinds" => Ok(Value::Array(
            list(value)?
                .into_iter()
                .map(|pair| {
                    let mut pair = list(&pair)?;
                    let kind = pair
                        .first_mut()
                        .ok_or_else(|| malformed(field, "empty kind pair"))?;
                    *kind = map(field, kind, System::Kind, names)?;
                    Ok(Value::Array(pair))
                })
                .collect::<Result<_, WireError>>()?,
        )),
        _ => Ok(value.clone()),
    }
}

fn map_field(
    field: &str,
    value: Option<&Value>,
    names: &SystemNames,
    map: MapRef,
) -> Result<Option<Value>, WireError> {
    value.map(|v| map_value(field, v, names, map)).transpose()
}

/// A stored revision as it goes on the wire, system types and kinds named.
pub fn to_wire(rev: &Revision, names: &SystemNames) -> Result<WireRevision, WireError> {
    Ok(WireRevision {
        change_set_id: rev.change_set_id,
        scope_id: i64::from(rev.scope_id),
        table: rev.table.clone(),
        row_id: rev.row_id,
        field: rev.field.clone(),
        before: map_field(&rev.field, rev.before.as_ref(), names, name_ref)?,
        after: map_field(&rev.field, rev.after.as_ref(), names, name_ref)?,
        account_id: rev.account_id.map(i64::from),
        device: rev.device.clone(),
        rule_id: rev.rule_id,
        edited_at: rev.edited_at,
        base_seq: rev.base_seq,
        hub_seq: rev.hub_seq,
        client: rev.client.clone(),
    })
}

/// A revision off the wire, with system names turned into this install's
/// IDs.
pub fn from_wire(wire: WireRevision, names: &SystemNames) -> Result<WireRevision, WireError> {
    Ok(WireRevision {
        before: map_field(&wire.field, wire.before.as_ref(), names, id_ref)?,
        after: map_field(&wire.field, wire.after.as_ref(), names, id_ref)?,
        ..wire
    })
}

/// One change set as a replica pushes it: one action by one user on one
/// device, landing or failing together (Design §4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireChangeSet {
    /// The replica's own number for it, echoed back in the result.
    pub change_set_id: i64,
    pub account_id: i64,
    pub device: Option<String>,
    /// When the edit was made, by the device's clock (ms since the epoch).
    pub edited_at: i64,
    pub revisions: Vec<WireRevision>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushRequest {
    pub change_sets: Vec<WireChangeSet>,
}

/// How the hub took a pushed change set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeSetOutcome {
    /// Applied, field by field per [`FieldOutcome`].
    Accepted,
    /// Refused for role or schema, and kept on the hub as rejected (R16).
    Rejected,
    /// Not the pushing key's user: not stored; the replica keeps it pending.
    Refused,
}

/// How the hub took one field of an accepted change set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldOutcome {
    /// The pushed value landed as it was.
    Accepted,
    /// Merged with another edit of the body; the hub holds the merge.
    Merged,
    /// A later edit of the field won; the pushed value is kept as lost.
    Lost,
    /// Its change set was rejected.
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldResult {
    pub table: String,
    pub row_id: i64,
    pub field: String,
    pub outcome: FieldOutcome,
    /// The hub's number for the revision holding the field's new value.
    pub hub_seq: Option<i64>,
    /// The field's value on the hub afterwards, system names on the wire,
    /// for the replica to take when it differs from what it pushed.
    pub value: Option<Value>,
    /// Whether the row exists on the hub afterwards.
    pub row_exists: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushResult {
    pub change_set_id: i64,
    pub outcome: ChangeSetOutcome,
    pub reason: Option<String>,
    pub fields: Vec<FieldResult>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushResponse {
    pub results: Vec<PushResult>,
}

/// Accepted revisions of one scope after a sequence number, in hub order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PullPage {
    pub scope_id: i64,
    pub revisions: Vec<WireRevision>,
    /// The scope's sequence on the hub when the page was read.
    pub seq: i64,
    /// The scope's users now, so a replica knows every author it pulls
    /// (Z-E17-007). Older hubs send none.
    #[serde(default)]
    pub members: Vec<WireMember>,
}

/// A user of a scope, as a replica needs it: who they are, never their
/// password or keys.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireMember {
    pub account_id: i64,
    pub username: String,
    pub email: String,
    pub given_name: String,
    pub surname: String,
    /// `person`, `agent` or `rules`.
    pub kind: String,
    /// `owner`, `editor` or `viewer`.
    pub role: String,
}

/// A scope the caller belongs to on the hub.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireScope {
    pub scope_id: i64,
    pub name: String,
    pub role: String,
    /// On a promoted hub: the scope's sequence when it was promoted. A
    /// device that pulled further from the dead hub re-sends what it pulled
    /// past this (Spec R19, S4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promoted_seq: Option<i64>,
}

/// ID ranges the dead hub issued to a device, claimed on the promoted hub.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimRequest {
    /// `[start, end)` pairs.
    pub ranges: Vec<(i64, i64)>,
}

/// One row as a snapshot carries it: every synced field, system types and
/// kinds by name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotRow {
    pub table: String,
    pub row_id: i64,
    pub fields: serde_json::Map<String, Value>,
    /// An item's created and updated times, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub times: Option<(i64, i64)>,
}

/// Everything in one scope, for a new replica (Design §4 bootstrap): its
/// users, its rows, deleted ones included, and the hub sequence they stand
/// at. Revisions after `seq` come by pull.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScopeSnapshot {
    pub scope: WireScope,
    pub seq: i64,
    pub members: Vec<WireMember>,
    pub rows: Vec<SnapshotRow>,
}

/// A system type or kind reference in a field value, outgoing.
pub fn value_to_wire(
    field: &str,
    value: Option<&Value>,
    names: &SystemNames,
) -> Result<Option<Value>, WireError> {
    map_field(field, value, names, name_ref)
}

/// A system type or kind reference in a field value, incoming.
pub fn value_from_wire(
    field: &str,
    value: Option<&Value>,
    names: &SystemNames,
) -> Result<Option<Value>, WireError> {
    map_field(field, value, names, id_ref)
}

#[cfg(test)]
mod tests {
    use super::*;
    use zealot_domain::common::id::Id;

    fn row(id: i64, name: &str) -> SystemRow {
        SystemRow {
            id,
            name: name.into(),
        }
    }

    fn revision(field: &str, before: Option<Value>, after: Option<Value>) -> Revision {
        Revision {
            revision_id: 1,
            change_set_id: 7,
            scope_id: Id::try_from(1).unwrap(),
            table: "item".into(),
            row_id: 40_001,
            field: field.into(),
            before,
            after,
            account_id: Some(Id::try_from(1).unwrap()),
            device: Some("laptop".into()),
            rule_id: None,
            edited_at: 1_000,
            state: "pending".into(),
            session_open: false,
            base_seq: Some(4),
            hub_seq: None,
            client: Some("cli".into()),
        }
    }

    // Two installs whose migrations gave Plan and Status different IDs.
    fn laptop() -> SystemNames {
        SystemNames::new(
            &[row(9, "Plan"), row(12, "Statistic")],
            &[row(3, "Status"), row(5, "Date")],
        )
    }

    fn hub() -> SystemNames {
        SystemNames::new(
            &[row(14, "Plan"), row(9, "Statistic")],
            &[row(6, "Status"), row(5, "Date")],
        )
    }

    #[test]
    fn system_types_travel_by_name_and_land_on_local_ids() {
        // Item has system Plan (9 here) and scope type 40_000.
        let rev = revision("types", Some(json!([40_000])), Some(json!([9, 40_000])));
        let wire = to_wire(&rev, &laptop()).unwrap();
        assert_eq!(wire.after, Some(json!([{ "system": "Plan" }, 40_000])));
        assert_eq!(wire.before, Some(json!([40_000])));

        let text = serde_json::to_string(&wire).unwrap();
        let landed = from_wire(serde_json::from_str(&text).unwrap(), &hub()).unwrap();
        assert_eq!(landed.after, Some(json!([14, 40_000])));
    }

    #[test]
    fn system_kinds_in_a_type_travel_by_name() {
        let mut rev = revision("kinds", None, Some(json!([[3, "To Do"], [40_002, null]])));
        rev.table = "item_type".into();
        let wire = to_wire(&rev, &laptop()).unwrap();
        assert_eq!(
            wire.after,
            Some(json!([[{ "system": "Status" }, "To Do"], [40_002, null]]))
        );
        let landed = from_wire(wire, &hub()).unwrap();
        assert_eq!(landed.after, Some(json!([[6, "To Do"], [40_002, null]])));
    }

    #[test]
    fn other_fields_pass_through() {
        let rev = revision("attr:Parent", None, Some(json!([{ "item": 9 }])));
        let wire = to_wire(&rev, &laptop()).unwrap();
        assert_eq!(wire.after, rev.after);
        assert_eq!(from_wire(wire, &hub()).unwrap().after, rev.after);
    }

    #[test]
    fn unknown_system_name_is_refused() {
        let rev = revision("types", None, Some(json!([12])));
        let wire = to_wire(&rev, &laptop()).unwrap();
        let older = SystemNames::new(&[row(14, "Plan")], &[]);
        assert_eq!(
            from_wire(wire, &older),
            Err(WireError::UnknownSystem {
                what: "type",
                name: "Statistic".into()
            })
        );
    }
}
