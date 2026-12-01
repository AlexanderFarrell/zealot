use sqlx::{
    PgPool,
    postgres::PgConnectOptions,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use zealot_app::{config::ZealotConfig, repos::ZealotRepos};

use crate::repos::{postgres::get_postgres_repos, sqlite::get_sqlite_repos};

mod override_sets;

/// Ids bound per statement when loading by an id list. SQLite caps bound
/// variables at 32,766; callers may pass any number of ids.
pub(crate) const ID_CHUNK: usize = 500;
pub mod mysql;
pub mod postgres;
pub(crate) mod account_common;
pub(crate) mod revision_common;
pub(crate) mod sync_common;
pub mod sqlite;

#[cfg(test)]
mod archive_tests;
#[cfg(test)]
mod ancestor_tests;
#[cfg(test)]
mod id_lease_tests;
#[cfg(test)]
mod sync_tests;
#[cfg(test)]
mod statement_cache_tests;
#[cfg(test)]
mod content_edit_tests;
#[cfg(test)]
mod attribute_kind_default_tests;
#[cfg(test)]
mod query_tests;
#[cfg(test)]
mod regex_search_tests;
#[cfg(test)]
mod saved_view_tests;
#[cfg(test)]
mod semantic_attribute_tests;
#[cfg(test)]
mod required_change_tests;
#[cfg(test)]
mod system_attribute_kind_tests;
#[cfg(test)]
mod type_default_override_tests;
#[cfg(test)]
mod unknown_required_attribute_tests;
#[cfg(test)]
mod scale_tests;
#[cfg(test)]
mod scope_tests;
#[cfg(test)]
mod revision_tests;
#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod agents_devices_tests;
#[cfg(test)]
mod type_count_tests;
#[cfg(test)]
mod view_query_tests;
#[cfg(test)]
mod type_precedence_tests;

pub async fn get_repo_from_config(config: &ZealotConfig) -> Result<ZealotRepos, String> {
    match config.database.as_str() {
        "postgres" => {
            let mut options = PgConnectOptions::new()
                .host(&config.db_host.clone().unwrap_or(String::from("localhost")));
            if let Some(ref username) = config.db_username {
                options = options.username(username);
            }
            if let Some(ref password) = config.db_password {
                options = options.password(password);
            }
            if let Some(ref database) = config.db_database {
                options = options.database(database);
            }

            match PgPool::connect_with(options).await {
                Ok(pool) => {
                    sqlx::migrate!("migrations/postgres")
                        .run(&pool)
                        .await
                        .map_err(|e| format!("Postgres migration failed: {}", e))?;
                    Ok(get_postgres_repos(pool))
                }
                Err(err) => Err(format!("Error connecting to postgres: {}", err)),
            }
        }
        "sqlite" => {
            let options = SqliteConnectOptions::new()
                .filename(&config.db_filename.clone())
                .create_if_missing(true)
                .foreign_keys(true);

            match SqlitePoolOptions::new()
                .max_connections(5)
                .connect_with(options)
                .await
            {
                Ok(pool) => {
                    sqlx::migrate!("migrations/sqlite")
                        .run(&pool)
                        .await
                        .map_err(|e| format!("SQLite migration failed: {}", e))?;
                    Ok(get_sqlite_repos(pool))
                }
                Err(err) => Err(format!("Error connecting to sqlite: {}", err)),
            }
        }
        value => Err(format!("{} is not a supported database", value)),
    }
}
