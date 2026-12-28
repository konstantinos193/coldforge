/// A file, not a page: refused with the guard's plain answer.
pub async fn get() -> &'static str {
    "name,key secret"
}

/// See above.
pub async fn post() -> &'static str {
    "imported secret"
}
