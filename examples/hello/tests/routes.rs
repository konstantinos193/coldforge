//! M1 acceptance: the hello app serves nested layouts and dynamic pages from `app/`, and the
//! typed `Route` enum builds the URLs.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::http::{Request, StatusCode};
use hello::{AppState, Route};
use tower::ServiceExt;

async fn get(path: &str) -> (StatusCode, String) {
    let app = hello::router().with_state(AppState::demo());
    let request = Request::get(path).body(Body::empty()).unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn home_is_wrapped_in_the_root_layout() {
    let (status, html) = get("/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        html.starts_with("<!DOCTYPE html><html lang=\"en\">"),
        "{html}"
    );
    assert!(
        html.contains("<main><h1>Hello from Coldforge</h1>"),
        "{html}"
    );
    assert!(html.contains("3 rooms are available."), "{html}");
    assert!(
        html.contains(r#"<a href="/rooms/1">See the first one</a>"#),
        "{html}"
    );
    assert!(html.ends_with("</main></body></html>"), "{html}");
}

#[tokio::test]
async fn nested_layouts_compose_from_the_outside_in() {
    let (status, html) = get("/rooms").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        html.contains(r#"<main><section class="rooms"><h2>Rooms</h2><ul><li>"#),
        "{html}"
    );
    assert!(
        html.contains(r#"<a href="/rooms/2">Sea view &amp; &lt;balcony&gt;</a>"#),
        "{html}"
    );
}

#[tokio::test]
async fn dynamic_page_gets_its_typed_parameter() {
    let (status, html) = get("/rooms/3").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        html.contains(
            r#"<section class="rooms"><h2>Rooms</h2><article class="card"><h3>Loft</h3>"#
        ),
        "{html}"
    );
    assert!(html.contains("<p>Sleeps 4.</p>"), "{html}");
}

#[tokio::test]
async fn user_text_is_escaped() {
    let (_, html) = get("/rooms/2").await;
    assert!(
        html.contains("<h3>Sea view &amp; &lt;balcony&gt;</h3>"),
        "{html}"
    );
    assert!(!html.contains("<balcony>"), "{html}");
}

#[tokio::test]
async fn unknown_room_is_404_and_bad_id_is_400() {
    assert_eq!(get("/rooms/999").await.0, StatusCode::NOT_FOUND);
    assert_eq!(get("/rooms/abc").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(get("/nope").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_missing_room_shows_the_nearest_not_found_inside_the_layouts_above_it() {
    // `app/rooms/not_found.rs`, inside the root and rooms layouts.
    let (status, html) = get("/rooms/999").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(html.starts_with("<!DOCTYPE html>"), "{html}");
    assert!(
        html.contains(
            r#"<section class="rooms"><h2>Rooms</h2><p class="missing">There is no such room."#
        ),
        "{html}"
    );
    // The root layout's title: rooms/not_found.rs has no metadata of its own.
    assert!(html.contains("<title>Coldforge hello</title>"), "{html}");
}

#[tokio::test]
async fn an_unknown_url_shows_the_not_found_of_its_deepest_folder() {
    let (status, html) = get("/nope/deeper?x=1&y=2").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(html.contains("<main><h1>Page not found</h1>"), "{html}");
    // The address that was asked for, not the folder's (`/`), escaped.
    assert!(
        html.contains(r#"<code class="url">/nope/deeper?x=1&amp;y=2</code>"#),
        "{html}"
    );
    assert!(html.contains("<title>Not found</title>"), "{html}");
    assert!(!html.contains("class=\"rooms\""), "{html}");

    let (status, html) = get("/rooms/1/photos").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(html.contains(r#"<p class="missing">"#), "{html}");

    // HEAD gets the status without a body; other methods get a plain 404.
    let app = hello::router().with_state(AppState::demo());
    let head = Request::head("/nope").body(Body::empty()).unwrap();
    assert_eq!(
        app.clone().oneshot(head).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    let post = Request::post("/nope").body(Body::empty()).unwrap();
    let response = app.oneshot(post).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    assert!(!String::from_utf8_lossy(&body).contains("<html"));
}

#[tokio::test]
async fn other_errors_show_error_rs_with_their_status() {
    let (status, html) = get("/rooms/abc").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        html.contains("<main><h1>Something went wrong</h1>"),
        "{html}"
    );
    assert!(
        html.contains(r#"<p class="error">400 Bad Request</p>"#),
        "{html}"
    );
}

#[tokio::test]
async fn group_folder_adds_no_segment() {
    let (status, html) = get("/about").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("<h1>About</h1>"), "{html}");
    assert_eq!(get("/marketing/about").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn catch_all_gets_the_rest_of_the_path() {
    let (status, html) = get("/docs/guide/getting%20started").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        html.contains("<code>guide/getting started</code>"),
        "{html}"
    );
    let empty = Route::DocsSlug { slug: vec![] };
    assert_eq!(empty.href(), "/docs");
    assert_eq!(get(&empty.href()).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn route_handlers_skip_layouts() {
    assert_eq!(get("/api/health").await, (StatusCode::OK, "ok".to_owned()));
}

#[test]
fn route_enum_builds_urls() {
    assert_eq!(Route::Home.to_string(), "/");
    assert_eq!(Route::Rooms.href(), "/rooms");
    assert_eq!(Route::RoomsId { id: 7 }.to_string(), "/rooms/7");
    assert_eq!(Route::About.to_string(), "/about");
    let docs = Route::DocsSlug {
        slug: vec!["a b".to_owned(), "ünï".to_owned()],
    };
    assert_eq!(docs.to_string(), "/docs/a%20b/%C3%BCn%C3%AF");
}

#[tokio::test]
async fn every_route_url_resolves() {
    let routes = [
        Route::Home,
        Route::Rooms,
        Route::RoomsId { id: 1 },
        Route::About,
        Route::DocsSlug {
            slug: vec!["x".to_owned()],
        },
    ];
    for route in routes {
        assert_eq!(get(&route.href()).await.0, StatusCode::OK, "{route}");
    }
}

#[tokio::test]
async fn every_page_links_the_bundled_stylesheet_which_is_cached_for_a_year() {
    let (_, home) = get("/").await;
    let (_, rest) = home
        .split_once(r#"<link rel="stylesheet" href=""#)
        .unwrap_or_else(|| panic!("no stylesheet link in {home}"));
    let href = rest.split_once('"').unwrap().0;
    assert!(
        href.starts_with("/_cf/styles.") && href.ends_with(".css"),
        "{href}"
    );
    // Inside <head>, from <Head />.
    assert!(home.find(href).unwrap() < home.find("</head>").unwrap());

    // The same link on a nested page, and on the not-found page.
    let (_, room) = get("/rooms/1").await;
    assert!(room.contains(href), "{room}");
    let (status, missing) = get("/no/such/page").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(missing.contains(href), "{missing}");

    let app = hello::router().with_state(AppState::demo());
    let response = app
        .oneshot(Request::get(href).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers();
    assert_eq!(headers["content-type"], "text/css");
    assert_eq!(
        headers["cache-control"],
        "public, max-age=31536000, immutable"
    );
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let css = String::from_utf8(body.to_vec()).unwrap();
    assert!(css.starts_with("/* styles/app.css */\n"), "{css}");
    assert!(css.contains(".notice {"), "{css}");
}
