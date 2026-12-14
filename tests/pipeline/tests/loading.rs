//! M5 step 2: `loading.rs` shows where the page goes while the page renders.

#![allow(missing_docs, clippy::unwrap_used)]

use std::time::{Duration, Instant};

use coldforge::axum::body::Body;
use coldforge::axum::http::{Request, StatusCode, header};
use coldforge::axum::response::Response;
use coldforge_pipeline_tests::AppState;
use futures_util::StreamExt;
use tower::ServiceExt;

async fn get(path: &str) -> Response {
    coldforge_pipeline_tests::router()
        .with_state(AppState::new())
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap()
}

/// The first chunk, and everything after it.
async fn split(response: Response) -> (String, String) {
    let mut body = response.into_body().into_data_stream();
    let first = String::from_utf8(body.next().await.unwrap().unwrap().to_vec()).unwrap();
    let mut rest = String::new();
    while let Some(chunk) = body.next().await {
        rest.push_str(std::str::from_utf8(&chunk.unwrap()).unwrap());
    }
    (first, rest)
}

#[tokio::test]
async fn the_loading_view_is_sent_first_inside_the_layouts_above_it() {
    let started = Instant::now();
    let response = get("/slow").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    let (first, rest) = split(response).await;
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert!(
        first.contains(r#"<section class="slow"><template id="cf-a0"></template><p class="loading">Loading the report...</p><!--/cf-a0--></section>"#),
        "{first}"
    );
    // The page's metadata was waited for: its title is in the head sent first.
    assert!(first.contains("<title>Slow report</title>"), "{first}");
    assert!(!first.contains("The report"), "{first}");
    assert!(
        rest.starts_with(r#"<template id="cf-r0"><p class="report">The report</p></template>"#),
        "{rest}"
    );
}

#[tokio::test]
async fn a_page_ready_in_time_is_sent_whole_without_the_loading_view() {
    let response = get("/slow/fast").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response.headers().contains_key("x-accel-buffering"));
    let (first, rest) = split(response).await;
    let html = first + &rest;
    assert!(
        html.contains(r#"<section class="slow"><p class="report">Ready at once</p></section>"#),
        "{html}"
    );
    assert!(!html.contains("Loading the report"), "{html}");
}

#[tokio::test]
async fn a_failure_before_the_loading_view_keeps_its_status() {
    let response = get("/slow/missing?now").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let (first, rest) = split(response).await;
    let html = first + &rest;
    assert!(
        html.contains(r#"<p class="missing">No such report (404)</p>"#),
        "{html}"
    );
    assert!(!html.contains("Loading the report"), "{html}");
}

#[tokio::test]
async fn a_failure_after_it_shows_the_nearest_boundary_in_place_unindexed() {
    let response = get("/slow/missing").await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "the status went out with the loading view"
    );
    let (first, rest) = split(response).await;
    assert!(first.contains("Loading the report"), "{first}");
    assert!(
        rest.starts_with(r#"<template id="cf-r0"><meta name="robots" content="noindex"><p class="missing">No such report (404)</p></template>"#),
        "{rest}"
    );
}

#[tokio::test]
async fn a_failure_without_a_boundary_shows_a_message_without_its_cause() {
    let (_, rest) = split(get("/slow/broken").await).await;
    assert!(
        rest.contains(
            r#"<meta name="robots" content="noindex"><p role="alert">Internal Server Error</p>"#
        ),
        "{rest}"
    );
    assert!(!rest.contains("hunter2"), "{rest}");
}

#[tokio::test]
async fn a_redirect_after_it_is_followed_in_the_browser() {
    let (_, rest) = split(get("/slow/moved").await).await;
    assert!(
        rest.contains(r#"<meta http-equiv="refresh" content="0;url=/slow?from=&lt;/script&gt;">"#),
        "{rest}"
    );
    // `<` is `\u003c` inside the script, so the URL cannot end it early.
    assert!(
        rest.contains(r#">location.replace("/slow?from=\u003c/script>")</script>"#),
        "{rest}"
    );
    assert_eq!(
        rest.matches("</script>").count(),
        2,
        "only the two scripts close: {rest}"
    );
}

#[tokio::test]
async fn layouts_below_the_loading_folder_render_with_the_page() {
    let (first, rest) = split(get("/slow/deeper").await).await;
    assert!(first.contains("Loading the report"), "{first}");
    assert!(!first.contains("deeper"), "{first}");
    assert!(
        rest.starts_with(r#"<template id="cf-r0"><div class="deeper"><p class="report">Deep report</p></div></template>"#),
        "{rest}"
    );
}

#[tokio::test]
async fn a_static_page_under_a_loading_view_is_kept_whole() {
    let first = get("/slow/kept").await;
    assert_eq!(first.headers()["x-coldforge-cache"], "miss");
    assert!(first.headers().get(header::CACHE_CONTROL).is_none());
    let (body, rest) = split(first).await;
    assert_eq!(rest, "", "sent in one piece");
    assert!(
        body.contains(r#"<section class="slow"><p class="kept">Kept whole</p></section>"#),
        "{body}"
    );
    assert!(!body.contains("Loading the report"), "{body}");

    let started = Instant::now();
    let second = get("/slow/kept").await;
    assert_eq!(second.headers()["x-coldforge-cache"], "hit");
    assert!(started.elapsed() < Duration::from_millis(300));
}
