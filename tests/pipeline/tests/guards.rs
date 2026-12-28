//! `guard.rs`: runs before anything in its folder answers, and covers the actions defined there.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use coldforge::Action;
use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::http::{Method, Request, Response, StatusCode, header};
use coldforge_pipeline_tests::AppState;
use coldforge_pipeline_tests::actions::{hand_over, open, scan};
use tower::ServiceExt;

const MEMBER: (&str, &str) = ("x-member", "Bob");
const OWNER: (&str, &str) = ("x-member", "Ada");
const LOST: (&str, &str) = ("x-lost", "1");

async fn send(
    state: &AppState,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Body,
) -> Response<Body> {
    let mut request = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    coldforge_pipeline_tests::router()
        .with_state(state.clone())
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap()
}

async fn text(response: Response<Body>) -> String {
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    String::from_utf8(body.to_vec()).unwrap()
}

async fn get(state: &AppState, path: &str, headers: &[(&str, &str)]) -> (StatusCode, String) {
    let response = send(state, Method::GET, path, headers, Body::empty()).await;
    (response.status(), text(response).await)
}

/// Every URL in the folder: a page, a kept one, a streamed one, a handler, one below another
/// guard, one with a live block, and one that does not exist.
const GUARDED: [&str; 7] = [
    "/staff/desk",
    "/staff/desk/kept",
    "/staff/desk/late",
    "/staff/desk/export",
    "/staff/desk/safe",
    "/staff/desk/board",
    "/staff/desk/nothing/here",
];

#[tokio::test]
async fn members_get_everything_in_the_folder() {
    let state = AppState::new();
    for path in GUARDED {
        let (status, body) = get(&state, path, &[OWNER]).await;
        assert!(!status.is_server_error(), "{path}: {status}");
        assert!(status != StatusCode::FORBIDDEN, "{path}: {status}");
        assert!(body.contains("secret"), "{path}: {body}");
    }
    let (status, _) = get(&state, "/staff/desk/nothing/here", &[OWNER]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn nobody_else_gets_a_byte_of_it() {
    let state = AppState::new();
    // The kept page is in the cache by now, and still goes to nobody the guard refuses.
    get(&state, "/staff/desk/kept", &[MEMBER]).await;
    for path in GUARDED {
        for method in [Method::GET, Method::HEAD, Method::POST, Method::OPTIONS] {
            let response = send(&state, method.clone(), path, &[], Body::empty()).await;
            if path.ends_with("/here") && !matches!(method, Method::GET | Method::HEAD) {
                // Only pages have a not-found page: this is the answer to a post to any URL
                // that does not exist, and says nothing about the folder.
                assert_eq!(response.status(), StatusCode::NOT_FOUND);
                assert_eq!(text(response).await, "", "{method} {path}");
                continue;
            }
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method} {path}");
            let body = text(response).await;
            assert!(
                !body.contains("secret") && !body.contains("Desk of"),
                "{path}: {body}"
            );
        }
    }
}

#[tokio::test]
async fn a_refusal_shows_on_the_error_page_above_the_guard() {
    let state = AppState::new();
    let (status, body) = get(&state, "/staff/desk/late", &[]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(body.contains(r#"<section class="staff">"#), "{body}");
    assert!(body.contains("Staff: 403 Members only"), "{body}");
    // A handler's clients read no pages.
    let (_, body) = get(&state, "/staff/desk/export", &[]).await;
    assert_eq!(body, "Members only");
}

#[tokio::test]
async fn a_guard_can_send_the_visitor_elsewhere() {
    for path in GUARDED {
        let state = AppState::new();
        let response = send(&state, Method::GET, path, &[LOST], Body::empty()).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER, "{path}");
        assert_eq!(response.headers()[header::LOCATION], "/signin", "{path}");
        assert_eq!(text(response).await, "", "{path}");
    }
}

#[tokio::test]
async fn guards_run_once_and_from_the_outside_in() {
    let state = AppState::new();
    get(&state, "/staff/desk/safe", &[MEMBER]).await;
    assert_eq!(state.guarded(), 1);
    // Refused by the inner guard, as if there were nothing there.
    let (status, body) = get(&state, "/staff/desk/safe", &[MEMBER]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(!body.contains("The safe"), "{body}");
    // Refused by the outer one first.
    let (status, _) = get(&state, "/staff/desk/safe", &[]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

/// Post straight to an action's own URL, as somebody who read it in the page's HTML once.
async fn post(state: &AppState, action: &str, headers: &[(&str, &str)]) -> Response<Body> {
    // A real token, from a page anybody can open.
    let page = send(state, Method::GET, "/guestbook", &[], Body::empty()).await;
    let cookie = page.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .to_owned();
    let cookie = cookie.split(';').next().unwrap().to_owned();
    let page = text(page).await;
    let token = page.split_once(r#"name="_cf_csrf" value=""#).unwrap().1;
    let token = token.split_once('"').unwrap().0;
    let mut all = vec![
        ("cookie", cookie.as_str()),
        ("content-type", "application/x-www-form-urlencoded"),
    ];
    all.extend(headers);
    let body = serde_urlencoded::to_string([("_cf_csrf", token), ("_cf_page", "/guestbook")]);
    send(state, Method::POST, action, &all, Body::from(body.unwrap())).await
}

#[tokio::test]
async fn actions_of_the_folder_are_guarded_at_their_own_urls() {
    let state = AppState::new();
    for action in [hand_over::PATH, scan::PATH, open::PATH] {
        assert_eq!(
            post(&state, action, &[]).await.status(),
            StatusCode::FORBIDDEN
        );
        let lost = post(&state, action, &[LOST]).await;
        assert_eq!(lost.headers()[header::LOCATION], "/signin");
    }
    assert_eq!(
        post(&state, open::PATH, &[MEMBER]).await.status(),
        StatusCode::NOT_FOUND
    );
    // An island's call reads JSON, so a redirect is told as any action's is.
    let call = post(&state, hand_over::PATH, &[LOST, ("x-cf-call", "1")]).await;
    assert_eq!(call.status(), StatusCode::OK);
    assert!(text(call).await.contains(r#""location":"/signin""#));
    assert_eq!(state.waves(), 0, "a refused action ran");

    let done = post(&state, hand_over::PATH, &[MEMBER]).await;
    assert_eq!(done.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        post(&state, open::PATH, &[OWNER]).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(state.waves(), 2);
}

#[tokio::test]
async fn a_refused_upload_is_never_read() {
    let state = AppState::new();
    let read = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = read.clone();
    let body = Body::from_stream(futures_util::stream::once(async move {
        seen.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok::<_, std::io::Error>(vec![b'x'; 1024])
    }));
    let headers = [("content-type", "multipart/form-data; boundary=B")];
    let response = send(&state, Method::POST, scan::PATH, &headers, body).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(
        !read.load(std::sync::atomic::Ordering::SeqCst),
        "it read the body"
    );
}
