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

async fn call(method: &str, path: &str) -> (StatusCode, String) {
    let app = coldforge_pipeline_tests::router().with_state(AppState::new());
    let request = Request::builder()
        .method(method)
        .uri(path)
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

/// Issue #71: a handler under `#[cfg]` is mounted exactly when it is compiled. Run with and
/// without `--features probe`.
#[tokio::test]
async fn handlers_under_cfg_are_mounted_only_when_compiled() {
    assert_eq!(
        call("GET", "/probe").await.0,
        StatusCode::METHOD_NOT_ALLOWED
    );
    assert_eq!(
        call("POST", "/probe").await,
        (StatusCode::OK, "handler".to_owned())
    );
    let put = call("PUT", "/probe").await;
    let deleted = call("DELETE", "/probe").await;
    if cfg!(feature = "probe") {
        assert_eq!(put, (StatusCode::OK, "probe on".to_owned()));
        assert_eq!(deleted, (StatusCode::OK, "deleted with probe".to_owned()));
    } else {
        assert_eq!(put.0, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(
            deleted,
            (StatusCode::OK, "deleted without probe".to_owned())
        );
    }
}

/// Issue #62: `app/self/page.rs` compiles, as `Route::SelfPage`, and answers `/self`.
#[tokio::test]
async fn a_page_at_self_gets_a_legal_variant() {
    assert_eq!(coldforge_pipeline_tests::Route::SelfPage.href(), "/self");
    let (status, html) = get("/self").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains(r#"<a href="/self">me</a>"#), "{html}");
}
