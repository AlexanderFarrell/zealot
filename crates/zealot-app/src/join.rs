//! Joining a hub (Spec R19a, S6; Design §1 and §2).
//!
//! A standalone install numbered its rows itself, so its IDs mean nothing on
//! a hub. When it joins, it sends each scope as a snapshot; the hub gives
//! every row a new ID from its own counter and rewrites what points at
//! rows: link fields (`item_id`, types, kinds, item-valued attributes),
//! `#<id>` references in item bodies, and saved-view queries. Rule code is
//! not rewritten: rules whose code names an old ID are listed in Conflicts.
//! The device then rebuilds itself as a replica of the new scope and keeps
//! its history, renumbered the same way.

use std::collections::{HashMap, HashSet};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    repos::revision::SyncTable,
    sync::{SnapshotRow, WireScope},
};

/// A local user of the joining scope, and who they become on the hub.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JoinMember {
    /// Their ID on the joining device.
    pub account_id: i64,
    pub username: String,
    pub email: String,
    pub given_name: String,
    pub surname: String,
    /// `person`, `agent` or `rules`.
    pub kind: String,
    /// `owner`, `editor` or `viewer`.
    pub role: String,
    /// An existing hub user to map them to. Without one, a new hub user is
    /// made with their name (Design §2). The person signing in and the
    /// scope's rules user are mapped by the hub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_to: Option<String>,
}

/// One local scope uploading to a hub as a new scope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JoinRequest {
    pub name: String,
    /// The local user who is the person signing in.
    pub local_account_id: i64,
    pub members: Vec<JoinMember>,
    /// Every row, as a snapshot carries it (system types and kinds by name).
    pub rows: Vec<SnapshotRow>,
}

/// What the hub made of a joining scope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JoinResponse {
    pub scope: WireScope,
    /// Old row ID to new, for every row the hub took.
    pub ids: Vec<(i64, i64)>,
    /// Old local user to hub user.
    pub accounts: Vec<(i64, i64)>,
    /// Rules (new IDs) whose code names an old ID, for a person to check.
    pub flagged_rules: Vec<i64>,
}

/// Old row IDs to new ones, and what a field needs to be rewritten.
#[derive(Debug, Clone, Default)]
pub struct Remap {
    pub ids: HashMap<i64, i64>,
    /// Attribute keys whose values are items (Parent and item or list-of-item
    /// kinds), for saved-view filters.
    pub item_keys: HashSet<String>,
}

impl Remap {
    pub fn new(ids: HashMap<i64, i64>, item_keys: HashSet<String>) -> Self {
        Self { ids, item_keys }
    }

    pub fn id(&self, old: i64) -> Option<i64> {
        self.ids.get(&old).copied()
    }

    fn id_value(&self, value: &Value) -> Option<Value> {
        value.as_i64().and_then(|old| self.id(old)).map(Value::from)
    }

    /// One field of a row in wire form, renumbered. `None` empties it: the
    /// field pointed at a row the scope doesn't have.
    pub fn field(&self, table: SyncTable, field: &str, value: &Value) -> Option<Value> {
        match field {
            "item_id" | "related_item_id" => self.id_value(value),
            // System types and kinds are named on the wire and stay as they are.
            "types" => Some(Value::Array(
                value
                    .as_array()?
                    .iter()
                    .filter_map(|t| {
                        if t.is_object() {
                            Some(t.clone())
                        } else {
                            self.id_value(t)
                        }
                    })
                    .collect(),
            )),
            "kinds" => Some(Value::Array(
                value
                    .as_array()?
                    .iter()
                    .filter_map(|pair| {
                        let mut pair = pair.as_array()?.clone();
                        let kind = pair.first()?;
                        if !kind.is_object() {
                            pair[0] = self.id_value(kind)?;
                        }
                        Some(Value::Array(pair))
                    })
                    .collect(),
            )),
            "content" if table == SyncTable::Item => {
                let text = value.as_str()?;
                Some(Value::from(self.content(text)))
            }
            f if f.starts_with("attr:") => self.attribute(value),
            _ => Some(value.clone()),
        }
    }

    /// A stored attribute value: `{"item": id, ...}`, or a list of them.
    fn attribute(&self, value: &Value) -> Option<Value> {
        match value {
            Value::Array(list) => Some(Value::Array(
                list.iter().filter_map(|v| self.attribute(v)).collect(),
            )),
            Value::Object(map) => match map.get("item") {
                Some(item) if !item.is_null() => {
                    let mut map = map.clone();
                    map.insert("item".into(), self.id_value(item)?);
                    Some(Value::Object(map))
                }
                _ => Some(value.clone()),
            },
            other => Some(other.clone()),
        }
    }

    /// An item body: the saved-view block's query, then `#<id>` references.
    pub fn content(&self, text: &str) -> String {
        rewrite_hash_ids(&self.view_block(text), &self.ids)
    }

    /// Renumber the item IDs in a `zealot-view` block's query: `under`,
    /// `linked_from`, and filters on item-valued attributes.
    fn view_block(&self, text: &str) -> String {
        let mut out = Vec::new();
        let mut lines = text.split('\n').peekable();
        while let Some(line) = lines.next() {
            out.push(line.to_string());
            let trimmed = line.trim_start();
            if !trimmed.starts_with("```")
                || trimmed.trim_start_matches('`').trim() != "zealot-view"
            {
                continue;
            }
            let mut body = Vec::new();
            let mut closing = None;
            for inner in lines.by_ref() {
                if inner.trim().starts_with("```")
                    && inner.trim().trim_start_matches('`').is_empty()
                {
                    closing = Some(inner);
                    break;
                }
                body.push(inner);
            }
            let source = body.join("\n");
            let rewritten = serde_json::from_str::<Value>(&source)
                .ok()
                .and_then(|mut def| {
                    let query = def.get_mut("query")?;
                    self.view_query(query).then_some(def)
                })
                .and_then(|def| serde_json::to_string_pretty(&def).ok());
            out.push(rewritten.unwrap_or(source));
            if let Some(close) = closing {
                out.push(close.to_string());
            }
        }
        out.join("\n")
    }

    /// Rewrite a view query in place; whether anything changed.
    fn view_query(&self, query: &mut Value) -> bool {
        let mut changed = false;
        for key in ["under", "linked_from"] {
            if let Some(v) = query.get_mut(key) {
                changed |= self.id_in_place(v);
            }
        }
        let mut filter = |f: &mut Value| {
            let item_valued = f
                .get("key")
                .and_then(Value::as_str)
                .is_some_and(|k| self.item_keys.contains(k));
            if item_valued && let Some(v) = f.get_mut("value") {
                match v {
                    Value::Array(list) => {
                        for x in list {
                            changed |= self.id_in_place(x);
                        }
                    }
                    other => changed |= self.id_in_place(other),
                }
            }
        };
        if let Some(Value::Array(filters)) = query.get_mut("filters") {
            filters.iter_mut().for_each(&mut filter);
        }
        if let Some(Value::Array(groups)) = query.get_mut("any_of") {
            for group in groups {
                if let Value::Array(filters) = group {
                    filters.iter_mut().for_each(&mut filter);
                }
            }
        }
        changed
    }

    /// An ID given as a number or a numeric string; a title stays.
    fn id_in_place(&self, value: &mut Value) -> bool {
        let new = match value {
            Value::Number(n) => n.as_i64().and_then(|o| self.id(o)).map(Value::from),
            Value::String(s) => s
                .trim_start_matches('#')
                .parse::<i64>()
                .ok()
                .and_then(|o| self.id(o))
                .map(Value::from),
            _ => None,
        };
        match new {
            Some(n) => {
                *value = n;
                true
            }
            None => false,
        }
    }
}

fn hash_id() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    // `#123` not glued to a word, `&#123;` or `##`.
    RE.get_or_init(|| Regex::new(r"(^|[^\w&#])#(\d+)\b").expect("valid regex"))
}

/// Replace `#<old>` with `#<new>` for IDs in the map; other numbers stay.
pub fn rewrite_hash_ids(text: &str, ids: &HashMap<i64, i64>) -> String {
    hash_id()
        .replace_all(text, |c: &regex::Captures| {
            let old = &c[2];
            match old.parse::<i64>().ok().and_then(|o| ids.get(&o)) {
                Some(new) => format!("{}#{new}", &c[1]),
                None => c[0].to_string(),
            }
        })
        .into_owned()
}

/// Whether rule code names one of the old IDs as a whole number.
pub fn mentions_ids(text: &str, ids: &HashMap<i64, i64>) -> bool {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\b\d+\b").expect("valid regex"));
    re.find_iter(text)
        .filter_map(|m| m.as_str().parse::<i64>().ok())
        .any(|n| ids.contains_key(&n))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn remap() -> Remap {
        Remap::new(
            HashMap::from([(7, 40_007), (8, 40_008), (12, 40_012)]),
            HashSet::from(["Parent".to_string()]),
        )
    }

    #[test]
    fn hash_ids_rewrite_only_known_ids() {
        let ids = remap().ids;
        assert_eq!(
            rewrite_hash_ids("See #7 and #99, (#8). Issue#7 &#7; ##7 #7a", &ids),
            "See #40007 and #99, (#40008). Issue#7 &#7; ##7 #7a"
        );
        assert_eq!(
            rewrite_hash_ids("#12 at the start", &ids),
            "#40012 at the start"
        );
        assert_eq!(rewrite_hash_ids("# Heading 7", &ids), "# Heading 7");
    }

    #[test]
    fn link_fields_point_at_new_rows() {
        let r = remap();
        assert_eq!(
            r.field(SyncTable::Comment, "item_id", &json!(7)),
            Some(json!(40_007))
        );
        assert_eq!(r.field(SyncTable::Comment, "item_id", &json!(3)), None);
        assert_eq!(
            r.field(SyncTable::Item, "types", &json!([{"system": "Plan"}, 8])),
            Some(json!([{"system": "Plan"}, 40_008]))
        );
        assert_eq!(
            r.field(
                SyncTable::ItemType,
                "kinds",
                &json!([[{"system": "Status"}, "To Do"], [12, null]])
            ),
            Some(json!([[{"system": "Status"}, "To Do"], [40_012, null]]))
        );
        assert_eq!(
            r.field(
                SyncTable::Item,
                "attr:Parent",
                &json!([{"item": 7}, {"item": 3}])
            ),
            Some(json!([{"item": 40_007}]))
        );
        assert_eq!(
            r.field(SyncTable::Item, "attr:Status", &json!({"text": "Working"})),
            Some(json!({"text": "Working"}))
        );
        assert_eq!(
            r.field(SyncTable::Item, "title", &json!("#7")),
            Some(json!("#7"))
        );
    }

    #[test]
    fn saved_view_queries_are_renumbered() {
        let body = "Plans under #7.\n\n```zealot-view\n{\"query\": {\"under\": \"7\", \"filters\": [{\"key\": \"Parent\", \"op\": \"eq\", \"value\": 8}, {\"key\": \"Priority\", \"op\": \"eq\", \"value\": 7}]}}\n```\nend";
        let out = remap().content(body);
        assert!(out.starts_with("Plans under #40007.\n\n```zealot-view\n"));
        assert!(out.ends_with("\n```\nend"));
        let block = out
            .split("```zealot-view\n")
            .nth(1)
            .unwrap()
            .split("\n```")
            .next()
            .unwrap();
        let def: Value = serde_json::from_str(block).unwrap();
        assert_eq!(def["query"]["under"], json!(40_007));
        assert_eq!(def["query"]["filters"][0]["value"], json!(40_008));
        assert_eq!(
            def["query"]["filters"][1]["value"],
            json!(7),
            "not an item key"
        );
    }

    #[test]
    fn a_view_with_no_ids_is_left_as_written() {
        let body = "```zealot-view\n{ \"query\": { \"types\": [\"Plan\"] } }\n```";
        assert_eq!(remap().content(body), body);
    }

    #[test]
    fn rules_naming_old_ids_are_found() {
        let ids = remap().ids;
        assert!(mentions_ids("zealot.get_item(7)", &ids));
        assert!(!mentions_ids("for i in range(70): pass", &ids));
    }
}
