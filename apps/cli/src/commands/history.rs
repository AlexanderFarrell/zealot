//! `zealot history`, `zealot restore`, `zealot rollback` (Z-E17-003).

use anyhow::{Result, anyhow};
use serde_json::Value;
use zealot_client::api::history::parse_since_local;

use crate::args::ItemRef;
use crate::context::Ctx;
use crate::output::{bold, cyan, dim, green, print_json, red, yellow};

pub(crate) fn local_time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

/// A field value on one line, cut to fit.
pub(crate) fn short(value: &Value) -> String {
    let text = match value {
        Value::Null => return dim("∅"),
        Value::String(s) => s.replace('\n', "⏎ "),
        other => other.to_string(),
    };
    if text.chars().count() > 60 {
        format!("{}…", text.chars().take(60).collect::<String>())
    } else {
        text
    }
}

pub async fn show(ctx: &Ctx, item: &ItemRef, limit: usize) -> Result<()> {
    let item_id = match item {
        ItemRef::Id(id) => *id,
        ItemRef::Title(_) => ctx.resolve_item(item).await?.item_id,
    };
    let history = ctx.client.item_history(item_id).await?;
    if ctx.json {
        return print_json(&history);
    }
    let entries = history["entries"].as_array().cloned().unwrap_or_default();
    if entries.is_empty() {
        println!("{}", dim("No history."));
        return Ok(());
    }
    for entry in entries.iter().take(limit) {
        let who = entry["username"].as_str().unwrap_or("unknown");
        let mut rule = entry["rule_id"]
            .as_i64()
            .map(|r| format!(" via rule #{r}"))
            .unwrap_or_default();
        if let Some(device) = entry["device"].as_str() {
            rule.push_str(&format!(" on {device}"));
        }
        println!(
            "{} {}{}",
            dim(&local_time(entry["edited_at"].as_i64().unwrap_or_default())),
            bold(who),
            dim(&rule)
        );
        for change in entry["changes"].as_array().into_iter().flatten() {
            let field = change["field"].as_str().unwrap_or_default();
            let row = if change["table"] == "item" {
                String::new()
            } else {
                format!("{} {} ", change["table"].as_str().unwrap_or_default(), change["row_id"])
            };
            let what = match field {
                "created" => green("created"),
                "deleted" if change["after"].is_null() => green("restored"),
                "deleted" => red("deleted"),
                _ => format!(
                    "{}: {} → {}",
                    yellow(field),
                    short(&change["before"]),
                    short(&change["after"])
                ),
            };
            println!(
                "  {} {}{}",
                cyan(&format!("r{}", change["revision_id"])),
                dim(&row),
                what
            );
        }
    }
    if entries.len() > limit {
        println!("{}", dim(&format!("… {} older (use -n)", entries.len() - limit)));
    }
    println!(
        "{}",
        dim("Restore: zealot restore <r> (whole version) or --field (that field only)")
    );
    Ok(())
}

pub async fn restore(ctx: &Ctx, revision: i64, field: bool) -> Result<()> {
    let mode = if field { "field" } else { "version" };
    let result = ctx.client.restore_revision(revision, mode).await?;
    if ctx.json {
        return print_json(&result);
    }
    let fields: Vec<&str> = result["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if fields.is_empty() {
        println!("{}", dim("Nothing to restore: it already matches."));
    } else {
        println!("{} {}", green("Restored"), fields.join(", "));
    }
    Ok(())
}

pub async fn rollback(ctx: &Ctx, user: &str, since: &str, apply: bool) -> Result<()> {
    let since_ms = parse_since_local(since).map_err(|e| anyhow!(e))?.to_string();
    let plan = if apply {
        ctx.client.rollback_apply(user, &since_ms).await?
    } else {
        ctx.client.rollback_preview(user, &since_ms).await?
    };
    if ctx.json {
        return print_json(&plan);
    }
    for row in plan["rows"].as_array().into_iter().flatten() {
        let status = match row["status"].as_str().unwrap_or_default() {
            "restored" => green("restore"),
            "partial" => yellow("partial"),
            _ => dim("skip"),
        };
        let restored: Vec<&str> = row["restored"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let kept: Vec<String> = row["kept"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|k| {
                format!(
                    "{} (by {})",
                    k["field"].as_str().unwrap_or_default(),
                    k["by"].as_str().unwrap_or("someone")
                )
            })
            .collect();
        let mut line = format!(
            "{:8} {} {}",
            status,
            cyan(&format!("{} {}", row["table"].as_str().unwrap_or_default(), row["row_id"])),
            bold(row["label"].as_str().unwrap_or_default())
        );
        if !restored.is_empty() {
            line.push_str(&format!("  ← {}", restored.join(", ")));
        }
        if !kept.is_empty() {
            line.push_str(&dim(&format!("  kept: {}", kept.join(", "))));
        }
        println!("{line}");
    }
    println!(
        "{} {} restored, {} partly, {} skipped",
        bold(if apply { "Rolled back:" } else { "Preview:" }),
        plan["restored"],
        plan["partial"],
        plan["skipped"]
    );
    if !apply {
        println!("{}", dim("Nothing changed. Add --apply to run it."));
    }
    Ok(())
}
