//! Files in `public/` are served at their own URL, revalidated, and at the content-hashed URL
//! `asset!` gives, cached for a year. `/notes` links its stylesheet with `asset!`.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::http::{Request, StatusCode, header};
use hello::AppState;
use tower::ServiceExt;

async fn get(path: &str) -> (StatusCode, String, String) {
    let response = hello::router()
        .with_state(AppState::demo())
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let cache = response
        .headers()
        .get(header::CACHE_CONTROL)
        .map(|value| value.to_str().unwrap().to_owned())
        .unwrap_or_default();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, cache, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test]
async fn asset_urls_are_served_under_their_content_hash_for_a_year() {
    let url = coldforge::asset!("/notes.css");
    let hash = url
        .strip_prefix("/notes.")
        .and_then(|rest| rest.strip_suffix(".css"))
        .expect(url);
    assert!(
        hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "{url}"
    );

    let (status, cache, hashed) = get(url).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cache, "public, max-age=31536000, immutable");
    let (status, cache, plain) = get("/notes.css").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cache, "public, max-age=0, must-revalidate");
    assert_eq!(hashed, plain);
    assert_eq!(hashed, std::fs::read_to_string("public/notes.css").unwrap());

    let (_, _, page) = get("/notes").await;
    assert!(page.contains(&format!("href=\"{url}\"")), "{page}");
}

#[tokio::test]
async fn a_wrong_hash_is_not_found() {
    let (status, _, _) = get("/notes.0000000000000000.css").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
