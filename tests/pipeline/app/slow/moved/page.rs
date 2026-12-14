use std::time::Duration;

use coldforge::axum::http::header;
use coldforge::axum::response::{IntoResponse, Response};
use coldforge::prelude::*;

/// Redirects after the loading view was sent. The target holds `</script>`, which must not
/// close the script that follows it.
#[page]
async fn page() -> Result<View, Response> {
    tokio::time::sleep(Duration::from_millis(300)).await;
    Err((StatusCode::SEE_OTHER, [(header::LOCATION, "/slow?from=</script>")]).into_response())
}
