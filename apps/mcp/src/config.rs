use clap::{Parser, ValueEnum};

#[derive(Debug, Clone, Parser)]
#[command(
    name = "zealot-mcp",
    about = "Zealot MCP server — connect Claude to your Zealot wiki and planner"
)]
pub struct Config {
    /// Base URL of the Zealot API server. Without it, the profile's (see
    /// --profile); normally the local daemon.
    #[arg(long, env = "ZEALOT_URL")]
    pub url: Option<String>,

    /// API key for Zealot authentication (X-API-Key header). Without it, the
    /// profile's.
    #[arg(long, env = "ZEALOT_API_KEY")]
    pub api_key: Option<String>,

    /// Profile in the Zealot config file (`~/.config/zealot/config.toml`),
    /// shared with the CLI. Default: the config's default profile, which
    /// `zealot-server service install` points at the local daemon.
    #[arg(long, env = "ZEALOT_PROFILE")]
    pub profile: Option<String>,

    /// Transport mode: stdio (for Claude Desktop) or http (for web clients)
    #[arg(long, env = "MCP_MODE", default_value = "stdio")]
    pub mode: Mode,

    /// Port for HTTP mode
    #[arg(long, env = "MCP_PORT", default_value = "3100")]
    pub port: u16,

    /// Item reference (id or exact title) used as the target for
    /// `add_journal_entry`. Default: the profile's `journal_item`.
    #[arg(long, env = "ZEALOT_JOURNAL_ITEM")]
    pub journal_item: Option<String>,
}

impl Config {
    /// Fill the connection the way the CLI does (Z-E17-013 R7): the URL and
    /// key given (flags or `ZEALOT_URL`/`ZEALOT_API_KEY`) win, even over
    /// --profile; then --profile or `ZEALOT_PROFILE`; then the default
    /// profile. There is no built-in server URL.
    pub fn resolve(mut self) -> anyhow::Result<Self> {
        if self.url.is_some() && self.api_key.is_some() {
            return Ok(self);
        }
        let path = zealot_client::Config::default_path()?;
        let file = zealot_client::Config::load(&path)?;
        let resolved = file.resolve(self.profile.as_deref()).map_err(|e| {
            anyhow::anyhow!("no Zealot profile: run zealot-server service install ({e})")
        })?;
        if self.journal_item.is_none() {
            self.journal_item = resolved
                .profile
                .as_ref()
                .and_then(|name| file.profiles.get(name))
                .and_then(|p| p.journal_item.clone());
        }
        self.url.get_or_insert(resolved.server_url);
        self.api_key.get_or_insert(resolved.api_key);
        Ok(self)
    }

    pub fn url(&self) -> &str {
        self.url.as_deref().unwrap_or_default()
    }

    pub fn api_key(&self) -> &str {
        self.api_key.as_deref().unwrap_or_default()
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        if self.api_key().is_empty() || self.url().is_empty() {
            anyhow::bail!("no Zealot profile: run zealot-server service install");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, ValueEnum)]
pub enum Mode {
    Stdio,
    Http,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `f` with the config file and environment set as given. Tests
    /// that touch the environment share one lock.
    fn with_env<T>(config_toml: Option<&str>, env: &[(&str, &str)], f: impl FnOnce() -> T) -> T {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("zealot-mcp-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let _ = std::fs::remove_file(&path);
        if let Some(text) = config_toml {
            std::fs::write(&path, text).unwrap();
        }
        let keys = [
            "ZEALOT_CONFIG",
            "ZEALOT_URL",
            "ZEALOT_API_KEY",
            "ZEALOT_PROFILE",
            "ZEALOT_JOURNAL_ITEM",
        ];
        let saved: Vec<_> = keys.iter().map(|k| (*k, std::env::var(k).ok())).collect();
        unsafe {
            for k in keys {
                std::env::remove_var(k);
            }
            std::env::set_var("ZEALOT_CONFIG", &path);
            for (k, v) in env {
                std::env::set_var(k, v);
            }
        }
        let out = f();
        unsafe {
            for (k, v) in saved {
                match v {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
            }
        }
        out
    }

    const PROFILES: &str = r#"
default_profile = "local"

[profiles.local]
server_url = "http://127.0.0.1:8457"
api_key = "local-token"
journal_item = "Journal"

[profiles.hub]
server_url = "https://zealot.example/api"
api_key = "hub-key"
"#;

    fn parse(args: &[&str]) -> Config {
        let mut all = vec!["zealot-mcp"];
        all.extend_from_slice(args);
        Config::try_parse_from(all).unwrap().resolve().unwrap()
    }

    #[test]
    fn the_default_profile_is_the_daemon() {
        let c = with_env(Some(PROFILES), &[], || parse(&[]));
        assert_eq!(c.url(), "http://127.0.0.1:8457");
        assert_eq!(c.api_key(), "local-token");
        assert_eq!(c.journal_item.as_deref(), Some("Journal"));
    }

    #[test]
    fn a_profile_can_be_chosen() {
        let c = with_env(Some(PROFILES), &[], || parse(&["--profile", "hub"]));
        assert_eq!(c.url(), "https://zealot.example/api");
        assert_eq!(c.journal_item, None);
        let c = with_env(Some(PROFILES), &[("ZEALOT_PROFILE", "hub")], || parse(&[]));
        assert_eq!(c.api_key(), "hub-key");
    }

    #[test]
    fn env_url_and_key_win_even_over_a_profile() {
        let env = [
            ("ZEALOT_URL", "http://elsewhere:1"),
            ("ZEALOT_API_KEY", "env-key"),
        ];
        let c = with_env(Some(PROFILES), &env, || parse(&["--profile", "hub"]));
        assert_eq!((c.url(), c.api_key()), ("http://elsewhere:1", "env-key"));
    }

    #[test]
    fn the_journal_env_overrides_the_profile() {
        let c = with_env(Some(PROFILES), &[("ZEALOT_JOURNAL_ITEM", "Log")], || {
            parse(&[])
        });
        assert_eq!(c.journal_item.as_deref(), Some("Log"));
    }

    #[test]
    fn nothing_to_resolve_says_how_to_set_up() {
        let err = with_env(None, &[], || {
            Config::try_parse_from(["zealot-mcp"])
                .unwrap()
                .resolve()
                .unwrap_err()
        });
        assert!(
            err.to_string()
                .starts_with("no Zealot profile: run zealot-server service install")
        );
    }
}
