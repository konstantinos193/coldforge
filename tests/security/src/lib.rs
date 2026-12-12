//! Fixture app for the security audit in `tests/`. Every page and action here exists to be
//! attacked: see `tests/advisories.rs` (in process) and `tests/wire.rs` (over TCP).

use serde::Deserialize;

/// The app's state. Nothing in it: the fixture keeps no data.
#[derive(Debug, Clone, Default)]
pub struct AppState;

/// What the `/form` page posts.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    /// Must not be empty.
    pub text: String,
}

/// What `/go` posts: where to send the browser, as a typed route.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repo {
    /// First path segment.
    pub owner: String,
    /// Second path segment.
    pub repo: String,
}

/// The only header that lets a request into `/admin`.
pub const ADMIN_KEY: &str = "Bearer letmein";

/// What `/admin` shows, which nobody without [`ADMIN_KEY`] may see.
pub const ADMIN_SECRET: &str = "ADMIN-ONLY-7f3a9c";

coldforge::app!(state = crate::AppState);
