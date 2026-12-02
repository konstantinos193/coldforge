/// Liveness check: no layouts, no HTML.
pub async fn get() -> &'static str {
    "ok"
}
