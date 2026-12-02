//! Fixture app for request pipeline tests. See `tests/pipeline.rs`.

use std::sync::Arc;

use tokio::sync::Barrier;

/// State shared by the fixture pages.
#[derive(Debug, Clone)]
pub struct AppState {
    /// `/concurrent`'s layout and page both wait on this. It only opens when both are waiting,
    /// so the request finishes only if they run at the same time.
    pub barrier: Arc<Barrier>,
}

impl AppState {
    /// Fresh state for one test.
    #[must_use]
    pub fn new() -> Self {
        Self {
            barrier: Arc::new(Barrier::new(2)),
        }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

coldforge::app!(state = crate::AppState);
