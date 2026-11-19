//! `zealot sync`, `zealot conflicts` (Z-E17-006).

use anyhow::Result;
use serde_json::Value;

use crate::commands::history::{local_time, short};
use crate::context::Ctx;
use crate::output::{bold, cyan, dim, green, print_json, red, yellow};

pub async fn run(ctx: &Ctx) -> Result<()> {
    let report = ctx.client.sync_now().await?;
    if ctx.json {
        return print_json(&report);
    }
    let n = |key: &str| report[key].as_u64().unwrap_or(0);
    println!(
        "Pushed {} change sets: {} accepted, {} merged, {} lost, {} rejected.",
        n("pushed"),
        green(&n("accepted").to_string()),
        n("merged"),
        yellow(&n("lost").to_string()),
        red(&n("rejected").to_string()),
    );
    println!("Pulled {} changes.", n("pulled"));
    if n("kept_local") > 0 {
        println!(
            "{}",
            dim(&format!(
                "{} pulled fields kept the local edit; it goes up next sync.",
                n("kept_local")
            ))
        );
    }
    if n("held") > 0 {
        let users: Vec<String> = report["held_users"]
            .as_array()
            .into_iter()
            .flatten()
            .map(Value::to_string)
            .collect();
        println!(
            "{}",
            yellow(&format!(
                "{} change sets held: no hub key for user {} (ZEALOT_HUB_KEYS).",
                n("held"),
                users.join(", ")
            ))
        );
    }
    if n("lost") + n("rejected") > 0 {
        println!("{}", dim("See them with `zealot conflicts`."));
    }
    Ok(())
}

pub async fn conflicts(ctx: &Ctx, limit: usize) -> Result<()> {
    let list = ctx.client.sync_conflicts(limit).await?;
    if ctx.json {
        return print_json(&list);
    }
    let entries = list["entries"].as_array().cloned().unwrap_or_default();
    if entries.is_empty() {
        println!("{}", dim("No conflicts."));
        return Ok(());
    }
    for e in &entries {
        let state = match e["state"].as_str() {
            Some("rejected") => red("rejected by hub"),
            _ => yellow("lost"),
        };
        let item = match (e["item_id"].as_i64(), e["item_title"].as_str()) {
            (Some(id), Some(title)) => format!("#{id} {title}"),
            (Some(id), None) => format!("#{id}"),
            _ => format!(
                "{} {}",
                e["table"].as_str().unwrap_or_default(),
                e["row_id"]
            ),
        };
        let row = if e["table"] == "item" {
            String::new()
        } else {
            format!(
                "{} {} ",
                e["table"].as_str().unwrap_or_default(),
                e["row_id"]
            )
        };
        let mut by = e["user"].as_str().unwrap_or("unknown").to_string();
        if let Some(device) = e["device"].as_str() {
            by.push_str(&format!(" on {device}"));
        }
        println!(
            "{} {} {} {}",
            dim(&local_time(e["edited_at"].as_i64().unwrap_or_default())),
            state,
            bold(&item),
            dim(&by)
        );
        println!(
            "  {} {}{}: {} {} now {}",
            cyan(&format!("r{}", e["revision_id"])),
            row,
            yellow(e["field"].as_str().unwrap_or_default()),
            short(&e["after"]),
            dim("·"),
            short(&e["current"]),
        );
    }
    println!(
        "{}",
        dim("A lost or rejected value is kept here; to use it, copy it back into the item.")
    );
    Ok(())
}
