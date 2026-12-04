#![allow(missing_docs, clippy::unwrap_used)]

use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::http::{Method, Request, StatusCode, header};
use coldforge_pipeline_tests::AppState;
use tower::ServiceExt;

#[tokio::test]
async fn metadata_merges_layouts_before_pages_and_escapes_values() {
    let router = coldforge_pipeline_tests::router().with_state(AppState::new());
    let response = router
        .oneshot(Request::get("/metadata").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 8192).await.unwrap();
    let html = std::str::from_utf8(&bytes).unwrap();
    assert!(
        html.contains("<head><title>Page &lt;&amp;&gt;</title>"),
        "{html}"
    );
    assert!(html.contains("name=\"description\" content=\"Inherited description\""));
    assert!(html.contains("property=\"og:type\" content=\"website\""));
    assert!(html.contains("rel=\"canonical\" href=\"/metadata\""));
    assert_eq!(html.matches("<title>").count(), 1);
    assert!(html.contains("<span>Shared: 1</span>"), "{html}");
    assert!(html.contains("<h2>Nested</h2>"), "{html}");
}

#[tokio::test]
async fn middleware_wraps_matching_static_files_and_missing_routes() {
    let router = coldforge_pipeline_tests::router().with_state(AppState::new());
    for (path, status) in [
        ("/rewrite", StatusCode::OK),
        ("/hello.txt", StatusCode::OK),
        ("/not-here", StatusCode::NOT_FOUND),
        ("/blocked", StatusCode::UNAUTHORIZED),
    ] {
        let response = router
            .clone()
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), status, "{path}");
        assert!(response.headers().contains_key("x-request-id"));
        if path != "/blocked" {
            assert_eq!(response.headers()["x-middleware"], "ran");
        }
        if path == "/rewrite" {
            let body = to_bytes(response.into_body(), 8192).await.unwrap();
            assert!(
                std::str::from_utf8(&body)
                    .unwrap()
                    .contains("Metadata page")
            );
        }
    }
}

#[tokio::test]
async fn liveness_is_uncached_and_independent_of_application_middleware() {
    let router = coldforge_pipeline_tests::router().with_state(AppState::new());
    for (method, status, body) in [
        (Method::GET, StatusCode::OK, "ok\n"),
        (Method::HEAD, StatusCode::OK, ""),
        (Method::POST, StatusCode::METHOD_NOT_ALLOWED, ""),
    ] {
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri("/_cf/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), status);
        assert!(response.headers().contains_key("x-request-id"));
        assert!(!response.headers().contains_key("x-middleware"));
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        if status == StatusCode::OK {
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        }
        assert_eq!(to_bytes(response.into_body(), 1024).await.unwrap(), body);
    }
}

#[tokio::test]
async fn generated_router_serves_public_assets_and_conditional_requests() {
    let router = coldforge_pipeline_tests::router().with_state(AppState::new());
    let response = router
        .clone()
        .oneshot(Request::get("/hello.txt").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let etag = response.headers()["etag"].clone();
    let body = to_bytes(response.into_body(), 8192).await.unwrap();
    assert_eq!(body.as_ref(), include_bytes!("../public/hello.txt"));
    let response = router
        .oneshot(
            Request::get("/hello.txt")
                .header("if-none-match", etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
}

#[tokio::test]
async fn metadata_errors_return_their_response_without_rendering_a_partial_head() {
    let router = coldforge_pipeline_tests::router().with_state(AppState::new());
    let response = router
        .oneshot(Request::get("/metadata?fail").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = to_bytes(response.into_body(), 8192).await.unwrap();
    assert_eq!(body, "Not Found");
}
