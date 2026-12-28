//! Fixture app for request pipeline tests. See `tests/pipeline.rs` and `tests/actions.rs`.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde::Deserialize;
use tokio::sync::Barrier;

/// State shared by the fixture pages.
#[derive(Debug, Clone)]
pub struct AppState {
    /// `/concurrent`'s layout and page both wait on this. It only opens when both are waiting,
    /// so the request finishes only if they run at the same time.
    pub barrier: Arc<Barrier>,
    /// Names signed into `/guestbook`, oldest first.
    pub guestbook: Arc<Mutex<Vec<String>>>,
    /// How many times `/guestbook`'s wave button was pressed.
    pub waves: Arc<AtomicU32>,
    /// Files posted to `/uploads`: caption, file name and size in bytes.
    pub uploads: Arc<Mutex<Vec<(String, String, usize)>>>,
}

impl AppState {
    /// Fresh state for one test.
    #[must_use]
    pub fn new() -> Self {
        Self {
            barrier: Arc::new(Barrier::new(2)),
            guestbook: Arc::default(),
            waves: Arc::default(),
            uploads: Arc::default(),
        }
    }

    /// The guestbook entries so far.
    #[must_use]
    pub fn entries(&self) -> Vec<String> {
        self.guestbook
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Count one wave.
    pub fn wave(&self) {
        self.waves.fetch_add(1, Ordering::Relaxed);
    }

    /// The waves so far.
    #[must_use]
    pub fn waves(&self) -> u32 {
        self.waves.load(Ordering::Relaxed)
    }

    /// The uploads so far.
    #[must_use]
    pub fn uploads(&self) -> Vec<(String, String, usize)> {
        self.uploads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Change the guestbook.
    pub fn edit_guestbook(&self, edit: impl FnOnce(&mut Vec<String>)) {
        edit(
            &mut self
                .guestbook
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

/// What `/signin` posts.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignIn {
    /// Shown again when the post fails.
    pub email: String,
    /// Never shown again, and never kept.
    pub password: String,
}

/// What `/join` posts. Its rules are stated once, here.
#[derive(Debug, Clone, Deserialize, coldforge::Validate)]
#[serde(rename_all = "kebab-case")]
pub struct Join {
    /// Who joins.
    #[validate(required, message = "Tell us your name")]
    pub full_name: String,
    /// Where to write.
    #[validate(required, email)]
    pub email: String,
    /// Never shown again.
    #[validate(length(min = 12))]
    pub password: String,
    /// How many people.
    #[validate(range(min = 1, max = 8))]
    pub guests: u8,
    /// A code, if they have one.
    #[validate(pattern = "[A-Z]{3}[0-9]{2}", custom = known_code)]
    pub code: Option<String>,
}

fn known_code(code: &Option<String>) -> Result<(), &'static str> {
    if code.as_deref() == Some("OLD99") {
        Err("This code has expired")
    } else {
        Ok(())
    }
}

/// The form `/guestbook` posts to its `sign` action. Unknown fields are refused, which proves the
/// action never sees Coldforge's own `_cf_` fields.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Who is signing.
    pub name: String,
}

coldforge::app!(state = crate::AppState);
