//! `service install` connects this machine's clients to the daemon
//! (Z-E17-013 R6): a local token for the folder's person, the desktop app's
//! copy where it looks for it, and a profile in the CLI's config file that
//! the CLI, TUI and MCP share.

use std::path::Path;

use zealot_app::config::ZealotConfig;
use zealot_client::{Config, Profile, is_loopback_url};
use zealot_domain::account::KeyIssue;

use crate::service::{DEFAULT_NAME, Spec};

/// The label of the token `install` makes; a re-install replaces it.
pub const TOKEN_DEVICE: &str = "local";
/// The profile the default service writes and makes the default.
pub const LOCAL_PROFILE: &str = "local";

pub struct Options {
    /// The person to connect as, instead of the folder's own.
    pub username: Option<String>,
    /// What to rename a hub default profile to (default `hub`).
    pub hub_profile: Option<String>,
}

pub struct Connected {
    pub username: String,
    pub profile: String,
    pub notes: Vec<String>,
}

/// Mint the token and write it where the clients look.
pub async fn connect(
    config: &ZealotConfig,
    spec: &Spec,
    options: Options,
) -> Result<Connected, String> {
    let services = crate::local::services(config).await?;
    let username = match options.username {
        Some(name) => name,
        None => match crate::local::replica_config(config)? {
            Some((_, replica)) => replica
                .users
                .first()
                .map(|u| u.username.clone())
                .ok_or("this replica has no user; pass --username")?,
            None => crate::local::local_person(&services, None)?.username,
        },
    };
    let account = services
        .repos
        .account
        .get_account_by_username(&username)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no user {username:?} in {}", spec.data_dir.display()))?;
    // Replace revokes the token an earlier install made.
    let (_, token) = services
        .account
        .generate_api_key(&account.account_id, TOKEN_DEVICE, KeyIssue::Replace)
        .map_err(|e| format!("could not make a local token: {e:?}"))?;

    let mut notes = Vec::new();
    if let Err(e) = keep_desktop_token(&spec.data_dir, &token) {
        notes.push(format!(
            "the desktop app's copy of the token wasn't saved: {e}"
        ));
    }

    let path = Config::default_path().map_err(|e| e.to_string())?;
    let mut file = Config::load(&path).map_err(|e| e.to_string())?;
    let url = format!("http://127.0.0.1:{}", spec.port);
    let (profile, mut changed) = update_profiles(
        &mut file,
        &spec.name,
        &url,
        &token,
        options.hub_profile.as_deref(),
    )?;
    file.save(&path).map_err(|e| e.to_string())?;
    notes.append(&mut changed);
    notes.push(format!("written to {}", path.display()));
    Ok(Connected {
        username,
        profile,
        notes,
    })
}

/// The desktop app keeps the folder's token in the keychain under "Zealot
/// local token", keyed by the folder (`local-token` with
/// `ZEALOT_TOKEN_STORE=file`), as in `apps/desktop/src-tauri/src/local_server.rs`.
fn keep_desktop_token(dir: &Path, token: &str) -> Result<(), String> {
    if std::env::var("ZEALOT_TOKEN_STORE").as_deref() == Ok("file") {
        let file = dir.join("local-token");
        std::fs::write(&file, token).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
        return Ok(());
    }
    keyring::Entry::new("Zealot local token", &dir.to_string_lossy())
        .and_then(|entry| entry.set_password(token))
        .map_err(|e| e.to_string())
}

/// Point the clients at the daemon. For the default service: a `local`
/// profile becomes the default; a default that pointed at a hub is renamed
/// `hub` (or `hub_profile`), and its `journal_item` is copied over. Other
/// services get a profile of their own name and leave the default alone.
/// Returns the profile written and what else changed.
pub fn update_profiles(
    file: &mut Config,
    service: &str,
    url: &str,
    token: &str,
    hub_profile: Option<&str>,
) -> Result<(String, Vec<String>), String> {
    let mut notes = Vec::new();
    if service != DEFAULT_NAME {
        let profile = file.profiles.entry(service.to_string()).or_default();
        profile.server_url = url.to_string();
        profile.api_key = Some(token.to_string());
        profile.api_key_id = None;
        return Ok((service.to_string(), notes));
    }

    let mut journal_item = file
        .profiles
        .get(LOCAL_PROFILE)
        .and_then(|p| p.journal_item.clone());
    if let Some(old) = file.default_profile.clone().filter(|d| d != LOCAL_PROFILE)
        && let Some(old_profile) = file.profiles.get(&old).cloned()
    {
        if journal_item.is_none() {
            journal_item = old_profile.journal_item.clone();
        }
        if !is_loopback_url(&old_profile.server_url) {
            let target = hub_profile.unwrap_or("hub");
            if old != target {
                if file.profiles.contains_key(target) {
                    return Err(format!(
                        "the default profile {old:?} points at a hub and a profile named \
                         {target:?} already exists; name the hub profile with --hub-profile NAME"
                    ));
                }
                file.profiles.remove(&old);
                file.profiles.insert(target.to_string(), old_profile);
                notes.push(format!(
                    "the hub profile {old:?} is now {target:?} (use it with --profile {target})"
                ));
            }
        }
    }
    file.profiles.insert(
        LOCAL_PROFILE.to_string(),
        Profile {
            server_url: url.to_string(),
            api_key: Some(token.to_string()),
            api_key_id: None,
            journal_item,
        },
    );
    file.default_profile = Some(LOCAL_PROFILE.to_string());
    Ok((LOCAL_PROFILE.to_string(), notes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hub_default() -> Config {
        let mut c = Config::default();
        c.default_profile = Some("default".into());
        c.profiles.insert(
            "default".into(),
            Profile {
                server_url: "https://zealot.example/api".into(),
                api_key: Some("hub-key".into()),
                api_key_id: Some(3),
                journal_item: Some("Journal".into()),
            },
        );
        c.profiles.insert(
            "work".into(),
            Profile {
                server_url: "https://work.example".into(),
                ..Default::default()
            },
        );
        c
    }

    #[test]
    fn the_local_profile_becomes_the_default_and_the_hub_is_kept() {
        let mut c = hub_default();
        let (name, notes) =
            update_profiles(&mut c, "zealot", "http://127.0.0.1:8457", "t1", None).unwrap();
        assert_eq!(name, "local");
        assert_eq!(c.default_profile.as_deref(), Some("local"));
        let local = &c.profiles["local"];
        assert_eq!(local.server_url, "http://127.0.0.1:8457");
        assert_eq!(local.api_key.as_deref(), Some("t1"));
        assert_eq!(
            local.journal_item.as_deref(),
            Some("Journal"),
            "settings come along"
        );
        let hub = &c.profiles["hub"];
        assert_eq!(hub.api_key.as_deref(), Some("hub-key"));
        assert!(!c.profiles.contains_key("default"));
        assert!(
            c.profiles.contains_key("work"),
            "other profiles are untouched"
        );
        assert_eq!(notes.len(), 1);
    }

    #[test]
    fn a_reinstall_replaces_the_token_only() {
        let mut c = hub_default();
        update_profiles(&mut c, "zealot", "http://127.0.0.1:8457", "t1", None).unwrap();
        update_profiles(&mut c, "zealot", "http://127.0.0.1:8457", "t2", None).unwrap();
        assert_eq!(c.profiles["local"].api_key.as_deref(), Some("t2"));
        assert_eq!(c.profiles["local"].journal_item.as_deref(), Some("Journal"));
        assert_eq!(c.profiles["hub"].api_key.as_deref(), Some("hub-key"));
        assert_eq!(c.profiles.len(), 3);
    }

    #[test]
    fn a_taken_hub_name_asks_for_another() {
        let mut c = hub_default();
        c.profiles.insert("hub".into(), Profile::default());
        let err =
            update_profiles(&mut c, "zealot", "http://127.0.0.1:8457", "t", None).unwrap_err();
        assert!(err.contains("--hub-profile"), "{err}");
        let (_, _) = update_profiles(
            &mut c,
            "zealot",
            "http://127.0.0.1:8457",
            "t",
            Some("home-hub"),
        )
        .unwrap();
        assert_eq!(c.profiles["home-hub"].api_key.as_deref(), Some("hub-key"));
    }

    #[test]
    fn a_loopback_default_is_not_renamed() {
        let mut c = Config::default();
        c.default_profile = Some("old-local".into());
        c.profiles.insert(
            "old-local".into(),
            Profile {
                server_url: "http://localhost:8457".into(),
                ..Default::default()
            },
        );
        update_profiles(&mut c, "zealot", "http://127.0.0.1:8457", "t", None).unwrap();
        assert!(c.profiles.contains_key("old-local"));
        assert!(!c.profiles.contains_key("hub"));
        assert_eq!(c.default_profile.as_deref(), Some("local"));
    }

    #[test]
    fn other_services_never_change_the_default() {
        let mut c = hub_default();
        let (name, _) =
            update_profiles(&mut c, "zealot-dev", "http://127.0.0.1:8458", "d", None).unwrap();
        assert_eq!(name, "zealot-dev");
        assert_eq!(c.default_profile.as_deref(), Some("default"));
        assert_eq!(c.profiles["zealot-dev"].api_key.as_deref(), Some("d"));
    }

    #[test]
    fn an_empty_config_gets_a_local_default() {
        let mut c = Config::default();
        update_profiles(&mut c, "zealot", "http://127.0.0.1:8457", "t", None).unwrap();
        assert_eq!(c.default_profile.as_deref(), Some("local"));
        assert_eq!(c.profiles.len(), 1);
    }
}
