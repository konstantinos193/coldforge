//! Fixture app for request pipeline tests. See `tests/pipeline.rs` and `tests/actions.rs`.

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
}

impl AppState {
    /// Fresh state for one test.
    #[must_use]
    pub fn new() -> Self {
        Self {
            barrier: Arc::new(Barrier::new(2)),
            guestbook: Arc::default(),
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

/// The form `/guestbook` posts to its `sign` action.
#[derive(Debug, Clone, Deserialize)]
pub struct Entry {
    /// Who is signing.
    pub name: String,
}

coldforge::app!(state = crate::AppState);
