//! `<Live>` blocks and typed events, from the action that changes something to the stream that
//! says so.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use std::time::Duration;

use coldforge::Action;
use coldforge::axum::body::{Body, BodyDataStream, to_bytes};
use coldforge::axum::http::{HeaderMap, Request, StatusCode, header};
use coldforge::axum::response::Response;
use coldforge_pipeline_tests::actions::add;
use coldforge_pipeline_tests::{AppState, BOOKED, Booked};
use futures_util::StreamExt;
use tower::ServiceExt;

const SCRIPT: &str = r#"src="/_cf/live.js""#;
const REFRESH: (&str, &str) = ("x-coldforge-live", "1");

async fn send(state: &AppState, request: Request<Body>) -> Response {
    coldforge_pipeline_tests::router()
        .with_state(state.clone())
        .oneshot(request)
        .await
        .unwrap()
}

async fn open(state: &AppState, path: &str, headers: &[(&str, &str)]) -> Response {
    let mut request = Request::get(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    send(state, request.body(Body::empty()).unwrap()).await
}

async fn get(
    state: &AppState,
    path: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, HeaderMap, String) {
    let response = open(state, path, headers).await;
    let (status, sent) = (response.status(), response.headers().clone());
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, sent, String::from_utf8(body.to_vec()).unwrap())
}

fn between<'a>(text: &'a str, before: &str, after: &str) -> &'a str {
    let (_, rest) = text.split_once(before).unwrap();
    rest.split_once(after).unwrap().0
}

/// The address of the stream for the first block of `page`.
fn stream_of(page: &str) -> String {
    let tags = between(page, "data-cf-live=\"", "\"");
    let at = between(page, "data-at=\"", "\"");
    format!("/_cf/live?t={tags}&at={at}")
}

async fn next(stream: &mut BodyDataStream) -> String {
    let chunk = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("the stream says something")
        .expect("the stream is open")
        .unwrap();
    String::from_utf8(chunk.to_vec()).unwrap()
}

fn cookies(headers: &HeaderMap) -> String {
    let pairs: Vec<&str> = headers
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|cookie| cookie.to_str().unwrap().split(';').next().unwrap())
        .collect();
    pairs.join("; ")
}

/// Post the form of `/live`, and give the cookies the browser has then.
async fn press_add(state: &AppState) -> String {
    let (_, headers, page) = get(state, "/live", &[]).await;
    let jar = cookies(&headers);
    let token = between(&page, "name=\"_cf_csrf\" value=\"", "\"");
    let fields = [("_cf_csrf", token), ("_cf_page", "/live")];
    let answer = send(
        state,
        Request::post(add::PATH)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, &jar)
            .body(Body::from(serde_urlencoded::to_string(fields).unwrap()))
            .unwrap(),
    )
    .await;
    assert_eq!(answer.status(), StatusCode::SEE_OTHER);
    format!("{jar}; {}", cookies(answer.headers()))
}

#[tokio::test]
async fn only_pages_with_a_block_load_the_script() {
    let state = AppState::new();
    let (_, _, page) = get(&state, "/live", &[]).await;
    assert_eq!(page.matches(SCRIPT).count(), 1, "{page}");
    assert!(page.contains("class=\"list\""), "{page}");
    assert!(page.contains("id=\"names\""), "{page}");
    // The names of an app's tags are its own business.
    assert!(!page.contains("live-page"), "{page}");
    assert!(!page.contains("live-other"), "{page}");

    let (_, _, plain) = get(&state, "/search?q=x", &[]).await;
    assert!(!plain.contains("live.js"), "{plain}");

    // A block that arrives with a streamed part brings the script with it.
    let (_, _, late) = get(&state, "/live/late", &[]).await;
    assert_eq!(late.matches(SCRIPT).count(), 1, "{late}");
    assert!(late.contains("data-cf-live="), "{late}");

    let (status, headers, script) = get(&state, "/_cf/live.js", &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/javascript")
    );
    assert!(script.contains("EventSource"));
}

#[tokio::test]
async fn an_action_that_revalidates_a_tag_reaches_the_open_pages() {
    let state = AppState::new();
    // Long before this page, so that only the action below counts.
    let (_, _, page) = get(&state, "/live", &[]).await;
    let response = open(
        &state,
        &stream_of(&page),
        &[("accept-encoding", "gzip, br")],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    assert!(response.headers().get(header::CONTENT_ENCODING).is_none());
    assert!(
        response.headers()[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("no-store")
    );
    let mut stream = response.into_body().into_data_stream();
    next(&mut stream).await;

    let jar = press_add(&state).await;
    let said = next(&mut stream).await;
    assert!(said.starts_with("event: changed\n"), "{said}");
    // It says that something changed, and nothing about what.
    assert!(!said.contains("Ada"), "{said}");

    let (status, _, fresh) = get(&state, "/live", &[REFRESH]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(fresh.contains("<li>Ada &lt;b&gt;</li>"), "{fresh}");

    // The message is for the page this visitor opens next, not for a refresh behind their back.
    let theirs = [REFRESH, ("cookie", jar.as_str())];
    let (status, headers, _) = get(&state, "/live", &theirs).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(headers.get(header::SET_COOKIE).is_none());
    let (_, _, opened) = get(&state, "/live", &[("cookie", jar.as_str())]).await;
    assert!(opened.contains("Added."), "{opened}");
}

/// A change made after the page was rendered and before its stream opened is not lost.
#[tokio::test]
async fn a_change_before_the_stream_opened_is_told_at_once() {
    let state = AppState::new();
    let (_, _, page) = get(&state, "/live", &[]).await;
    press_add(&state).await;
    let response = open(&state, &stream_of(&page), &[]).await;
    let first = next(&mut response.into_body().into_data_stream()).await;
    assert!(first.starts_with("event: changed\n"), "{first}");
}

#[tokio::test]
async fn a_refresh_goes_through_the_guard() {
    let state = AppState::new();
    let member = [REFRESH, ("x-member", "Ada")];
    let (status, _, board) = get(&state, "/staff/desk/board", &member).await;
    assert_eq!(status, StatusCode::OK);
    assert!(board.contains("board secret"));
    // Signed out since.
    let (status, _, refused) = get(&state, "/staff/desk/board", &[REFRESH]).await;
    assert_ne!(status, StatusCode::OK);
    assert!(!refused.contains("board secret"), "{refused}");
}

#[tokio::test]
async fn the_stream_answers_only_what_a_page_of_this_site_asks() {
    let state = AppState::new();
    for query in [
        "",
        "?",
        "?t=rooms&at=0",
        "?t=0123456789abcdef",
        "?at=0",
        "?t=0123456789abcdef&at=x",
        "?t=0123456789abcdef&at=0&at=0",
        "?t=0123456789abcdef&at=0&x=1",
    ] {
        let (status, _, body) = get(&state, &format!("/_cf/live{query}"), &[]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(body, "", "{query}");
    }
    let many = vec!["0123456789abcdef"; 65].join(",");
    let (status, _, _) = get(&state, &format!("/_cf/live?t={many}&at=0"), &[]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let foreign = [("sec-fetch-site", "cross-site")];
    let (status, _, _) = get(&state, "/_cf/live?t=0123456789abcdef&at=0", &foreign).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_handler_streams_typed_events_and_keeps_some_back() {
    let state = AppState::new();
    let response = open(&state, "/live/events", &[]).await;
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    let mut events = response.into_body().into_data_stream();
    assert!(next(&mut events).await.starts_with("retry:"));

    let booked = |room, guest: &str| Booked {
        room,
        guest: guest.to_owned(),
    };
    BOOKED.send(&booked(100, "not for them"));
    BOOKED.send(&booked(7, "Ada\n\ndata: forged"));
    // One message, whatever the guest is called.
    assert_eq!(
        next(&mut events).await,
        "data: {\"room\":7,\"guest\":\"Ada\\n\\ndata: forged\"}\n\n"
    );
}
