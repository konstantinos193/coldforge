//! What pages with accounts need and should not write themselves: passwords, one-time links and
//! attempt limits. `coldforge new my-app --db sqlite --auth` writes the pages that use them.
//!
//! - [`hash_password`] and [`check_password`] use Argon2id, away from the threads that answer
//!   requests. Checking takes the same time whether or not the account exists.
//! - [`Token`] is a secret for a link in an email. The database keeps only its hash.
//! - [`Attempts`] limits tries per account, on top of the limit per visitor every action has.
//!
//! ```ignore
//! state.attempts.check_from(&form.email, client)?;
//! let account = find(&state.db, &form.email).await?;
//! let stored = account.as_ref().map(|account| account.password.as_str());
//! if !accounts::check_password(form.password, stored).await? {
//!     return Err(Invalid::message("That email and password do not match").into());
//! }
//! ```

use std::fmt;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use argon2::password_hash::phc::PasswordHash;
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::rate_limit::{Limiter, MAX_CLIENTS, key as client_key};
use crate::{ClientIp, Error, Invalid};

/// A password nobody has, hashed as [`hash_password`] does: checked when there is no account, so
/// that takes as long as a wrong password.
const NOBODY: &str = "$argon2id$v=19$m=19456,t=2,p=1$bm9ib2R5bm9ib2R5bm9ibw$3Jsm/ZfNsKvZxFBEuZmHfVnKmPmVXdDqVJxGg3SgDPw";

/// Hash a password for the database, with Argon2id and a random salt.
///
/// # Errors
///
/// When the system has no randomness, or too many passwords are waiting already: `503`.
pub async fn hash_password(password: impl Into<String>) -> Result<String, Error> {
    let password = password.into();
    away(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|hash| hash.to_string())
            .map_err(|error| Error::internal(format!("could not hash a password: {error}")))
    })
    .await
}

/// Is this the password `stored` was made from by [`hash_password`]? Pass `None` when there is no
/// such account: the answer is no, and takes as long.
///
/// # Errors
///
/// When `stored` is not such a hash, or too many passwords are waiting already: `503`.
pub async fn check_password(
    password: impl Into<String>,
    stored: Option<&str>,
) -> Result<bool, Error> {
    let password = password.into();
    let known = stored.is_some();
    let stored = stored.unwrap_or(NOBODY).to_owned();
    away(move || {
        use argon2::password_hash::Error as Wrong;
        let broken = |error| Error::internal(format!("a stored password hash is broken: {error}"));
        let hash = PasswordHash::new(&stored).map_err(|error| broken(error.to_string()))?;
        match Argon2::default().verify_password(password.as_bytes(), &hash) {
            Ok(()) => Ok(known),
            Err(Wrong::PasswordInvalid) => Ok(false),
            Err(error) => Err(broken(error.to_string())),
        }
    })
    .await
}

/// The most requests hashing or waiting to, whatever the machine: half of the requests production
/// answers at once by default, so a flood of sign-ins leaves room for every other page.
const MAX_QUEUE: usize = 32;

/// Run `work` on the threads for blocking work, a few at a time.
async fn away<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    static TURNS: OnceLock<Turns> = OnceLock::new();
    TURNS
        .get_or_init(|| {
            let cores = std::thread::available_parallelism().map_or(1, usize::from);
            Turns::new(cores.min(MAX_QUEUE), (cores * 4).min(MAX_QUEUE))
        })
        .run(work)
        .await
}

/// Lets as many passwords be hashed at once as there are cores, since each takes about 20 MB of
/// memory, and a few more wait. The rest are refused: every one that waits holds a request open.
struct Turns {
    running: Arc<Semaphore>,
    queue: Arc<Semaphore>,
}

impl Turns {
    /// `queue` counts the running ones too.
    fn new(running: usize, queue: usize) -> Self {
        Self {
            running: Arc::new(Semaphore::new(running)),
            queue: Arc::new(Semaphore::new(queue)),
        }
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let Ok(place) = Arc::clone(&self.queue).try_acquire_owned() else {
            return Err(Error::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "Too many people are signing in right now. Try again in a moment.",
            ));
        };
        let turn = Arc::clone(&self.running).acquire_owned().await?;
        tokio::task::spawn_blocking(move || {
            // Held by the work itself: a visitor who leaves does not free them early.
            let _held = (place, turn);
            work()
        })
        .await?
    }
}

/// A secret for a link in an email, such as "choose a new password".
///
/// The link carries [`secret`](Self::secret); the database keeps [`stored`](Self::stored), which
/// cannot be turned back into it, so reading the table opens no account. Keep it with a time it
/// expires at, and delete the row as it is used:
///
/// ```ignore
/// let account: Option<i64> = sqlx::query_scalar(
///     "DELETE FROM links WHERE token = $1 AND expires_at > $2 RETURNING account_id",
/// )
/// .bind(Token::stored_for(&secret))
/// ```
#[derive(Clone)]
pub struct Token {
    secret: String,
}

impl Token {
    /// A new one: 256 random bits.
    ///
    /// # Errors
    ///
    /// When the system has no randomness.
    pub fn new() -> Result<Self, Error> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes)
            .map_err(|error| Error::internal(format!("no randomness for a token: {error}")))?;
        Ok(Self {
            secret: URL_SAFE_NO_PAD.encode(bytes),
        })
    }

    /// What goes in the link. It fits in a URL as it is.
    #[must_use]
    pub fn secret(&self) -> &str {
        &self.secret
    }

    /// What goes in the database.
    #[must_use]
    pub fn stored(&self) -> String {
        Self::stored_for(&self.secret)
    }

    /// What the database has for the secret of a link someone opened.
    #[must_use]
    pub fn stored_for(secret: &str) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(secret))
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Token").finish_non_exhaustive()
    }
}

/// How often something may be tried, counted per account. Cheap to clone: keep it in the app's
/// state.
///
/// Each key may be tried `limit` times at once, and gets its tries back evenly over the time.
/// It counts in this process's memory: each instance of the app counts on its own.
#[derive(Clone)]
pub struct Attempts(Arc<Limiter<[u8; 32]>>);

impl Attempts {
    /// `limit` tries per `time`, at least one.
    #[must_use]
    pub fn new(limit: u32, time: Duration) -> Self {
        let limit = f64::from(limit.max(1));
        let seconds = time.as_secs_f64().max(1.0);
        Self(Arc::new(Limiter::new(limit, limit / seconds, MAX_CLIENTS)))
    }

    /// Count a try for `account`, usually the email someone typed. Upper and lower case and spaces
    /// around it make no difference.
    ///
    /// Anyone can use up the tries of an account they know the email of. So keep this limit high,
    /// and a low one with [`check_from`](Self::check_from).
    ///
    /// # Errors
    ///
    /// When the tries are used up: a message for the form that says how long to wait.
    pub fn check(&self, account: &str) -> Result<(), Invalid> {
        self.take(account, "")
    }

    /// Count a try for `account` by this visitor alone: others can still sign in to it.
    ///
    /// # Errors
    ///
    /// As [`check`](Self::check).
    pub fn check_from(&self, account: &str, ClientIp(client): ClientIp) -> Result<(), Invalid> {
        let client = client.map_or_else(
            || "unknown".to_owned(),
            |client| client_key(client).to_string(),
        );
        self.take(account, &client)
    }

    /// Count a try by this visitor, whatever the account: against someone who goes through many
    /// addresses, such as to have your app send them all an email.
    ///
    /// # Errors
    ///
    /// As [`check`](Self::check).
    pub fn check_client(&self, client: ClientIp) -> Result<(), Invalid> {
        self.check_from("", client)
    }

    fn take(&self, account: &str, client: &str) -> Result<(), Invalid> {
        // Hashed, so what someone typed takes the same little memory however long it is.
        let mut hash = Sha256::new();
        hash.update(client);
        hash.update([0]);
        hash.update(account.trim().to_lowercase());
        self.0
            .take(hash.finalize().into(), Instant::now())
            .map_err(|wait| {
                let minutes = wait.as_secs().div_ceil(60).max(1);
                let unit = if minutes == 1 { "minute" } else { "minutes" };
                Invalid::message(format!("Too many attempts. Try again in {minutes} {unit}."))
            })
    }
}

impl fmt::Debug for Attempts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Attempts").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_password_matches_its_own_hash_only() {
        let stored = hash_password("correct horse battery").await.unwrap();
        assert!(stored.starts_with("$argon2id$"), "{stored}");
        assert_ne!(
            stored,
            hash_password("correct horse battery").await.unwrap()
        );
        assert!(
            check_password("correct horse battery", Some(&stored))
                .await
                .unwrap()
        );
        assert!(!check_password("wrong", Some(&stored)).await.unwrap());
        assert!(check_password("wrong", Some("plain")).await.is_err());
    }

    #[tokio::test]
    async fn no_account_costs_the_same_work_as_a_wrong_password() {
        // The same parameters and sizes, so the same work: nothing here depends on a clock.
        let real = hash_password("anything").await.unwrap();
        let settings = |hash: &str| hash.rsplitn(3, '$').nth(2).unwrap().to_owned();
        assert_eq!(settings(&real), settings(NOBODY));
        assert_eq!(real.len(), NOBODY.len());
        assert!(!check_password("anything", None).await.unwrap());
    }

    #[tokio::test]
    async fn a_flood_of_passwords_is_refused_and_not_queued() {
        let turns = Arc::new(Turns::new(1, 2));
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let first = tokio::spawn({
            let turns = Arc::clone(&turns);
            async move { turns.run(move || Ok(wait.recv().is_ok())).await }
        });
        let second = tokio::spawn({
            let turns = Arc::clone(&turns);
            async move { turns.run(|| Ok(true)).await }
        });
        while turns.queue.available_permits() > 0 {
            tokio::task::yield_now().await;
        }
        let refused = turns.run(|| Ok(true)).await.unwrap_err();
        assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
        // The two that got in are served, and then there is room again.
        go.send(()).unwrap();
        assert!(first.await.unwrap().unwrap());
        assert!(second.await.unwrap().unwrap());
        assert!(turns.run(|| Ok(true)).await.unwrap());
    }

    #[test]
    fn a_visitor_is_limited_across_accounts() {
        let one = ClientIp("198.51.100.1".parse().ok());
        let two = ClientIp("198.51.100.2".parse().ok());
        let attempts = Attempts::new(2, Duration::from_secs(600));
        attempts.check_client(one).unwrap();
        attempts.check_client(one).unwrap();
        assert!(attempts.check_client(one).is_err());
        attempts.check_client(two).unwrap();
    }

    #[test]
    fn a_token_is_stored_as_a_hash() {
        let token = Token::new().unwrap();
        assert_eq!(token.secret().len(), 43);
        assert_ne!(token.secret(), Token::new().unwrap().secret());
        assert_ne!(token.secret(), token.stored());
        assert_eq!(token.stored(), Token::stored_for(token.secret()));
        assert!(!format!("{token:?}").contains(token.secret()));
    }

    #[test]
    fn attempts_count_per_account_and_visitor() {
        let one = ClientIp("198.51.100.1".parse().ok());
        let two = ClientIp("198.51.100.2".parse().ok());
        let attempts = Attempts::new(2, Duration::from_secs(600));
        attempts.check_from("ann@example.com", one).unwrap();
        attempts.check_from(" Ann@Example.com ", one).unwrap();
        let refused = attempts.check_from("ann@example.com", one).unwrap_err();
        assert_eq!(
            refused.messages().collect::<Vec<_>>(),
            ["Too many attempts. Try again in 5 minutes."]
        );
        attempts.check_from("ann@example.com", two).unwrap();
        attempts.check_from("bob@example.com", one).unwrap();

        attempts.check("ann@example.com").unwrap();
        attempts.check("ann@example.com").unwrap();
        assert!(attempts.check("ann@example.com").is_err());
    }
}
