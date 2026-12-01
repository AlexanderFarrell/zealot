//! A local data folder's config: SQLite, media and backups inside it,
//! localhost only.

use std::path::{Path, PathBuf};

use zealot_api::hub_client::ReplicaConfig;
use zealot_app::config::ZealotConfig;

/// Default port in local mode, beside a hub's 8456.
pub const LOCAL_PORT: i32 = 8457;

/// Config for local mode: SQLite, media and backups inside `dir`, localhost
/// only. Other settings (backup schedule, sync interval) still come from the
/// environment.
pub fn local_config(dir: &Path, port: Option<i32>) -> ZealotConfig {
    let mut config = ZealotConfig::load_from_env();
    let at = |name: &str| dir.join(name).to_string_lossy().into_owned();
    config.database = "sqlite".into();
    config.db_filename = at("zealot.db");
    config.media_source = "FILESYSTEM".into();
    config.media_path = at("media");
    config.backup_path = at("backups");
    config.host = "127.0.0.1".into();
    config.port = port.unwrap_or(LOCAL_PORT);
    config
}

/// The replica config of a SQLite server, if it is a replica.
pub fn replica_config(config: &ZealotConfig) -> Result<Option<(PathBuf, ReplicaConfig)>, String> {
    if config.database != "sqlite" {
        return Ok(None);
    }
    let path = ReplicaConfig::path_for(&config.db_filename);
    Ok(ReplicaConfig::load(&path)?.map(|c| (path, c)))
}
