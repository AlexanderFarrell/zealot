use anyhow::{Context, Result, bail};
use zealot_client::{Config, Profile, api::auth::create_api_key_with_credentials};

use crate::context::{Ctx, hostname};
use crate::output::{bold, dim, green, print_json, red};

/// Interactive login: prompt for credentials, mint an API key, store it in the
/// config file. Mirrors the desktop app's credential flow.
pub async fn login(profile_flag: Option<&str>, url: Option<&str>, name: &str) -> Result<()> {
    let config_path = Config::default_path()?;
    let mut config = Config::load(&config_path)?;
    let profile_name = profile_flag.unwrap_or(name).to_string();

    let default_url = config
        .profiles
        .get(&profile_name)
        .map(|p| p.server_url.clone())
        .unwrap_or_else(|| zealot_client::config::DEFAULT_SERVER_URL.to_string());

    let server_url = match url {
        Some(url) => url.to_string(),
        None => {
            let input = prompt(&format!("Server URL [{default_url}]: "))?;
            if input.is_empty() { default_url } else { input }
        }
    };
    let server_url = server_url.trim_end_matches('/').to_string();

    let username = prompt("Username: ")?;
    if username.is_empty() {
        bail!("username is required");
    }
    let password =
        rpassword::prompt_password("Password: ").context("failed to read password")?;

    let label = format!("CLI ({})", hostname());
    let resp = create_api_key_with_credentials(&server_url, &username, &password, &label)
        .await
        .context("login failed")?;

    let entry = config
        .profiles
        .entry(profile_name.clone())
        .or_insert_with(Profile::default);
    entry.server_url = server_url.clone();
    entry.api_key = Some(resp.key);
    entry.api_key_id = Some(resp.api_key_id);
    if config.default_profile.is_none() {
        config.default_profile = Some(profile_name.clone());
    }
    config.save(&config_path)?;

    println!(
        "{} Logged in to {} as {} (profile '{}', key '{}')",
        green("✔"),
        bold(&server_url),
        bold(&username),
        profile_name,
        resp.label
    );
    println!("{}", dim(&format!("Credentials stored in {}", config_path.display())));
    Ok(())
}

pub async fn logout(mut ctx: Ctx, keep_key: bool) -> Result<()> {
    let Some((name, profile)) = ctx.profile_entry() else {
        bail!("no profile to log out of");
    };

    if !keep_key {
        if let Some(key_id) = profile.api_key_id {
            match ctx.client.revoke_api_key(key_id).await {
                Ok(()) => println!("{} Revoked API key #{key_id}", green("✔")),
                Err(e) => println!(
                    "{} Could not revoke key #{key_id} server-side: {e}",
                    red("✘")
                ),
            }
        }
    }

    // Re-borrow after the await (profile_entry borrows ctx.config mutably).
    if let Some(profile) = ctx.config.profiles.get_mut(&name) {
        profile.api_key = None;
        profile.api_key_id = None;
    }
    ctx.config.save(&ctx.config_path)?;
    println!("Logged out of profile '{name}'.");
    Ok(())
}

pub async fn status(ctx: Ctx) -> Result<()> {
    let account = ctx.client.whoami().await;
    let daemon = if ctx.client.is_local() && account.is_ok() {
        ctx.client.sync_status().await.ok()
    } else {
        None
    };

    if ctx.json {
        let status = serde_json::json!({
            "server_url": ctx.client.base_url(),
            "profile": ctx.profile,
            "config_path": ctx.config_path.display().to_string(),
            "authenticated": account.is_ok(),
            "account": account.as_ref().ok(),
            "local_daemon": ctx.client.is_local(),
            "daemon": daemon,
        });
        return print_json(&status);
    }

    println!("{}  {}", bold("Server"), ctx.client.base_url());
    if let Some(profile) = &ctx.profile {
        println!("{} {}", bold("Profile"), profile);
    }
    println!("{}  {}", bold("Config"), ctx.config_path.display());
    match account {
        Ok(account) => {
            println!(
                "{} {} ({} {})",
                bold("Account"),
                green(&account.username),
                account.given_name,
                account.surname
            );
            if !ctx.client.is_local() {
                println!("{}  not a local daemon", bold("Daemon"));
            } else if let Some(daemon) = &daemon {
                for line in daemon_lines(daemon) {
                    println!("{line}");
                }
                if let Some(theirs) = daemon["version"].as_str()
                    && theirs != crate::VERSION
                {
                    println!(
                        "{} this CLI is {}, the daemon {theirs}; update one of them",
                        bold("Warning"),
                        crate::VERSION
                    );
                }
            }
            Ok(())
        }
        Err(e) => {
            println!("{} {}", bold("Account"), red("not authenticated"));
            Err(e.into())
        }
    }
}

/// The daemon section of `zealot status` (Z-E17-013 R14).
fn daemon_lines(d: &serde_json::Value) -> Vec<String> {
    let text = |key: &str| d[key].as_str().map(str::to_string);
    let when = |key: &str| {
        d[key].as_i64().and_then(|ms| {
            chrono::DateTime::from_timestamp_millis(ms).map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%H:%M:%S")
                    .to_string()
            })
        })
    };
    let mut lines = Vec::new();
    lines.push(format!(
        "{}  {}{}",
        bold("Daemon"),
        text("version").unwrap_or_else(|| "?".into()),
        text("data_dir")
            .map(|d| format!(" in {d}"))
            .unwrap_or_default()
    ));
    if !d["configured"].as_bool().unwrap_or(false) {
        lines.push(format!("{}    standalone (no hub)", bold("Sync")));
        return lines;
    }
    let hub = text("hub_url").unwrap_or_default();
    let state = if d["keys_available"].as_bool() == Some(false) {
        red("hub keys unavailable")
    } else if d["auth_failed"].as_bool().unwrap_or(false) {
        red("the hub refused the key")
    } else {
        match d["hub_reachable"].as_bool() {
            Some(true) => green("reachable"),
            Some(false) => red("unreachable"),
            None => "not tried yet".to_string(),
        }
    };
    lines.push(format!("{}    {hub} ({state})", bold("Hub")));
    let pending = d["pending"].as_i64().unwrap_or(0);
    lines.push(format!(
        "{} {} change set(s) waiting to push",
        bold("Pending"),
        if pending > 0 {
            red(&pending.to_string())
        } else {
            green("0")
        }
    ));
    if let Some(ok) = when("last_ok") {
        lines.push(format!("{} {ok}", bold("Last ok")));
    }
    if let Some(err) = text("last_error") {
        lines.push(format!("{}   {err}", bold("Error")));
    }
    if let Some(next) = when("next_sync_at") {
        let backoff = d["backoff_secs"]
            .as_u64()
            .map(|s| format!(" (backing off {s}s)"))
            .unwrap_or_default();
        lines.push(format!("{}    {next}{backoff}", bold("Next")));
    }
    if let Some(held) = d["held_users"].as_array().filter(|h| !h.is_empty()) {
        lines.push(format!(
            "{}    users {} have no key here",
            bold("Held"),
            held.iter()
                .map(|v| v.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let r = &d["requests"];
    if r.is_object() {
        lines.push(format!(
            "{} push {}, pull {}, lease {}, media {}, other {}",
            bold("Requests"),
            r["push"],
            r["pull"],
            r["lease"],
            r["media"],
            r["other"]
        ));
    }
    lines
}

fn prompt(message: &str) -> Result<String> {
    use std::io::Write;
    print!("{message}");
    std::io::stdout().flush()?;
    let mut input = String::new();
    std::io::stdin().read_line(&mut input)?;
    Ok(input.trim().to_string())
}
