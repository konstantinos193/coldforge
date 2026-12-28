//! Accounts: who is signed in, and the emailed links that open an account or give it a new
//! password. The pages are in `app/sign-up`, `app/sign-in`, `app/forgot-password`,
//! `app/choose-password` and `app/account`.
//!
//! An account exists once someone followed the link sent to its address and chose a password
//! there, so nobody can open one with an address that is not theirs. No form says whether an
//! address has an account: that is only ever in the email.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use coldforge::accounts::{Attempts, Token, check_password, hash_password};
use coldforge::axum::extract::{FromRequestParts, OptionalFromRequestParts};
use coldforge::axum::http::request::Parts;
use coldforge::axum::response::{IntoResponse, Response};
use coldforge::jobs::{self, Job, Jobs, Run};
use coldforge::mail::Email;
use coldforge::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{AppState, Route};

/// Where the session keeps the account's id and version.
const SESSION_KEY: &str = "account";
/// How long an emailed link works.
const LINK_LIFETIME: Duration = Duration::from_secs(60 * 60);
const HOUR: Duration = Duration::from_secs(60 * 60);

/// Whoever is signed in. Take it as an argument in a page, layout, action or `guard.rs`: visitors
/// who are not signed in are sent to the sign-in page. Take `Option<User>` to let them in.
#[derive(Clone, Debug)]
pub struct User {
    pub id: i64,
    pub email: String,
}

impl User {
    async fn find(parts: &mut Parts, state: &AppState) -> Result<Option<Self>, Response> {
        // The guard has looked already.
        if let Some(user) = parts.extensions.get::<Self>() {
            return Ok(Some(user.clone()));
        }
        let session =
            <Session as FromRequestParts<AppState>>::from_request_parts(parts, state).await?;
        let Some((id, version)) = session.get::<(i64, i64)>(SESSION_KEY) else {
            return Ok(None);
        };
        // The version goes up to sign out everywhere: older sessions then find nothing here.
        let email = sqlx::query_scalar("SELECT email FROM accounts WHERE id = $1 AND version = $2")
            .bind(id)
            .bind(version)
            .fetch_optional(&state.db)
            .await
            .map_err(|error| Error::from(error).into_response())?;
        let user = email.map(|email| Self { id, email });
        if let Some(user) = &user {
            parts.extensions.insert(user.clone());
        }
        Ok(user)
    }
}

impl FromRequestParts<AppState> for User {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        match Self::find(parts, state).await {
            Ok(Some(user)) => Ok(user),
            Ok(None) => Err(Redirect::to(Route::SignIn).into_response()),
            Err(response) => Err(response),
        }
    }
}

impl OptionalFromRequestParts<AppState> for User {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Option<Self>, Response> {
        Self::find(parts, state).await
    }
}

/// How often signing in and asking for a link may be tried: a few times for one visitor and
/// address, and more for an address from everywhere, since anyone can use those up. One visitor
/// also gets few links in all, or they could have the app write to any number of strangers.
#[derive(Clone, Debug)]
pub struct Limits {
    sign_in: Attempts,
    sign_in_from: Attempts,
    link: Attempts,
    link_from: Attempts,
    links_from: Attempts,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            sign_in: Attempts::new(200, HOUR),
            sign_in_from: Attempts::new(10, HOUR / 4),
            link: Attempts::new(20, HOUR),
            link_from: Attempts::new(5, HOUR),
            links_from: Attempts::new(30, HOUR),
        }
    }
}

/// One address is one account, however it is typed.
fn normal(email: &str) -> String {
    email.trim().to_lowercase()
}

fn now() -> i64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
}

/// Sign in, or say that the email and password do not match, without saying which is wrong.
pub async fn sign_in(
    state: &AppState,
    session: &Session,
    client: ClientIp,
    email: &str,
    password: String,
) -> Result<()> {
    let email = normal(email);
    state.limits.sign_in_from.check_from(&email, client)?;
    state.limits.sign_in.check(&email)?;
    let account: Option<(i64, i64, String)> =
        sqlx::query_as("SELECT id, version, password FROM accounts WHERE email = $1")
            .bind(&email)
            .fetch_optional(&state.db)
            .await?;
    // Checked without an account too, so both take the same time.
    let stored = account.as_ref().map(|(_, _, password)| password.as_str());
    let matches = check_password(password, stored).await?;
    match account {
        Some((id, version, _)) if matches => start_session(session, id, version),
        _ => Err(Invalid::message("That email and password do not match.").into()),
    }
}

/// A new session identity on every sign-in, so one planted before it is worth nothing.
fn start_session(session: &Session, id: i64, version: i64) -> Result<()> {
    session.renew();
    session.insert(SESSION_KEY, (id, version))
}

/// End every session of the account, on every device.
pub async fn sign_out_everywhere(state: &AppState, user: &User) -> Result<()> {
    sqlx::query("UPDATE accounts SET version = version + 1 WHERE id = $1")
        .bind(user.id)
        .execute(&state.db)
        .await?;
    Ok(())
}

/// Why someone asks for a link.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum Reason {
    SignUp,
    Forgot,
}

/// Queue the email with a link. Looking for the account is left to the job, so the answer and
/// the time it takes are the same with and without one.
pub async fn ask_for_link(
    state: &AppState,
    client: ClientIp,
    email: &str,
    reason: Reason,
) -> Result<()> {
    let email = normal(email);
    state.limits.links_from.check_client(client)?;
    state.limits.link_from.check_from(&email, client)?;
    state.limits.link.check(&email)?;
    jobs::enqueue(&state.db, &SendLink { email, reason }).await
}

/// Emails a link to choose a password with. The link is made here and not when it is queued:
/// the jobs table never holds one.
#[derive(Serialize, Deserialize)]
struct SendLink {
    email: String,
    reason: Reason,
}

impl Job for SendLink {
    const NAME: &'static str = "send-account-link";
    type State = AppState;

    async fn run(self, state: &AppState, run: &Run) -> Result<()> {
        let account: Option<i64> = sqlx::query_scalar("SELECT id FROM accounts WHERE email = $1")
            .bind(&self.email)
            .fetch_optional(&state.db)
            .await?;
        let (subject, text, button) = match (self.reason, account) {
            (Reason::SignUp, None) => (
                "Confirm your email",
                "Confirm this address by choosing a password for your new account.",
                "Choose a password",
            ),
            (Reason::SignUp, Some(_)) => (
                "You already have an account",
                "Someone tried to sign up with this address, which has an account. If you forgot \
                 the password, choose a new one.",
                "Choose a new password",
            ),
            (Reason::Forgot, Some(_)) => (
                "Choose a new password",
                "Someone asked for a new password for your account.",
                "Choose a new password",
            ),
            // Nobody to write to.
            (Reason::Forgot, None) => return Ok(()),
        };

        let token = Token::new()?;
        let expires_at = now() + LINK_LIFETIME.as_secs() as i64;
        sqlx::query("DELETE FROM account_links WHERE expires_at <= $1")
            .bind(now())
            .execute(&state.db)
            .await?;
        sqlx::query("INSERT INTO account_links (token, email, expires_at) VALUES ($1, $2, $3)")
            .bind(token.stored())
            .bind(&self.email)
            .bind(expires_at)
            .execute(&state.db)
            .await?;

        let link = state.mail.url(Route::ChoosePasswordToken {
            token: token.secret().to_owned(),
        });
        let body = view! {
            <p>{text}</p>
            <p><a href={link}>{button}</a></p>
            <p>"The link works once, for an hour. If this was not you, ignore this email."</p>
        };
        state
            .mail
            .send(Email::new(self.email, subject, body).once(run))
            .await
    }
}

/// The jobs this file queues. `src/main.rs` starts them.
pub fn jobs(state: &AppState) -> Jobs<AppState> {
    Jobs::new(&state.db, state.clone()).register::<SendLink>()
}

/// Whose link this is, while it works. Looking does not use it up: mail scanners look too.
pub async fn link_email(state: &AppState, secret: &str) -> Result<Option<String>> {
    let email =
        sqlx::query_scalar("SELECT email FROM account_links WHERE token = $1 AND expires_at > $2")
            .bind(Token::stored_for(secret))
            .bind(now())
            .fetch_optional(&state.db)
            .await?;
    Ok(email)
}

/// Use a link up: open the account or change its password, sign out everywhere else, and sign
/// in here.
pub async fn choose_password(
    state: &AppState,
    session: &Session,
    secret: &str,
    password: String,
) -> Result<()> {
    let gone = || Invalid::message("This link was used or is too old. Ask for a new one.");
    // Before the hash, which is slow on purpose.
    link_email(state, secret).await?.ok_or_else(gone)?;
    let password = hash_password(password).await?;

    let mut tx = state.db.begin().await?;
    // Deleting it is what uses it: of two requests with one link, only one finds the row.
    let email: Option<String> = sqlx::query_scalar(
        "DELETE FROM account_links WHERE token = $1 AND expires_at > $2 RETURNING email",
    )
    .bind(Token::stored_for(secret))
    .bind(now())
    .fetch_optional(&mut *tx)
    .await?;
    let email = email.ok_or_else(gone)?;
    let (id, version): (i64, i64) = sqlx::query_as(
        "INSERT INTO accounts (email, password) VALUES ($1, $2)
         ON CONFLICT (email) DO UPDATE
         SET password = excluded.password, version = accounts.version + 1
         RETURNING id, version",
    )
    .bind(&email)
    .bind(password)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM account_links WHERE email = $1")
        .bind(&email)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    start_session(session, id, version)
}
