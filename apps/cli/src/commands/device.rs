//! `zealot agent` and `zealot device` (Z-E17-004): agent users and keys, one
//! per user per device.

use anyhow::{Result, anyhow};

use crate::cli::{AgentCmd, DeviceCmd};
use crate::context::Ctx;
use crate::output::{bold, dim, green, print_json, yellow};

pub async fn agent(ctx: &Ctx, cmd: AgentCmd) -> Result<()> {
    match cmd {
        AgentCmd::Ls => {
            let agents = ctx.client.list_agents().await?;
            if ctx.json {
                return print_json(&agents);
            }
            if agents.is_empty() {
                println!(
                    "{}",
                    dim("No agents. Add one with `zealot agent add <name>`.")
                );
            }
            for a in agents {
                println!(
                    "{} {}",
                    bold(&a.username),
                    dim(&format!("#{}", a.account_id))
                );
            }
            Ok(())
        }
        AgentCmd::Add { name } => {
            let agent = ctx.client.create_agent(&name).await?;
            if ctx.json {
                return print_json(&agent);
            }
            println!("{} Added agent {}", green("✔"), bold(&agent.username));
            println!(
                "{}",
                dim(&format!(
                    "Give it a key: zealot device issue <device> --user {}",
                    agent.username
                ))
            );
            Ok(())
        }
    }
}

pub async fn run(ctx: &Ctx, cmd: DeviceCmd) -> Result<()> {
    match cmd {
        DeviceCmd::Ls => {
            let keys = ctx.client.list_devices().await?;
            if ctx.json {
                return print_json(&keys);
            }
            for k in keys {
                let kind = if k.user_kind == "person" {
                    String::new()
                } else {
                    format!(" ({})", k.user_kind)
                };
                println!(
                    "{:>5}  {}{}  {}  {}",
                    dim(&format!("#{}", k.api_key_id)),
                    bold(&k.username),
                    dim(&kind),
                    k.device,
                    dim(&format!(
                        "created {} · last used {}",
                        k.created_at,
                        k.last_used_at.as_deref().unwrap_or("never")
                    )),
                );
            }
            Ok(())
        }
        DeviceCmd::Issue { device, user } => {
            let user_id = match user {
                None => None,
                Some(name) => {
                    let agents = ctx.client.list_agents().await?;
                    let agent = agents
                        .into_iter()
                        .find(|a| a.username == name)
                        .ok_or_else(|| anyhow!("no agent named {name} in your scopes"))?;
                    Some(agent.account_id)
                }
            };
            let issued = ctx.client.issue_device_key(user_id, &device).await?;
            if ctx.json {
                return print_json(&issued);
            }
            println!(
                "{} Key #{} for {}:",
                green("✔"),
                issued.api_key_id,
                bold(&issued.device)
            );
            println!("{}", issued.key);
            println!(
                "{}",
                yellow("Shown once. Store it on that device (X-API-Key).")
            );
            Ok(())
        }
        DeviceCmd::Revoke { id } => {
            ctx.client.revoke_device_key(id).await?;
            println!("{} Revoked key #{id}", green("✔"));
            Ok(())
        }
    }
}
