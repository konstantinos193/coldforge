//! Handlers under `#[cfg]`: each is mounted exactly when it is compiled.

/// Never compiled, so never mounted: GET answers 405.
#[cfg(any())]
pub async fn get() -> &'static str {
    "optional handler"
}

/// Always compiled.
pub async fn post() -> &'static str {
    "handler"
}

/// Compiled with the `probe` feature only.
#[cfg(feature = "probe")]
pub async fn put() -> &'static str {
    "probe on"
}

/// Two definitions of one method under opposite conditions: one of them is always mounted.
#[cfg(feature = "probe")]
pub async fn delete() -> &'static str {
    "deleted with probe"
}

/// See above.
#[cfg(not(feature = "probe"))]
pub async fn delete() -> &'static str {
    "deleted without probe"
}
