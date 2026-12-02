//! Request pipeline behaviour: concurrency, error responses, extractors.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use std::time::Duration;

use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::http::{Request, StatusCode};
use coldforge_pipeline_tests::AppState;
use tower::ServiceExt;

async fn get(path: &str) -> (StatusCode, String) {
    let app = coldforge_pipeline_tests::router().with_state(AppState::new());
    let request = Request::get(path).body(Body::empty()).unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

/// The layout and the page each wait on a two-party barrier. Run one after the other, the first
/// would wait forever. Run concurrently, both pass it.
#[tokio::test]
async fn layouts_and_page_run_concurrently() {
    let (status, html) = tokio::time::timeout(Duration::from_secs(10), get("/concurrent"))
        .await
        .expect("layout and page ran one after the other: the barrier never opened");
    assert_eq!(status, StatusCode::OK);
    assert_eq!(html, "<body><section><p>both ran</p></section></body>");
}

#[tokio::test]
async fn page_error_status_and_message_reach_the_client() {
    assert_eq!(
        get("/failing").await,
        (StatusCode::IM_A_TEAPOT, "short and stout".to_owned())
    );
}

#[tokio::test]
async fn internal_errors_do_not_leak_details() {
    let (status, body) = get("/io-error").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body, "Internal Server Error");
}

#[tokio::test]
async fn query_extractor_and_attribute_values() {
    let (_, html) = get("/search?q=%22quoted%22").await;
    assert_eq!(
        html,
        r#"<body><input name="q" value="&quot;quoted&quot;"></body>"#
    );
    let (_, html) = get("/search?q=x&lock=1").await;
    assert_eq!(html, r#"<body><input name="q" value="x" disabled></body>"#);
}

#[tokio::test]
async fn handlers_redirect_to_typed_routes() {
    let app = coldforge_pipeline_tests::router().with_state(AppState::new());
    let request = Request::get("/old-guestbook").body(Body::empty()).unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::PERMANENT_REDIRECT);
    assert_eq!(
        response.headers().get("location").unwrap(),
        coldforge_pipeline_tests::Route::Guestbook.href().as_str()
    );
}
