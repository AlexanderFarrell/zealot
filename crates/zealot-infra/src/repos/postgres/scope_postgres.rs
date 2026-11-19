use crate::db::PgDb;
use zealot_app::repos::{common::RepoError, scope::ScopeRepo};
use zealot_domain::{
    common::id::Id,
    scope::{Scope, ScopeMember, ScopeMembership, ScopeRole, UserKind},
};

#[derive(Debug)]
pub struct ScopePostgresRepo {
    pool: PgDb,
}

impl ScopePostgresRepo {
    pub fn new(pool: impl Into<PgDb>) -> Self {
        Self { pool: pool.into() }
    }
}

#[derive(sqlx::FromRow)]
struct ScopeRow {
    scope_id: i64,
    name: String,
}

#[derive(sqlx::FromRow)]
struct MembershipRow {
    scope_id: i64,
    name: String,
    role: String,
}

#[derive(sqlx::FromRow)]
struct MemberRow {
    account_id: i64,
    username: String,
    kind: String,
    role: String,
}

fn db_err(err: impl ToString) -> RepoError {
    RepoError::DatabaseError {
        err: err.to_string(),
    }
}

fn id(value: i64) -> Result<Id, RepoError> {
    Id::try_from(value).map_err(db_err)
}

fn role(value: &str) -> Result<ScopeRole, RepoError> {
    value.parse().map_err(db_err)
}

fn row_to_scope(row: ScopeRow) -> Result<Scope, RepoError> {
    Ok(Scope {
        scope_id: id(row.scope_id)?,
        name: row.name,
    })
}

impl ScopePostgresRepo {
    fn run<T>(
        &self,
        fut: impl std::future::Future<Output = Result<T, RepoError>>,
    ) -> Result<T, RepoError> {
        tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
    }
}

impl ScopeRepo for ScopePostgresRepo {
    fn list_scopes_for_account(&self, account_id: &Id) -> Result<Vec<ScopeMembership>, RepoError> {
        let account_id = i64::from(*account_id);
        self.run(async {
            let rows = sqlx::query_as::<_, MembershipRow>(
                "SELECT s.scope_id, s.name, m.role
                 FROM scope_member m JOIN scope s ON s.scope_id = m.scope_id
                 WHERE m.account_id = $1 ORDER BY s.scope_id",
            )
            .bind(account_id)
            .fetch_all(&self.pool)
            .await?;
            rows.into_iter()
                .map(|r| {
                    Ok(ScopeMembership {
                        role: role(&r.role)?,
                        scope: Scope {
                            scope_id: id(r.scope_id)?,
                            name: r.name,
                        },
                    })
                })
                .collect()
        })
    }

    fn get_home_scope(&self, account_id: &Id) -> Result<Option<Scope>, RepoError> {
        let account_id = i64::from(*account_id);
        self.run(async {
            sqlx::query_as::<_, ScopeRow>(
                "SELECT s.scope_id, s.name
                 FROM scope_member m JOIN scope s ON s.scope_id = m.scope_id
                 WHERE m.account_id = $1 AND m.role = 'owner' ORDER BY s.scope_id LIMIT 1",
            )
            .bind(account_id)
            .fetch_optional(&self.pool)
            .await?
            .map(row_to_scope)
            .transpose()
        })
    }

    fn create_scope(&self, name: &str, owner: &Id) -> Result<Scope, RepoError> {
        let owner = i64::from(*owner);
        self.run(async {
            let mut tx = self.pool.begin().await?;
            let row = sqlx::query_as::<_, ScopeRow>(
                "INSERT INTO scope (name) VALUES ($1) RETURNING scope_id, name",
            )
            .bind(name)
            .fetch_one(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO scope_member (scope_id, account_id, role) VALUES ($1, $2, 'owner')",
            )
            .bind(row.scope_id)
            .bind(owner)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            row_to_scope(row)
        })
    }

    fn rename_scope(&self, scope_id: &Id, name: &str) -> Result<(), RepoError> {
        let scope_id = i64::from(*scope_id);
        self.run(async {
            let done = sqlx::query("UPDATE scope SET name = $1 WHERE scope_id = $2")
                .bind(name)
                .bind(scope_id)
                .execute(&self.pool)
                .await?;
            if done.rows_affected() == 0 {
                return Err(RepoError::NotFound);
            }
            Ok(())
        })
    }

    fn list_members(&self, scope_id: &Id) -> Result<Vec<ScopeMember>, RepoError> {
        let scope_id = i64::from(*scope_id);
        self.run(async {
            let rows = sqlx::query_as::<_, MemberRow>(
                "SELECT a.account_id, a.username, a.kind, m.role
                 FROM scope_member m JOIN account a ON a.account_id = m.account_id
                 WHERE m.scope_id = $1 ORDER BY a.account_id",
            )
            .bind(scope_id)
            .fetch_all(&self.pool)
            .await?;
            rows.into_iter()
                .map(|r| {
                    Ok(ScopeMember {
                        account_id: id(r.account_id)?,
                        username: r.username,
                        kind: r.kind.parse::<UserKind>().map_err(db_err)?,
                        role: role(&r.role)?,
                    })
                })
                .collect()
        })
    }

    fn get_role(&self, scope_id: &Id, account_id: &Id) -> Result<Option<ScopeRole>, RepoError> {
        let (scope_id, account_id) = (i64::from(*scope_id), i64::from(*account_id));
        self.run(async {
            let found: Option<String> = sqlx::query_scalar(
                "SELECT role FROM scope_member WHERE scope_id = $1 AND account_id = $2",
            )
            .bind(scope_id)
            .bind(account_id)
            .fetch_optional(&self.pool)
            .await?;
            found.as_deref().map(role).transpose()
        })
    }

    fn set_member(
        &self,
        scope_id: &Id,
        account_id: &Id,
        member_role: ScopeRole,
    ) -> Result<(), RepoError> {
        let (scope_id, account_id) = (i64::from(*scope_id), i64::from(*account_id));
        self.run(async {
            sqlx::query(
                "INSERT INTO scope_member (scope_id, account_id, role) VALUES ($1, $2, $3)
                 ON CONFLICT (scope_id, account_id) DO UPDATE SET role = excluded.role",
            )
            .bind(scope_id)
            .bind(account_id)
            .bind(member_role.as_str())
            .execute(&self.pool)
            .await?;
            Ok(())
        })
    }

    fn remove_member(&self, scope_id: &Id, account_id: &Id) -> Result<(), RepoError> {
        let (scope_id, account_id) = (i64::from(*scope_id), i64::from(*account_id));
        self.run(async {
            sqlx::query("DELETE FROM scope_member WHERE scope_id = $1 AND account_id = $2")
                .bind(scope_id)
                .bind(account_id)
                .execute(&self.pool)
                .await?;
            Ok(())
        })
    }
}
