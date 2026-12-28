//! Background jobs against real databases: the same tests on SQLite and on Postgres.
//!
//! Postgres needs a server: `COLDFORGE_TEST_POSTGRES_URL=postgres://postgres@127.0.0.1:5432`,
//! where each test makes a database of its own. Without it those tests pass without running,
//! unless `COLDFORGE_REQUIRE_POSTGRES` is set.

#![cfg(any(feature = "sqlite", feature = "postgres"))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use coldforge_server::Error;
use coldforge_server::jobs::{self, Job, Jobs, Run, Schedule};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

/// What the jobs of one test did.
#[derive(Clone, Default)]
struct Log {
    runs: Arc<Mutex<Vec<(String, u32, String)>>>,
    running: Arc<AtomicUsize>,
    most: Arc<AtomicUsize>,
}

impl Log {
    async fn notes(&self) -> Vec<String> {
        self.runs
            .lock()
            .await
            .iter()
            .map(|run| run.2.clone())
            .collect()
    }

    async fn wait_for(&self, count: usize) {
        let start = Instant::now();
        while self.runs.lock().await.len() < count {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "waited for {count} runs"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// Writes its note down, taking `millis` to do it.
#[derive(Serialize, Deserialize)]
struct Note {
    text: String,
    millis: u64,
}

fn note(text: &str) -> Note {
    Note {
        text: text.to_owned(),
        millis: 0,
    }
}

impl Job for Note {
    const NAME: &'static str = "note";
    type State = Log;

    async fn run(self, log: &Log, run: &Run) -> Result<(), Error> {
        let running = log.running.fetch_add(1, Ordering::SeqCst) + 1;
        log.most.fetch_max(running, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(self.millis)).await;
        log.running.fetch_sub(1, Ordering::SeqCst);
        log.runs
            .lock()
            .await
            .push((run.id().to_owned(), run.attempt(), self.text));
        Ok(())
    }
}

/// Fails each time, by an error or a panic.
#[derive(Serialize, Deserialize)]
struct Fails {
    panic: bool,
}

impl Job for Fails {
    const NAME: &'static str = "fails";
    const ATTEMPTS: u32 = 2;
    type State = Log;

    async fn run(self, log: &Log, run: &Run) -> Result<(), Error> {
        log.runs
            .lock()
            .await
            .push((run.id().to_owned(), run.attempt(), String::new()));
        assert!(!self.panic, "on purpose");
        Err(Error::internal("the printer is on fire"))
    }
}

/// A job that no instance in these tests registers.
#[derive(Serialize, Deserialize)]
struct Unknown {}

impl Job for Unknown {
    const NAME: &'static str = "unknown";
    type State = Log;

    async fn run(self, _: &Log, _: &Run) -> Result<(), Error> {
        Ok(())
    }
}

#[cfg(feature = "sqlite")]
mod sqlite {
    use super::*;

    type Pool = sqlx::SqlitePool;

    /// A file, not `:memory:`: instances and connections share it as a deployed app's do.
    async fn database() -> Option<(Pool, tempfile::TempDir)> {
        use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
        let directory = tempfile::tempdir().unwrap();
        let options = SqliteConnectOptions::new()
            .filename(directory.path().join("app.db"))
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal);
        let pool = SqlitePoolOptions::new()
            .connect_with(options)
            .await
            .unwrap();
        Some((pool, directory))
    }

    include!("jobs/suite.rs");
}

#[cfg(feature = "postgres")]
mod postgres {
    use super::*;

    type Pool = sqlx::PgPool;

    async fn database() -> Option<(Pool, ())> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let Ok(url) = std::env::var("COLDFORGE_TEST_POSTGRES_URL") else {
            assert!(
                std::env::var_os("COLDFORGE_REQUIRE_POSTGRES").is_none(),
                "COLDFORGE_TEST_POSTGRES_URL is not set"
            );
            return None;
        };
        let name = format!(
            "cf_jobs_{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        );
        let server: sqlx::postgres::PgConnectOptions = url.parse().unwrap();
        let admin = Pool::connect_with(server.clone().database("postgres"))
            .await
            .unwrap();
        // The name is made above from two numbers.
        for statement in [
            format!("DROP DATABASE IF EXISTS {name}"),
            format!("CREATE DATABASE {name}"),
        ] {
            sqlx::query(sqlx::AssertSqlSafe(statement))
                .execute(&admin)
                .await
                .unwrap();
        }
        admin.close().await;
        Some((
            Pool::connect_with(server.database(&name)).await.unwrap(),
            (),
        ))
    }

    include!("jobs/suite.rs");
}
