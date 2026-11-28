#[derive(Debug, Clone)]
pub struct ZealotConfig {
    pub database: String,
    pub db_username: Option<String>,
    pub db_password: Option<String>,
    pub db_host: Option<String>,
    pub db_database: Option<String>,
    pub db_filename: String,

    pub media_source: String,
    pub media_path: String,

    pub port: i32,
    /// Address to listen on: `0.0.0.0` for a hub, `127.0.0.1` in local mode.
    pub host: String,
    /// Seconds between a replica's syncs with its hub.
    pub sync_interval_secs: u64,
    pub backup_enabled: bool,
    pub backup_path: String,
    pub backup_schedule: String,
    pub backup_retention_count: usize,
}

impl ZealotConfig {
    pub fn load_from_env() -> Self {
        Self {
            database: get_env("DATABASE", "postgres"),
            db_username: get_env_optional("DB_USERNAME"),
            db_password: get_env_optional("DB_PASSWORD"),
            db_host: get_env_optional("DB_HOST"),
            db_database: get_env_optional("DB_DATABASE"),
            db_filename: get_env("DB_FILENAME", "./zealot.db"),

            media_source: get_env("MEDIA_SOURCE", "FILESYSTEM"),
            media_path: get_env("MEDIA_PATH", "./public"),

            port: get_env_int("PORT", 8456),
            host: get_env("HOST", "0.0.0.0"),
            sync_interval_secs: get_env("ZEALOT_SYNC_SECONDS", "2").parse().unwrap_or(2),
            backup_enabled: get_env("BACKUP_ENABLED", "false").parse().unwrap_or(false),
            backup_path: get_env("BACKUP_PATH", "./backups"),
            backup_schedule: get_env("BACKUP_SCHEDULE", "0 2 * * *"),
            backup_retention_count: get_env("BACKUP_RETENTION_COUNT", "7").parse().unwrap_or(7),
        }
    }

    pub fn get_host_port(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

pub fn get_env_int(var: &str, def: i32) -> i32 {
    let string = get_env(var, "");
    if string == "" {
        return def;
    }
    match string.parse::<i32>() {
        Ok(v) => v,
        Err(_) => def,
    }
}

pub fn get_env(var: &str, def: &str) -> String {
    match std::env::var(var) {
        Ok(v) => {
            if v == "" {
                String::from(def)
            } else {
                v
            }
        }
        Err(err) => String::from(def),
    }
}

pub fn get_env_optional(var: &str) -> Option<String> {
    let value = get_env(var, "");
    if value == "" { None } else { Some(value) }
}
