//! __NAME__: a Coldforge app. Pages live in app/.

pub mod accounts;
pub mod db;

use coldforge::mail::Mailer;

/// What every page and action can ask for with `State<AppState>`.
#[derive(Clone)]
pub struct AppState {
    /// The __DATABASE__ connection pool.
    pub db: sqlx::__POOL__,
    /// Sends email. Under `coldforge dev` it only shows it, at /_cf/mail.
    pub mail: Mailer,
    /// How often signing in may be tried.
    pub limits: accounts::Limits,
}

impl AppState {
    pub fn new(db: sqlx::__POOL__, mail: Mailer) -> Self {
        Self {
            db,
            mail,
            limits: accounts::Limits::default(),
        }
    }
}

coldforge::app!(state = crate::AppState);
