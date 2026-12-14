//! M7: `/rooms` is kept in memory and a booking request revalidates it; the room page's
//! availability is cached data, shown in place once kept; `/about` is static.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use std::time::{Duration, Instant};

use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::http::{HeaderMap, Request, StatusCode, header};
use hello::AppState;
use tower::ServiceExt;

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    html: String,
}

async fn send(state: &AppState, request: Request<Body>) -> Reply {
    let response = hello::router()
        .with_state(state.clone())
        .oneshot(request)
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    Reply {
        status,
        headers,
        html: String::from_utf8(body.to_vec()).unwrap(),
    }
}

async fn get(state: &AppState, path: &str) -> Reply {
    send(state, Request::get(path).body(Body::empty()).unwrap()).await
}

fn cache(reply: &Reply) -> &str {
    reply
        .headers
        .get("x-coldforge-cache")
        .map_or("none", |value| value.to_str().unwrap())
}

fn hidden(html: &str, name: &str) -> String {
    let (_, rest) = html
        .split_once(&format!(r#"name="{name}" value=""#))
        .unwrap_or_else(|| panic!("no {name} in {html}"));
    rest.split_once('"').unwrap().0.replace("&amp;", "&")
}

#[tokio::test]
async fn the_rooms_list_is_kept_until_a_booking_revalidates_it() {
    let state = AppState::demo();
    let first = get(&state, "/rooms").await;
    assert_eq!((first.status, cache(&first)), (StatusCode::OK, "miss"));
    let second = get(&state, "/rooms").await;
    assert_eq!(cache(&second), "hit");
    assert!(!second.html.contains("asked"), "{}", second.html);

    // The room page streams its availability the first time, then has it at once.
    let started = Instant::now();
    let room = get(&state, "/rooms/2").await;
    assert!(started.elapsed() >= Duration::from_millis(400));
    assert!(
        room.html.contains("Checking availability..."),
        "streamed: {}",
        room.html
    );
    let started = Instant::now();
    let again = get(&state, "/rooms/2").await;
    assert!(
        started.elapsed() < Duration::from_millis(300),
        "the data was kept"
    );
    assert!(
        again
            .html
            .contains(r#"<h3>This month</h3><p class="availability">30 of 30 nights free.</p>"#),
        "in place, with no fallback: {}",
        again.html
    );

    // A booking request: the action revalidates `rooms`.
    let cookie = room.headers[header::SET_COOKIE].to_str().unwrap();
    let cookie = cookie.split(';').next().unwrap().to_owned();
    let action = room
        .html
        .split_once(r#"<form method="post" action=""#)
        .unwrap()
        .1;
    let action = action.split_once('"').unwrap().0;
    let fields = [
        ("_cf_csrf", hidden(&room.html, "_cf_csrf")),
        ("_cf_page", hidden(&room.html, "_cf_page")),
        ("room", "2".to_owned()),
        ("name", "Ada".to_owned()),
        ("nights", "4".to_owned()),
    ];
    let posted = send(
        &state,
        Request::post(action)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, &cookie)
            .body(Body::from(serde_urlencoded::to_string(fields).unwrap()))
            .unwrap(),
    )
    .await;
    assert_eq!(posted.status, StatusCode::SEE_OTHER, "{}", posted.html);

    let after = get(&state, "/rooms").await;
    assert_eq!(cache(&after), "miss");
    assert!(
        after.html.contains("<small>1 asked</small>"),
        "{}",
        after.html
    );
    let room = get(&state, "/rooms/2").await;
    assert!(room.html.contains("26 of 30 nights free."), "{}", room.html);
}

#[tokio::test]
async fn the_about_page_is_static() {
    let state = AppState::demo();
    let first = get(&state, "/about").await;
    assert_eq!(first.status, StatusCode::OK);
    // `serve` renders it at start; a router on its own renders it on the first visit.
    assert!(matches!(cache(&first), "miss" | "hit"), "{}", cache(&first));
    assert!(first.html.contains("<h1>About</h1>"));
    assert_eq!(cache(&get(&state, "/about").await), "hit");
}
