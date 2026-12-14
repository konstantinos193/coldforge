//! M5 step 2: a page with an `<Await>` block is sent at once with the block's fallback, and the
//! block follows in the same response when it resolves.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use std::time::{Duration, Instant};

use coldforge::axum::body::Body;
use coldforge::axum::http::{Request, StatusCode, header};
use futures_util::StreamExt;
use hello::AppState;
use tower::ServiceExt;

#[tokio::test]
async fn the_room_page_arrives_before_its_availability() {
    let app = hello::router().with_state(AppState::demo());
    let started = Instant::now();
    let response = app
        .oneshot(Request::get("/rooms/1").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    assert!(
        started.elapsed() < Duration::from_millis(300),
        "the headers waited for the block"
    );

    let mut body = response.into_body().into_data_stream();
    let shell = String::from_utf8(body.next().await.unwrap().unwrap().to_vec()).unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(300),
        "the page waited for the block"
    );
    assert!(
        shell.contains(r#"<template id="cf-a0"></template><p class="availability">Checking availability...</p><!--/cf-a0-->"#),
        "{shell}"
    );
    // The rest of the page, its form included, is in the first chunk.
    assert!(
        shell.contains(r#"<input type="hidden" name="_cf_csrf""#),
        "{shell}"
    );
    assert!(shell.contains("requests so far."), "{shell}");
    assert!(shell.contains("function __cf_swap"), "{shell}");
    assert!(!shell.contains("nights free"), "{shell}");
    assert!(!shell.contains("</body>"), "{shell}");

    let mut rest = String::new();
    while let Some(chunk) = body.next().await {
        rest.push_str(std::str::from_utf8(&chunk.unwrap()).unwrap());
    }
    assert!(started.elapsed() >= Duration::from_millis(400));
    assert!(
        rest.starts_with(r#"<template id="cf-r0"><p class="availability">30 of 30 nights free.</p></template><script nonce=""#),
        "{rest}"
    );
    assert!(rest.contains(">__cf_swap(0)</script>"), "{rest}");
    assert!(rest.ends_with("</body></html>"), "{rest}");
}

#[tokio::test]
async fn pages_without_blocks_still_arrive_whole() {
    let app = hello::router().with_state(AppState::demo());
    let response = app
        .oneshot(Request::get("/rooms").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert!(!response.headers().contains_key("x-accel-buffering"));
    let body = coldforge::axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    assert!(
        !String::from_utf8(body.to_vec())
            .unwrap()
            .contains("__cf_swap")
    );
}

#[tokio::test]
async fn the_report_shows_its_loading_view_first() {
    let app = hello::router().with_state(AppState::demo());
    let started = Instant::now();
    let response = app
        .oneshot(Request::get("/report").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body().into_data_stream();
    let shell = String::from_utf8(body.next().await.unwrap().unwrap().to_vec()).unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(400),
        "the loading view waited"
    );
    assert!(shell.contains("<title>Monthly report</title>"), "{shell}");
    assert!(
        shell.contains(r#"<main><template id="cf-a0"></template><p class="loading">Adding up the month...</p><!--/cf-a0--></main>"#),
        "{shell}"
    );
    let mut rest = String::new();
    while let Some(chunk) = body.next().await {
        rest.push_str(std::str::from_utf8(&chunk.unwrap()).unwrap());
    }
    assert!(
        rest.starts_with(r#"<template id="cf-r0"><h1>This month</h1><table class="report">"#),
        "{rest}"
    );
    assert!(rest.contains("<tr><td>Loft</td><td>0</td></tr>"), "{rest}");
}
