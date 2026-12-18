//! The site's pages render, link to each other, and ship no JavaScript.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::http::{Request, StatusCode};
use site::Route;
use tower::ServiceExt;

async fn get(path: &str) -> (StatusCode, String) {
    let request = Request::get(path).body(Body::empty()).unwrap();
    let response = site::router().oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 22).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

/// Every page, with a heading it must contain.
const PAGES: [(Route, &str); 17] = [
    (Route::Home, "server-first web apps"),
    (Route::Docs, "<h1>Installation</h1>"),
    (Route::DocsRouting, "<h1>Routing</h1>"),
    (Route::DocsRouteHandlers, "<h1>Route handlers</h1>"),
    (Route::DocsComponents, "<h1>Components</h1>"),
    (Route::DocsStreaming, "<h1>Streaming and loading</h1>"),
    (Route::DocsActions, "<h1>Actions and forms</h1>"),
    (Route::DocsIslands, "<h1>Islands</h1>"),
    (Route::DocsNpm, "<h1>npm components</h1>"),
    (Route::DocsCaching, "<h1>Caching and static pages</h1>"),
    (Route::DocsTesting, "<h1>Testing</h1>"),
    (Route::DocsConfiguration, "<h1>Configuration</h1>"),
    (Route::DocsEncryption, "<h1>Security and HTTPS</h1>"),
    (Route::DocsDeploying, "<h1>Deploying</h1>"),
    (Route::DocsCli, "<h1>CLI</h1>"),
    (Route::Roadmap, "<h1>Roadmap</h1>"),
    (Route::Roadmap, "3 of 9"),
];

#[tokio::test]
async fn every_page_renders_without_scripts() {
    for (route, heading) in PAGES {
        let (status, html) = get(&route.href()).await;
        assert_eq!(status, StatusCode::OK, "{route}");
        assert!(html.contains(heading), "{route} lacks {heading}");
        assert!(!html.contains("<script"), "{route} ships a script");
        assert!(
            html.contains(r#"<link rel="stylesheet" href="/styles.css">"#),
            "{route}"
        );
    }
}

#[tokio::test]
async fn sidebar_marks_the_current_page() {
    let (_, html) = get("/docs/testing").await;
    assert!(
        html.contains(r#"<a class="active" href="/docs/testing">Testing</a>"#),
        "{html}"
    );
    assert!(
        !html.contains(r#"<a class="active" href="/docs/routing">"#),
        "{html}"
    );
    assert!(
        html.contains(r#"<span class="docs-menu-current">Testing</span>"#),
        "{html}"
    );
}

#[tokio::test]
async fn docs_pages_chain_from_installation_to_the_roadmap() {
    let mut path = Route::Docs.href();
    let mut seen = vec![path.clone()];
    loop {
        let (_, html) = get(&path).await;
        let Some((_, rest)) = html.split_once(r#"<a class="next" href=""#) else {
            break;
        };
        path = rest.split_once('"').unwrap().0.to_owned();
        assert!(!seen.contains(&path), "the chain loops at {path}");
        seen.push(path.clone());
    }
    assert_eq!(seen.last().unwrap(), &Route::Roadmap.href(), "{seen:?}");
    assert_eq!(seen.len(), 16, "{seen:?}");
}

#[tokio::test]
async fn assets_are_served() {
    for path in ["/styles.css", "/logo.svg", "/favicon.svg", "/mark.svg"] {
        let (status, _) = get(path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
    }
}
