//! Opens the database, starts the jobs, then serves the app on HOST:PORT, by default
//! 127.0.0.1:3000.

use coldforge::mail::Mailer;
use __LIB__::{AppState, accounts, db};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
    let mail = Mailer::from_env().map_err(|error| error.to_string())?;
    let state = AppState::new(db::connect().await?, mail);
    // `serve` stops them on shutdown, once the job at hand is done.
    accounts::jobs(&state)
        .start()
        .await
        .map_err(|error| error.to_string())?;
    coldforge::serve(__LIB__::router().with_state(state)).await?;
    Ok(())
}
