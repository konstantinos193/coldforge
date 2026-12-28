//! The tables behind the jobs, in SQLite and in Postgres.
//!
//! Every time comes from the database's clock, in milliseconds, so instances whose clocks
//! differ agree on what is due and whose hold has ended.

#[cfg(feature = "postgres")]
use sqlx::{PgConnection, PgPool};
#[cfg(feature = "sqlite")]
use sqlx::{SqliteConnection, SqlitePool};

use crate::Error;

/// A job this worker holds.
pub(super) struct Claimed {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) payload: String,
    pub(super) attempt: u32,
}

/// The columns of a claimed job.
type Row = (String, String, String, i64);

impl From<Row> for Claimed {
    fn from((id, name, payload, attempt): Row) -> Self {
        Self {
            id,
            name,
            payload,
            attempt: u32::try_from(attempt).unwrap_or(u32::MAX),
        }
    }
}

mod sealed {
    pub trait Sealed {}
}

/// A pool of connections to the app's database: `sqlx::SqlitePool` with the `sqlite` feature,
/// `sqlx::PgPool` with `postgres`.
pub trait Database: sealed::Sealed {
    #[doc(hidden)]
    #[allow(private_interfaces)] // Sealed: only this crate implements or calls it.
    fn store(&self) -> Store;
}

/// Where a job is saved: `&mut tx` for a transaction, `&mut *connection`, or `&pool`.
#[diagnostic::on_unimplemented(
    message = "a job cannot be saved in `{Self}`",
    label = "pass `&mut tx` (a transaction), `&mut *connection` or `&pool`",
    note = "the database needs its feature on the `coldforge` crate: `sqlite` or `postgres`"
)]
pub trait Queue: sealed::Sealed + Send {
    #[doc(hidden)]
    fn insert(
        self,
        id: String,
        name: &'static str,
        payload: String,
        delay: i64,
    ) -> impl Future<Output = Result<(), Error>> + Send;
}

/// The database of one [`Jobs`](super::Jobs).
#[derive(Clone, Debug)]
pub(super) enum Store {
    #[cfg(feature = "sqlite")]
    Sqlite(SqlitePool),
    #[cfg(feature = "postgres")]
    Postgres(PgPool),
}

/// The same statement for each database. SQLite's `?1` is Postgres's `$1`, and each has its own
/// clock and way to read a JSON list.
macro_rules! sql {
    (sqlite: $($part:tt)+) => { sql!(@ "?", "CAST(unixepoch('subsec') * 1000 AS INTEGER)", $($part)+) };
    (postgres: $($part:tt)+) => {
        sql!(@ "$", "CAST(extract(epoch FROM clock_timestamp()) * 1000 AS BIGINT)", $($part)+)
    };
    (@ $mark:literal, $now:literal, $($part:tt)+) => { concat!($(sql!(# $mark, $now, $part)),+) };
    (# $mark:literal, $now:literal, NOW) => { $now };
    // Kept as tokens all the way: a number captured as `literal` would no longer match these.
    (# $mark:literal, $now:literal, 1) => { concat!($mark, "1") };
    (# $mark:literal, $now:literal, 2) => { concat!($mark, "2") };
    (# $mark:literal, $now:literal, 3) => { concat!($mark, "3") };
    (# $mark:literal, $now:literal, 4) => { concat!($mark, "4") };
    (# $mark:literal, $now:literal, $text:literal) => { $text };
}

/// Run `$body` with `$pool` bound to the pool and `sql!` parts filled in for its database.
macro_rules! each {
    ($store:expr, $pool:ident, [$($part:tt)+], $statement:ident => $body:expr) => {
        match $store {
            #[cfg(feature = "sqlite")]
            Store::Sqlite($pool) => {
                let $statement = sql!(sqlite: $($part)+);
                $body
            }
            #[cfg(feature = "postgres")]
            Store::Postgres($pool) => {
                let $statement = sql!(postgres: $($part)+);
                $body
            }
        }
    };
}

/// Both databases read these alike: `BIGINT` has SQLite's integer affinity.
const TABLES: [&str; 3] = [
    "CREATE TABLE IF NOT EXISTS _cf_jobs (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        payload TEXT NOT NULL,
        created_at BIGINT NOT NULL,
        run_at BIGINT NOT NULL,
        attempts BIGINT NOT NULL DEFAULT 0,
        locked_by TEXT,
        failed_at BIGINT,
        error TEXT
    )",
    // `run_at` is also when a held job may be taken over, so one index finds both.
    "CREATE INDEX IF NOT EXISTS _cf_jobs_due ON _cf_jobs (run_at) WHERE failed_at IS NULL",
    "CREATE TABLE IF NOT EXISTS _cf_schedules (
        name TEXT PRIMARY KEY,
        spec TEXT NOT NULL,
        next_run BIGINT NOT NULL
    )",
];

impl Store {
    pub(super) async fn create_tables(&self) -> sqlx::Result<()> {
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(pool) => {
                for table in TABLES {
                    sqlx::query(table).execute(pool).await?;
                }
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(pool) => {
                let mut tx = pool.begin().await?;
                // Two instances starting together would both find no table and both make it,
                // which Postgres answers with an error even for IF NOT EXISTS.
                sqlx::query("SELECT pg_advisory_xact_lock(7164129305561)")
                    .execute(&mut *tx)
                    .await?;
                for table in TABLES {
                    sqlx::query(table).execute(&mut *tx).await?;
                }
                tx.commit().await?;
            }
        }
        Ok(())
    }

    pub(super) async fn now(&self) -> sqlx::Result<i64> {
        each!(self, pool, ["SELECT " NOW], sql => sqlx::query_scalar(sql).fetch_one(pool).await)
    }

    /// Take the job that has been due the longest, for `lease` milliseconds. `names` is a JSON
    /// list of the jobs this process knows.
    pub(super) async fn claim(
        &self,
        worker: &str,
        names: &str,
        lease: i64,
    ) -> sqlx::Result<Option<Claimed>> {
        let row: Option<Row> = match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(pool) => {
                // Reading first keeps an idle worker from taking SQLite's one write lock.
                let due: Option<i64> = sqlx::query_scalar(sql!(sqlite:
                    "SELECT 1 FROM _cf_jobs WHERE failed_at IS NULL AND run_at <= " NOW
                    " AND name IN (SELECT value FROM json_each(" 1 ")) LIMIT 1"))
                .bind(names)
                .fetch_optional(pool)
                .await?;
                if due.is_none() {
                    return Ok(None);
                }
                sqlx::query_as(sql!(sqlite:
                    "UPDATE _cf_jobs SET attempts = attempts + 1, locked_by = " 1
                    ", run_at = " NOW " + " 2
                    " WHERE id = (SELECT id FROM _cf_jobs WHERE failed_at IS NULL AND run_at <= "
                    NOW " AND name IN (SELECT value FROM json_each(" 3 "))"
                    " ORDER BY run_at LIMIT 1) RETURNING id, name, payload, attempts"))
                .bind(worker)
                .bind(lease)
                .bind(names)
                .fetch_optional(pool)
                .await?
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(pool) => {
                sqlx::query_as(sql!(postgres:
                    "UPDATE _cf_jobs SET attempts = attempts + 1, locked_by = " 1
                    ", run_at = " NOW " + " 2
                    " WHERE id = (SELECT id FROM _cf_jobs WHERE failed_at IS NULL AND run_at <= "
                    NOW " AND name IN (SELECT jsonb_array_elements_text(CAST(" 3 " AS JSONB)))"
                    " ORDER BY run_at LIMIT 1 FOR UPDATE SKIP LOCKED)"
                    " RETURNING id, name, payload, attempts"))
                .bind(worker)
                .bind(lease)
                .bind(names)
                .fetch_optional(pool)
                .await?
            }
        };
        Ok(row.map(Claimed::from))
    }

    /// Hold a job for `lease` milliseconds more. False when another worker has it.
    pub(super) async fn renew(&self, id: &str, worker: &str, lease: i64) -> sqlx::Result<bool> {
        each!(self, pool, [
            "UPDATE _cf_jobs SET run_at = " NOW " + " 3
            " WHERE id = " 1 " AND locked_by = " 2
        ], sql => Ok(sqlx::query(sql).bind(id).bind(worker).bind(lease)
            .execute(pool).await?.rows_affected() == 1))
    }

    /// The job is done: it leaves the table.
    pub(super) async fn finish(&self, id: &str, worker: &str) -> sqlx::Result<()> {
        each!(self, pool, [
            "DELETE FROM _cf_jobs WHERE id = " 1 " AND locked_by = " 2
        ], sql => sqlx::query(sql).bind(id).bind(worker).execute(pool).await.map(|_| ()))
    }

    /// The job failed: try it again `delay` milliseconds from now, or never.
    pub(super) async fn fail(
        &self,
        id: &str,
        worker: &str,
        delay: Option<i64>,
        error: &str,
    ) -> sqlx::Result<()> {
        each!(self, pool, [
            "UPDATE _cf_jobs SET locked_by = NULL, error = " 3
            ", run_at = " NOW " + COALESCE(" 4 ", 0)"
            ", failed_at = CASE WHEN " 4 " IS NULL THEN " NOW " END"
            " WHERE id = " 1 " AND locked_by = " 2
        ], sql => sqlx::query(sql).bind(id).bind(worker).bind(error).bind(delay)
            .execute(pool).await.map(|_| ()))
    }

    /// Note a schedule, keeping the next run it already has unless its times changed.
    pub(super) async fn plan(&self, name: &str, spec: &str, next: i64) -> sqlx::Result<()> {
        each!(self, pool, [
            "INSERT INTO _cf_schedules (name, spec, next_run) VALUES (" 1 ", " 2 ", " 3 ")"
            " ON CONFLICT (name) DO UPDATE SET spec = excluded.spec, next_run = excluded.next_run"
            " WHERE _cf_schedules.spec <> excluded.spec"
        ], sql => sqlx::query(sql).bind(name).bind(spec).bind(next)
            .execute(pool).await.map(|_| ()))
    }

    /// The time, and the schedules that should have run by it, each with the time it was due.
    pub(super) async fn due_schedules(&self) -> sqlx::Result<(i64, Vec<(String, i64)>)> {
        let due = each!(self, pool, [
            "SELECT name, next_run FROM _cf_schedules WHERE next_run <= " NOW
        ], sql => sqlx::query_as(sql).fetch_all(pool).await?);
        let now = if due.is_empty() { 0 } else { self.now().await? };
        Ok((now, due))
    }

    /// Queue a scheduled job and move its schedule on, unless another instance just did.
    pub(super) async fn run_schedule(
        &self,
        name: &'static str,
        was: i64,
        next: i64,
        id: &str,
        payload: &str,
    ) -> Result<(), Error> {
        each!(self, pool, [
            "UPDATE _cf_schedules SET next_run = " 3 " WHERE name = " 1 " AND next_run = " 2
        ], sql => {
            let mut tx = pool.begin().await?;
            let moved = sqlx::query(sql).bind(name).bind(was).bind(next).execute(&mut *tx).await?;
            if moved.rows_affected() == 1 {
                (&mut *tx).insert(id.to_owned(), name, payload.to_owned(), 0).await?;
                tx.commit().await?;
            }
            Ok(())
        })
    }
}

macro_rules! database {
    ($feature:literal, $kind:ident, $sql:ident, $database:ty, $pool:ty, $connection:ty) => {
        #[cfg(feature = $feature)]
        impl sealed::Sealed for $pool {}

        #[cfg(feature = $feature)]
        impl Database for $pool {
            #[allow(private_interfaces)]
            fn store(&self) -> Store {
                Store::$kind(self.clone())
            }
        }

        #[cfg(feature = $feature)]
        impl sealed::Sealed for &$pool {}

        #[cfg(feature = $feature)]
        impl Queue for &$pool {
            async fn insert(
                self,
                id: String,
                name: &'static str,
                payload: String,
                delay: i64,
            ) -> Result<(), Error> {
                let mut connection = self.acquire().await?;
                (&mut *connection).insert(id, name, payload, delay).await
            }
        }

        #[cfg(feature = $feature)]
        impl sealed::Sealed for &mut sqlx::Transaction<'_, $database> {}

        #[cfg(feature = $feature)]
        impl Queue for &mut sqlx::Transaction<'_, $database> {
            async fn insert(
                self,
                id: String,
                name: &'static str,
                payload: String,
                delay: i64,
            ) -> Result<(), Error> {
                (&mut **self).insert(id, name, payload, delay).await
            }
        }

        #[cfg(feature = $feature)]
        impl sealed::Sealed for &mut $connection {}

        #[cfg(feature = $feature)]
        impl Queue for &mut $connection {
            async fn insert(
                self,
                id: String,
                name: &'static str,
                payload: String,
                delay: i64,
            ) -> Result<(), Error> {
                sqlx::query(sql!($sql:
                    "INSERT INTO _cf_jobs (id, name, payload, created_at, run_at) VALUES ("
                    1 ", " 2 ", " 3 ", " NOW ", " NOW " + " 4 ")"))
                .bind(id)
                .bind(name)
                .bind(payload)
                .bind(delay)
                .execute(self)
                .await?;
                Ok(())
            }
        }
    };
}

database!(
    "sqlite",
    Sqlite,
    sqlite,
    sqlx::Sqlite,
    SqlitePool,
    SqliteConnection
);
database!(
    "postgres",
    Postgres,
    postgres,
    sqlx::Postgres,
    PgPool,
    PgConnection
);
