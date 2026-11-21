use crate::db::PgDb;
use crate::repos::account_common::free_device_name;
use zealot_app::repos::{account::AccountRepo, common::RepoError};
use zealot_domain::{
    account::{Account, AgentUserDto, ApiKeyRecord, CreateAccountDto, KeyIssue},
    common::{email::Email, id::Id},
};

#[derive(sqlx::FromRow)]
struct AccountRow {
    account_id: i64,
    username: String,
    email: String,
    given_name: String,
    surname: String,
    settings: String,
    has_api_key: bool,
}

fn row_to_account(row: AccountRow) -> Result<Account, RepoError> {
    let settings = serde_json::from_str(&row.settings)
        .unwrap_or(serde_json::Value::Object(Default::default()));
    Ok(Account {
        account_id: Id::try_from(row.account_id as i64)
            .map_err(|e| RepoError::DatabaseError { err: e.to_string() })?,
        username: row.username,
        email: Email::try_from(row.email)
            .map_err(|e| RepoError::DatabaseError { err: e.to_string() })?,
        given_name: row.given_name,
        surname: row.surname,
        settings,
        has_api_key: row.has_api_key,
    })
}

#[derive(sqlx::FromRow)]
struct ApiKeyRow {
    api_key_id: i64,
    account_id: i64,
    username: String,
    user_kind: String,
    device: String,
    created_at: String,
    last_used_at: Option<String>,
}

fn row_to_api_key_record(row: ApiKeyRow) -> Result<ApiKeyRecord, RepoError> {
    let id = |v: i64| Id::try_from(v).map_err(|e| RepoError::DatabaseError { err: e.to_string() });
    Ok(ApiKeyRecord {
        api_key_id: id(row.api_key_id)?,
        account_id: id(row.account_id)?,
        username: row.username,
        user_kind: row.user_kind,
        device: row.device,
        created_at: row.created_at,
        last_used_at: row.last_used_at,
    })
}

const KEY_SELECT: &str = "SELECT k.api_key_id, k.account_id, a.username, a.kind AS user_kind,
                                 k.device, k.created_at::text AS created_at, k.last_used_at::text AS last_used_at
                          FROM api_key k JOIN account a ON a.account_id = k.account_id";

/// Users in scopes the owner (bound as `$n`) owns.
fn owned_scope_members(n: u32) -> String {
    format!(
        "SELECT m.account_id FROM scope_member m
         WHERE m.scope_id IN (SELECT scope_id FROM scope_member
                              WHERE account_id = ${n} AND role = 'owner')"
    )
}

#[derive(Debug)]
pub struct AccountPostgresRepo {
    pool: PgDb,
}

impl AccountPostgresRepo {
    pub fn new(pool: impl Into<PgDb>) -> Self {
        Self { pool: pool.into() }
    }
}

impl AccountRepo for AccountPostgresRepo {
    fn get_password_hash_by_username(&self, username: &str) -> Result<Option<String>, RepoError> {
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                sqlx::query_scalar::<_, String>(
                    "SELECT password FROM account WHERE username = $1 AND kind = 'person'",
                )
                    .bind(username)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(RepoError::from)
            })
        })
    }

    fn get_account_by_id(&self, id: &Id) -> Result<Option<Account>, RepoError> {
        let id_val = i64::from(*id);
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                sqlx::query_as::<_, AccountRow>(
                    "SELECT account_id, username, email, given_name, surname, settings::text,
                            EXISTS(SELECT 1 FROM api_key k WHERE k.account_id = account.account_id) AS has_api_key
                     FROM account WHERE account_id = $1",
                )
                .bind(id_val)
                .fetch_optional(&self.pool)
                .await
                .map_err(RepoError::from)?
                .map(row_to_account)
                .transpose()
            })
        })
    }

    fn get_account_by_username(&self, username: &str) -> Result<Option<Account>, RepoError> {
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                sqlx::query_as::<_, AccountRow>(
                    "SELECT account_id, username, email, given_name, surname, settings::text,
                            EXISTS(SELECT 1 FROM api_key k WHERE k.account_id = account.account_id) AS has_api_key
                     FROM account WHERE username = $1",
                )
                .bind(username)
                .fetch_optional(&self.pool)
                .await
                .map_err(RepoError::from)?
                .map(row_to_account)
                .transpose()
            })
        })
    }

    fn get_account_by_api_key(
        &self,
        key_hash: &str,
    ) -> Result<Option<(Account, ApiKeyRecord)>, RepoError> {
        let key = tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                sqlx::query_as::<_, ApiKeyRow>(&format!("{KEY_SELECT} WHERE k.key_hash = $1"))
                    .bind(key_hash)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(RepoError::from)?
                    .map(row_to_api_key_record)
                    .transpose()
            })
        })?;
        let Some(key) = key else {
            return Ok(None);
        };
        Ok(self.get_account_by_id(&key.account_id)?.map(|account| (account, key)))
    }

    fn touch_api_key(&self, api_key_id: &Id) -> Result<(), RepoError> {
        let id_val = i64::from(*api_key_id);
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                sqlx::query(
                    "UPDATE api_key SET last_used_at = now()
                     WHERE api_key_id = $1
                       AND (last_used_at IS NULL OR last_used_at < now() - interval '60 seconds')",
                )
                .bind(id_val)
                .execute(&self.pool)
                .await
                .map(|_| ())
                .map_err(RepoError::from)
            })
        })
    }

    fn add_account(&self, account: &CreateAccountDto) -> Result<Account, RepoError> {
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                sqlx::query_as::<_, AccountRow>(
                    "INSERT INTO account (username, email, password, given_name, surname)
                     VALUES ($1, $2, $3, $4, $5)
                     RETURNING account_id, username, email, given_name, surname, settings::text,
                               false AS has_api_key",
                )
                .bind(&account.username)
                .bind(&account.email)
                .bind(&account.password_hash)
                .bind(&account.given_name)
                .bind(&account.surname)
                .fetch_one(&self.pool)
                .await
                .map_err(RepoError::from)
                .and_then(row_to_account)
            })
        })
    }

    fn delete_account(&self, account_id: &Id) -> Result<(), RepoError> {
        let id_val = i64::from(*account_id);
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                let mut tx = self.pool.begin().await.map_err(RepoError::from)?;
                // Scopes this account owns alone go with it; a shared scope stays.
                sqlx::query(
                    "DELETE FROM scope WHERE scope_id IN (
                         SELECT m.scope_id FROM scope_member m
                         WHERE m.account_id = $1 AND m.role = 'owner'
                           AND NOT EXISTS (SELECT 1 FROM scope_member o
                                           WHERE o.scope_id = m.scope_id AND o.account_id <> m.account_id))",
                )
                .bind(id_val)
                .execute(&mut *tx)
                .await
                .map_err(RepoError::from)?;
                sqlx::query("DELETE FROM account WHERE account_id = $1")
                    .bind(id_val)
                    .execute(&mut *tx)
                    .await
                    .map_err(RepoError::from)?;
                tx.commit().await.map_err(RepoError::from)
            })
        })
    }

    fn insert_api_key(
        &self,
        account_id: &Id,
        key_hash: &str,
        device: &str,
        issue: KeyIssue,
    ) -> Result<ApiKeyRecord, RepoError> {
        let id_val = i64::from(*account_id);
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                let mut tx = self.pool.begin().await.map_err(RepoError::from)?;
                let taken: Vec<String> =
                    sqlx::query_scalar("SELECT device FROM api_key WHERE account_id = $1")
                        .bind(id_val)
                        .fetch_all(&mut *tx)
                        .await
                        .map_err(RepoError::from)?;
                let name = match issue {
                    KeyIssue::Replace => {
                        sqlx::query("DELETE FROM api_key WHERE account_id = $1 AND device = $2")
                            .bind(id_val)
                            .bind(device)
                            .execute(&mut *tx)
                            .await
                            .map_err(RepoError::from)?;
                        device.to_string()
                    }
                    KeyIssue::NewDevice => free_device_name(device, &taken),
                };
                let key_id: i64 = sqlx::query_scalar(
                    "INSERT INTO api_key (account_id, key_hash, device) VALUES ($1, $2, $3)
                     RETURNING api_key_id",
                )
                .bind(id_val)
                .bind(key_hash)
                .bind(&name)
                .fetch_one(&mut *tx)
                .await
                .map_err(RepoError::from)?;
                let row = sqlx::query_as::<_, ApiKeyRow>(&format!("{KEY_SELECT} WHERE k.api_key_id = $1"))
                    .bind(key_id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(RepoError::from)?;
                tx.commit().await.map_err(RepoError::from)?;
                row_to_api_key_record(row)
            })
        })
    }

    fn list_api_keys(&self, account_id: &Id) -> Result<Vec<ApiKeyRecord>, RepoError> {
        let id_val = i64::from(*account_id);
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                sqlx::query_as::<_, ApiKeyRow>(&format!(
                    "{KEY_SELECT} WHERE k.account_id = $1 ORDER BY k.created_at, k.api_key_id"
                ))
                .bind(id_val)
                .fetch_all(&self.pool)
                .await
                .map_err(RepoError::from)?
                .into_iter()
                .map(row_to_api_key_record)
                .collect()
            })
        })
    }

    fn list_devices(&self, owner_id: &Id) -> Result<Vec<ApiKeyRecord>, RepoError> {
        let id_val = i64::from(*owner_id);
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                sqlx::query_as::<_, ApiKeyRow>(&format!(
                    "{KEY_SELECT}
                     WHERE k.account_id = $1 OR k.account_id IN ({})
                     ORDER BY a.account_id <> $1, a.username, k.device",
                    owned_scope_members(1)
                ))
                .bind(id_val)
                .fetch_all(&self.pool)
                .await
                .map_err(RepoError::from)?
                .into_iter()
                .map(row_to_api_key_record)
                .collect()
            })
        })
    }

    fn delete_api_key_by_id(&self, api_key_id: &Id, account_id: &Id) -> Result<bool, RepoError> {
        let key_id_val = i64::from(*api_key_id);
        let account_id_val = i64::from(*account_id);
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                sqlx::query(&format!(
                    "DELETE FROM api_key WHERE api_key_id = $1
                       AND (account_id = $2 OR account_id IN ({}))",
                    owned_scope_members(2)
                ))
                .bind(key_id_val)
                .bind(account_id_val)
                .execute(&self.pool)
                .await
                .map(|r| r.rows_affected() > 0)
                .map_err(RepoError::from)
            })
        })
    }

    fn can_issue_for(&self, owner_id: &Id, account_id: &Id) -> Result<bool, RepoError> {
        if owner_id == account_id {
            return Ok(true);
        }
        let owner = i64::from(*owner_id);
        let user = i64::from(*account_id);
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                sqlx::query_scalar::<_, bool>(&format!(
                    "SELECT EXISTS (SELECT 1 FROM account
                                    WHERE account_id = $1 AND kind = 'agent'
                                      AND account_id IN ({}))",
                    owned_scope_members(2)
                ))
                .bind(user)
                .bind(owner)
                .fetch_one(&self.pool)
                .await
                .map_err(RepoError::from)
            })
        })
    }

    fn create_agent(&self, owner_id: &Id, username: &str) -> Result<Account, RepoError> {
        let owner = i64::from(*owner_id);
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                let mut tx = self.pool.begin().await.map_err(RepoError::from)?;
                let home: Option<i64> = sqlx::query_scalar(
                    "SELECT scope_id FROM scope_member WHERE account_id = $1 AND role = 'owner'
                     ORDER BY scope_id LIMIT 1",
                )
                .bind(owner)
                .fetch_optional(&mut *tx)
                .await
                .map_err(RepoError::from)?;
                let home = home.ok_or(RepoError::NotFound)?;
                let row = sqlx::query_as::<_, AccountRow>(
                    "INSERT INTO account (username, email, password, given_name, surname, kind)
                     VALUES ($1, $1 || '@agent.invalid', '!', $1, '', 'agent')
                     RETURNING account_id, username, email, given_name, surname, settings::text,
                               false AS has_api_key",
                )
                .bind(username)
                .fetch_one(&mut *tx)
                .await
                .map_err(RepoError::from)?;
                sqlx::query("INSERT INTO scope_member (scope_id, account_id, role) VALUES ($1, $2, 'editor')")
                    .bind(home)
                    .bind(row.account_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(RepoError::from)?;
                tx.commit().await.map_err(RepoError::from)?;
                row_to_account(row)
            })
        })
    }

    fn list_agents(&self, owner_id: &Id) -> Result<Vec<AgentUserDto>, RepoError> {
        let owner = i64::from(*owner_id);
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                let rows: Vec<(i64, String, String)> = sqlx::query_as(&format!(
                    "SELECT a.account_id, a.username, a.created_on::text
                     FROM account a
                     WHERE a.kind = 'agent' AND a.account_id IN ({})
                     ORDER BY a.username",
                    owned_scope_members(1)
                ))
                .bind(owner)
                .fetch_all(&self.pool)
                .await
                .map_err(RepoError::from)?;
                Ok(rows
                    .into_iter()
                    .map(|(account_id, username, created_at)| AgentUserDto {
                        account_id,
                        username,
                        created_at,
                    })
                    .collect())
            })
        })
    }

    fn rules_user(&self, scope_id: &Id) -> Result<Id, RepoError> {
        let scope = i64::from(*scope_id);
        let id = tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                let mut tx = self.pool.begin().await.map_err(RepoError::from)?;
                let found: Option<i64> = sqlx::query_scalar(
                    "SELECT a.account_id FROM account a
                     JOIN scope_member m ON m.account_id = a.account_id
                     WHERE m.scope_id = $1 AND a.kind = 'rules'
                     ORDER BY a.account_id LIMIT 1",
                )
                .bind(scope)
                .fetch_optional(&mut *tx)
                .await
                .map_err(RepoError::from)?;
                if let Some(id) = found {
                    return Ok(id);
                }
                let id: i64 = sqlx::query_scalar(
                    "INSERT INTO account (username, email, password, given_name, surname, kind)
                     SELECT 'Rules (' || substr(name, 1, 21) || ')',
                            'rules-' || scope_id || '@rules.invalid', '!', 'Rules', '', 'rules'
                     FROM scope WHERE scope_id = $1
                     RETURNING account_id",
                )
                .bind(scope)
                .fetch_one(&mut *tx)
                .await
                .map_err(RepoError::from)?;
                sqlx::query("INSERT INTO scope_member (scope_id, account_id, role) VALUES ($1, $2, 'editor')")
                    .bind(scope)
                    .bind(id)
                    .execute(&mut *tx)
                    .await
                    .map_err(RepoError::from)?;
                tx.commit().await.map_err(RepoError::from)?;
                Ok::<i64, RepoError>(id)
            })
        })?;
        Id::try_from(id).map_err(|e| RepoError::DatabaseError { err: e.to_string() })
    }

    fn set_password_hash(&self, account_id: &Id, hash: &str) -> Result<(), RepoError> {
        let id_val = i64::from(*account_id);
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                let done = sqlx::query("UPDATE account SET password = $1 WHERE account_id = $2")
                    .bind(hash)
                    .bind(id_val)
                    .execute(&self.pool)
                    .await
                    .map_err(RepoError::from)?;
                if done.rows_affected() == 0 {
                    return Err(RepoError::NotFound);
                }
                Ok(())
            })
        })
    }

    fn update_settings(
        &self,
        account_id: &Id,
        settings: &serde_json::Value,
    ) -> Result<(), RepoError> {
        let id_val = i64::from(*account_id);
        let settings_str = serde_json::to_string(settings)
            .map_err(|e| RepoError::DatabaseError { err: e.to_string() })?;
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                sqlx::query("UPDATE account SET settings = $1::jsonb WHERE account_id = $2")
                    .bind(settings_str)
                    .bind(id_val)
                    .execute(&self.pool)
                    .await
                    .map(|_| ())
                    .map_err(RepoError::from)
            })
        })
    }
}
