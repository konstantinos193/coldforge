//! The database: where it is, and connecting to it with its migrations applied.

use std::error::Error;
use std::time::Duration;

use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

/// Used when `DATABASE_URL` is not set.
const DEFAULT_URL: &str = "postgres://postgres:postgres@localhost:5432/postgres";

/// Connect to the database named by `DATABASE_URL`, then apply every file in `migrations/` that has
/// not run yet. Instances that start together wait for each other.
///
/// The migrations are embedded in the binary at build time, so a deployed app needs no
/// `migrations/` folder next to it.
///
/// # Errors
///
/// When the URL is invalid, the database cannot be reached or a migration fails. The app should
/// not start then.
pub async fn connect() -> Result<PgPool, Box<dyn Error + Send + Sync>> {
    let url = std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_URL.to_owned());
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(10))
        .connect(&url)
        .await?;
    sqlx::migrate!().run(&pool).await?;
    Ok(pool)
}
