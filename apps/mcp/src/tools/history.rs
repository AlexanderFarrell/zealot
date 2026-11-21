//! Item history, restore, and rollback by user (Z-E17-003).

use rmcp::{ErrorData as McpError, handler::server::wrapper::Parameters, model::CallToolResult};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use zealot_client::api::history::parse_since_local;

use crate::{
    output,
    tools::{ZealotServer, err_ctx},
};

/// Long values (bodies) are cut in history output; restore still uses the
/// whole stored value.
const VALUE_PREVIEW_CHARS: usize = 160;

fn preview(value: &Value) -> Value {
    match value {
        Value::String(s) if s.chars().count() > VALUE_PREVIEW_CHARS => {
            let cut: String = s.chars().take(VALUE_PREVIEW_CHARS).collect();
            Value::String(format!("{cut}… ({} chars)", s.chars().count()))
        }
        other => other.clone(),
    }
}

fn local_time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

fn compact_history(raw: &Value, limit: usize) -> Value {
    let entries = raw["entries"].as_array().cloned().unwrap_or_default();
    let total = entries.len();
    let rows: Vec<Value> = entries
        .into_iter()
        .take(limit)
        .map(|e| {
            let changes: Vec<Value> = e["changes"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|c| {
                    let mut row = json!({
                        "revision_id": c["revision_id"],
                        "field": c["field"],
                        "before": preview(&c["before"]),
                        "after": preview(&c["after"]),
                    });
                    if c["table"] != "item" {
                        row["table"] = c["table"].clone();
                        row["row_id"] = c["row_id"].clone();
                    }
                    row
                })
                .collect();
            json!({
                "when": local_time(e["edited_at"].as_i64().unwrap_or_default()),
                "user": e["username"],
                "rule_id": e["rule_id"],
                "changes": changes,
            })
        })
        .collect();
    json!({ "item_id": raw["item_id"], "total": total, "entries": rows })
}

fn compact_plan(raw: &Value) -> Value {
    let rows: Vec<Value> = raw["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|r| {
            let mut row = json!({
                "table": r["table"],
                "row_id": r["row_id"],
                "label": r["label"],
                "status": r["status"],
                "restored": r["restored"],
            });
            if r["table"] != "item" {
                row["item_id"] = r["item_id"].clone();
            }
            if r["kept"].as_array().is_some_and(|k| !k.is_empty()) {
                row["kept"] = r["kept"].clone();
            }
            row
        })
        .collect();
    json!({
        "user": raw["user"],
        "since": local_time(raw["since"].as_i64().unwrap_or_default()),
        "applied": raw["applied"],
        "restored": raw["restored"],
        "partial": raw["partial"],
        "skipped": raw["skipped"],
        "rows": rows,
    })
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ItemHistoryParams {
    /// Item ID or exact title. A deleted item is found by ID only.
    pub item: String,
    /// Most recent change sets to return (default 30).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RestoreRevisionParams {
    /// A `revision_id` from `item_history`.
    pub revision_id: i64,
    /// `version`: put the whole row back as it was right after that change
    /// (this also restores a deleted item). `field`: put only that field back
    /// as it was before that change (on a `created` revision, deletes the row).
    pub mode: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RollbackParams {
    /// Username whose changes to undo, e.g. `codex`.
    pub user: String,
    /// Undo changes made at or after this time: `YYYY-MM-DD HH:MM`,
    /// `YYYY-MM-DD`, `HH:MM` (today), all local time, or RFC 3339.
    pub since: String,
}

impl RollbackParams {
    fn since_ms(&self) -> Result<String, McpError> {
        parse_since_local(&self.since)
            .map(|ms| ms.to_string())
            .map_err(|e| McpError::invalid_params(e, None))
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SyncConflictsParams {
    /// Most recent to return (default 50).
    pub limit: Option<usize>,
}

fn compact_conflicts(raw: &Value) -> Value {
    let rows: Vec<Value> = raw["entries"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|e| {
            let mut row = json!({
                "revision_id": e["revision_id"],
                "state": e["state"],
                "item_id": e["item_id"],
                "item_title": e["item_title"],
                "field": e["field"],
                "value": preview(&e["after"]),
                "now": preview(&e["current"]),
                "user": e["user"],
                "device": e["device"],
                "when": local_time(e["edited_at"].as_i64().unwrap_or_default()),
            });
            if e["table"] != "item" {
                row["table"] = e["table"].clone();
                row["row_id"] = e["row_id"].clone();
            }
            row
        })
        .collect();
    json!({ "conflicts": rows })
}

#[rmcp::tool_router(router = history_tool_router, vis = "pub")]
impl ZealotServer {
    #[rmcp::tool(
        description = "An item's history, newest change first: each entry is one save (who, when, rule if any) with its field changes (`title`, `content`, `attr:<key>`, `types`, `created`, `deleted`, ...) as before/after values; long values are cut. Includes the item's comments, time blocks, statistic and repeat entries (those rows carry `table` and `row_id`). Use a change's `revision_id` with `restore_revision`."
    )]
    pub async fn item_history(
        &self,
        Parameters(p): Parameters<ItemHistoryParams>,
    ) -> Result<CallToolResult, McpError> {
        let id = self.resolve_item_id(&p.item).await?;
        let raw = self
            .client
            .item_history(id)
            .await
            .map_err(|e| err_ctx(&format!("history of item #{id}"), e))?;
        Ok(output::json_result(&compact_history(&raw, p.limit.unwrap_or(30))))
    }

    #[rmcp::tool(
        description = "Edits that didn't land, newest first: `lost` (a later edit of the same field won, Sync v2) or `rejected` (the hub refused the change, e.g. a viewer's edit). Each has the value that didn't land (`value`), what the field holds now (`now`), who, on which device, and when. Read-only; long values are cut."
    )]
    pub async fn sync_conflicts(
        &self,
        Parameters(p): Parameters<SyncConflictsParams>,
    ) -> Result<CallToolResult, McpError> {
        let raw = self
            .client
            .sync_conflicts(p.limit.unwrap_or(50))
            .await
            .map_err(|e| err_ctx("conflicts", e))?;
        Ok(output::json_result(&compact_conflicts(&raw)))
    }

    #[rmcp::tool(
        description = "Restore from one revision in an item's history. mode `version` puts the whole row back as it was right after that change (restoring a deleted item too); mode `field` puts only that field back as it was before that change. The restore is a new change by you; nothing in history is rewritten. Replies with the fields written (empty when nothing differed). Obtain explicit authority before restoring real items."
    )]
    pub async fn restore_revision(
        &self,
        Parameters(p): Parameters<RestoreRevisionParams>,
    ) -> Result<CallToolResult, McpError> {
        let result = self
            .client
            .restore_revision(p.revision_id, &p.mode)
            .await
            .map_err(|e| err_ctx(&format!("revision {}", p.revision_id), e))?;
        Ok(output::json_result(&result))
    }

    #[rmcp::tool(
        description = "Preview undoing everything a user changed since a time, in scopes you can edit. Nothing changes. Each row is restored, partial (some fields stay because someone else changed them later, listed under `kept`), or skipped. `restored: [\"created\"]` means a row the user created would be deleted; `restored: [\"deleted\"]` means a row they deleted would come back. Always preview and show the result before `rollback_apply`."
    )]
    pub async fn rollback_preview(
        &self,
        Parameters(p): Parameters<RollbackParams>,
    ) -> Result<CallToolResult, McpError> {
        let raw = self
            .client
            .rollback_preview(&p.user, &p.since_ms()?)
            .await
            .map_err(|e| err_ctx(&format!("rollback of {}", p.user), e))?;
        Ok(output::json_result(&compact_plan(&raw)))
    }

    #[rmcp::tool(
        description = "Undo everything a user changed since a time, as `rollback_preview` describes, in one change recorded as you. Fields someone else changed later stay. Run `rollback_preview` first and obtain explicit authority; the rollback itself can be undone from history."
    )]
    pub async fn rollback_apply(
        &self,
        Parameters(p): Parameters<RollbackParams>,
    ) -> Result<CallToolResult, McpError> {
        let raw = self
            .client
            .rollback_apply(&p.user, &p.since_ms()?)
            .await
            .map_err(|e| err_ctx(&format!("rollback of {}", p.user), e))?;
        Ok(output::json_result(&compact_plan(&raw)))
    }
}
