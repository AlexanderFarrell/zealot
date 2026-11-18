//! A pool handle that joins the open change set's transaction.
//!
//! Every repo holds a [`Db`] instead of a bare pool. Outside a change set it
//! behaves exactly like the pool. While a change set is open on this thread
//! (see [`Db::begin_change_set`]), every query from every repo runs on the
//! change set's one connection, inside its one transaction. A service
//! mutation that spans several repos therefore commits or rolls back as a
//! whole, and later reads in the same change set see its own writes.
//!
//! Repos run their queries with `block_in_place` + `block_on` on the calling
//! thread, and a change set never awaits between its start and its end, so a
//! thread-local slot is enough to find the open transaction.

use std::{
    any::Any,
    cell::RefCell,
    fmt,
    ops::{Deref, DerefMut},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use either::Either;
use futures_core::{future::BoxFuture, stream::BoxStream};
use futures_util::{FutureExt, StreamExt, stream};
use sqlx::{
    Database, Describe, Error, Execute, Executor, Pool, Transaction, pool::PoolConnection,
};
use tokio::sync::{Mutex, OwnedMutexGuard};

static NEXT_KEY: AtomicUsize = AtomicUsize::new(1);

/// The open change set on this thread: which `Db` it belongs to, its shared
/// connection, how deeply it is nested, and whether an inner transaction was
/// abandoned (which forces a rollback).
struct Open {
    key: usize,
    conn: Arc<dyn Any + Send + Sync>,
    depth: u32,
    poisoned: bool,
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

/// The pool, plus an identity so a change set opened on one database is
/// never joined by queries for another (tests open several at once).
pub struct Db<DB: Database> {
    pool: Pool<DB>,
    key: usize,
}

impl<DB: Database> Clone for Db<DB> {
    fn clone(&self) -> Self {
        Self {
            pool: self.pool.clone(),
            key: self.key,
        }
    }
}

impl<DB: Database> fmt::Debug for Db<DB> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Db").field("key", &self.key).finish()
    }
}

type Shared<DB> = Arc<Mutex<PoolConnection<DB>>>;

fn poison_open(key: usize) {
    OPEN.with(|open| {
        if let Some(open) = open.borrow_mut().as_mut()
            && open.key == key
        {
            open.poisoned = true;
        }
    });
}

impl<DB: Database> Db<DB> {
    pub fn new(pool: Pool<DB>) -> Self {
        Self {
            pool,
            key: NEXT_KEY.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// The underlying pool, for work that must not join a change set
    /// (migrations, backups).
    pub fn pool(&self) -> &Pool<DB> {
        &self.pool
    }

    fn shared(&self) -> Option<Shared<DB>> {
        OPEN.with(|open| {
            let open = open.borrow();
            let open = open.as_ref()?;
            if open.key != self.key {
                return None;
            }
            Arc::clone(&open.conn).downcast::<Mutex<PoolConnection<DB>>>().ok()
        })
    }

    /// Whether a change set is open on this thread for this database.
    pub fn in_change_set(&self) -> bool {
        self.shared().is_some()
    }

    /// Open a change set's transaction on this thread, or join the one that
    /// is already open (nesting). `begin_sql` is `BEGIN IMMEDIATE` on SQLite,
    /// so the write lock is taken up front, and `BEGIN` on Postgres.
    pub async fn begin_change_set(&self, begin_sql: &str) -> Result<(), Error>
    where
        for<'c> &'c mut DB::Connection: Executor<'c, Database = DB>,
    {
        let joined = OPEN.with(|open| {
            let mut open = open.borrow_mut();
            match open.as_mut() {
                Some(open) if open.key == self.key => {
                    open.depth += 1;
                    Ok(true)
                }
                Some(_) => Err(Error::Protocol(
                    "a change set is already open on another database".into(),
                )),
                None => Ok(false),
            }
        })?;
        if joined {
            return Ok(());
        }
        let mut conn = self.pool.acquire().await?;
        sqlx::raw_sql(begin_sql).execute(&mut *conn).await?;
        let conn: Shared<DB> = Arc::new(Mutex::new(conn));
        OPEN.with(|open| {
            *open.borrow_mut() = Some(Open {
                key: self.key,
                conn,
                depth: 1,
                poisoned: false,
            })
        });
        Ok(())
    }

    /// Leave the change set. The outermost end commits (or rolls back when
    /// `commit` is false or an inner transaction was abandoned); inner ends
    /// only unwind the nesting. Returns whether the outermost end committed.
    pub async fn end_change_set(&self, commit: bool) -> Result<bool, Error>
    where
        for<'c> &'c mut DB::Connection: Executor<'c, Database = DB>,
    {
        let taken = OPEN.with(|open| {
            let mut slot = open.borrow_mut();
            let current = slot.as_mut()?;
            if current.key != self.key {
                return None;
            }
            if !commit {
                current.poisoned = true;
            }
            current.depth -= 1;
            if current.depth > 0 {
                return None;
            }
            slot.take()
        });
        let Some(open) = taken else {
            return Ok(false);
        };
        let conn = open
            .conn
            .downcast::<Mutex<PoolConnection<DB>>>()
            .map_err(|_| Error::Protocol("change set connection has the wrong type".into()))?;
        let mut conn = conn.lock().await;
        if open.poisoned {
            sqlx::raw_sql("ROLLBACK").execute(&mut **conn).await?;
            Ok(false)
        } else {
            sqlx::raw_sql("COMMIT").execute(&mut **conn).await?;
            Ok(true)
        }
    }

    /// Start a transaction. Inside a change set this joins the change set's
    /// transaction: committing it does nothing, and dropping it uncommitted
    /// makes the whole change set roll back.
    pub async fn begin(&self) -> Result<DbTx<DB>, Error> {
        match self.shared() {
            Some(shared) => Ok(DbTx::Joined {
                guard: shared.lock_owned().await,
                key: self.key,
                done: false,
            }),
            None => Ok(DbTx::Own(Some(self.pool.begin().await?))),
        }
    }
}

/// A transaction from [`Db::begin`]: its own, or the change set's.
pub enum DbTx<DB: Database> {
    Own(Option<Transaction<'static, DB>>),
    Joined {
        guard: OwnedMutexGuard<PoolConnection<DB>>,
        key: usize,
        done: bool,
    },
}

impl<DB: Database> DbTx<DB> {
    pub async fn commit(mut self) -> Result<(), Error> {
        match &mut self {
            DbTx::Own(tx) => match tx.take() {
                Some(tx) => tx.commit().await,
                None => Ok(()),
            },
            DbTx::Joined { done, .. } => {
                *done = true;
                Ok(())
            }
        }
    }

    pub async fn rollback(mut self) -> Result<(), Error> {
        match &mut self {
            DbTx::Own(tx) => match tx.take() {
                Some(tx) => tx.rollback().await,
                None => Ok(()),
            },
            DbTx::Joined { key, done, .. } => {
                *done = true;
                poison_open(*key);
                Ok(())
            }
        }
    }
}

impl<DB: Database> Drop for DbTx<DB> {
    fn drop(&mut self) {
        if let DbTx::Joined { key, done, .. } = self
            && !*done
        {
            poison_open(*key);
        }
    }
}

impl<DB: Database> Deref for DbTx<DB> {
    type Target = DB::Connection;
    fn deref(&self) -> &Self::Target {
        match self {
            DbTx::Own(tx) => tx.as_ref().expect("transaction already finished"),
            DbTx::Joined { guard, .. } => guard,
        }
    }
}

impl<DB: Database> DerefMut for DbTx<DB> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            DbTx::Own(tx) => tx.as_mut().expect("transaction already finished"),
            DbTx::Joined { guard, .. } => guard,
        }
    }
}

impl<'p, DB: Database> Executor<'p> for &'_ Db<DB>
where
    for<'c> &'c mut DB::Connection: Executor<'c, Database = DB>,
{
    type Database = DB;

    fn fetch_many<'e, 'q: 'e, E>(
        self,
        query: E,
    ) -> BoxStream<'e, Result<Either<DB::QueryResult, DB::Row>, Error>>
    where
        E: 'q + Execute<'q, Self::Database>,
    {
        match self.shared() {
            None => self.pool.fetch_many(query),
            Some(shared) => async move {
                let mut conn = shared.lock_owned().await;
                let items: Vec<_> = (&mut **conn).fetch_many(query).collect().await;
                stream::iter(items)
            }
            .flatten_stream()
            .boxed(),
        }
    }

    fn fetch_optional<'e, 'q: 'e, E>(
        self,
        query: E,
    ) -> BoxFuture<'e, Result<Option<DB::Row>, Error>>
    where
        E: 'q + Execute<'q, Self::Database>,
    {
        match self.shared() {
            None => self.pool.fetch_optional(query),
            Some(shared) => async move {
                let mut conn = shared.lock_owned().await;
                (&mut **conn).fetch_optional(query).await
            }
            .boxed(),
        }
    }

    fn prepare_with<'e, 'q: 'e>(
        self,
        sql: &'q str,
        parameters: &'e [DB::TypeInfo],
    ) -> BoxFuture<'e, Result<DB::Statement<'q>, Error>> {
        match self.shared() {
            None => self.pool.prepare_with(sql, parameters),
            Some(shared) => async move {
                let mut conn = shared.lock_owned().await;
                (&mut **conn).prepare_with(sql, parameters).await
            }
            .boxed(),
        }
    }

    fn describe<'e, 'q: 'e>(self, sql: &'q str) -> BoxFuture<'e, Result<Describe<DB>, Error>> {
        match self.shared() {
            None => self.pool.describe(sql),
            Some(shared) => async move {
                let mut conn = shared.lock_owned().await;
                (&mut **conn).describe(sql).await
            }
            .boxed(),
        }
    }
}

pub type SqliteDb = Db<sqlx::Sqlite>;
pub type PgDb = Db<sqlx::Postgres>;

impl<DB: Database> From<Pool<DB>> for Db<DB> {
    fn from(pool: Pool<DB>) -> Self {
        Db::new(pool)
    }
}
