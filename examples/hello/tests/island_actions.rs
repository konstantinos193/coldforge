//! Actions called from islands: the booking island on `/rooms/{id}/book` calls the same
//! `request_booking` action as the plain form, with the token from `/_cf/csrf`, and gets JSON.
//! The same page still works as a plain form without JavaScript.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use coldforge::Action;
use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::http::{Request, StatusCode, header};
use hello::AppState;
use hello::actions::request_booking;
use tower::ServiceExt;

struct Reply {
    status: StatusCode,
    location: Option<String>,
    set_cookie: Vec<String>,
    cache_control: Option<String>,
    content_type: Option<String>,
    body: String,
}

async fn send(state: &AppState, request: Request<Body>) -> Reply {
    let response = hello::router()
        .with_state(state.clone())
        .oneshot(request)
        .await
        .unwrap();
    let header = |name| {
        response
            .headers()
            .get(name)
            .map(|value: &header::HeaderValue| value.to_str().unwrap().to_owned())
    };
    let location = header(header::LOCATION);
    let cache_control = header(header::CACHE_CONTROL);
    let content_type = header(header::CONTENT_TYPE);
    let set_cookie = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| value.to_str().unwrap().to_owned())
        .collect();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    Reply {
        status,
        location,
        set_cookie,
        cache_control,
        content_type,
        body: String::from_utf8(body.to_vec()).unwrap(),
    }
}

/// `name=value` of the first cookie set, for the next request.
fn cookie_set(reply: &Reply, name: &str) -> Option<String> {
    reply
        .set_cookie
        .iter()
        .find(|cookie| cookie.starts_with(&format!("{name}=")))
        .map(|cookie| cookie.split(';').next().unwrap().to_owned())
}

/// The CSRF token and its cookie, as an island gets them.
async fn token(state: &AppState) -> (String, String) {
    let reply = send(
        state,
        Request::get("/_cf/csrf").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.cache_control.as_deref(), Some("no-store"));
    let cookie = cookie_set(&reply, "cf_csrf").expect("the CSRF cookie");
    assert_eq!(cookie, format!("cf_csrf={}", reply.body));
    (reply.body, cookie)
}

/// Call the booking action as the island does, with `token` in the header.
async fn call(state: &AppState, cookie: &str, token: Option<&str>, body: &str) -> Reply {
    let mut request = Request::post(<request_booking as Action>::PATH)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::COOKIE, cookie)
        .header("x-cf-call", "1");
    if let Some(token) = token {
        request = request.header("x-cf-csrf", token);
    }
    send(state, request.body(Body::from(body.to_owned())).unwrap()).await
}

fn json(reply: &Reply) -> serde_json::Value {
    assert_eq!(reply.content_type.as_deref(), Some("application/json"));
    // `private` too, from the session layer.
    assert!(reply.cache_control.as_deref().unwrap().contains("no-store"));
    serde_json::from_str(&reply.body).unwrap()
}

#[test]
fn the_island_stub_calls_the_action_the_form_posts_to() {
    assert_eq!(
        hello_islands::REQUEST_BOOKING.path(),
        <request_booking as Action>::PATH
    );
}

#[tokio::test]
async fn a_valid_call_writes_once_and_answers_with_the_notice() {
    let state = AppState::demo();
    let (token, cookie) = token(&state).await;

    let reply = call(
        &state,
        &cookie,
        Some(&token),
        "room=1&name=Ada&nights=3&_cf_page=%2Frooms%2F1%2Fbook",
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(
        json(&reply),
        serde_json::json!({
            "location": "/rooms/1/book",
            "flash": { "notice": "Thanks Ada, we got your request." },
        })
    );
    assert_eq!(state.requests_for(1).len(), 1);
    // The island showed the notice, so the session does not keep it for the next page.
    let session = cookie_set(&reply, "cf_session");
    assert!(session.is_none(), "{:?}", reply.set_cookie);
    let page = send(
        &state,
        Request::get("/rooms/1/book")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(!page.body.contains("Thanks Ada"));
}

#[tokio::test]
async fn invalid_input_answers_field_errors_and_writes_nothing() {
    let state = AppState::demo();
    let (token, cookie) = token(&state).await;

    let reply = call(&state, &cookie, Some(&token), "room=1&name=+&nights=forty").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        json(&reply),
        serde_json::json!({
            "message": null,
            "fields": {
                "name": "Tell us your name",
                "nights": "Choose from 1 to 14 nights",
            },
        })
    );

    // A room that does not exist is about the form as a whole.
    let reply = call(&state, &cookie, Some(&token), "room=9&name=Ada&nights=2").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json(&reply)["message"], "That room does not exist");

    // Malformed: a field the form type cannot read is refused before the action runs.
    let reply = call(
        &state,
        &cookie,
        Some(&token),
        "room=first&name=Ada&nights=2",
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(json(&reply)["fields"]["room"], "Enter a valid value.");
    let reply = call(&state, &cookie, Some(&token), "name=Ada&nights=2").await;
    assert_eq!(json(&reply)["fields"]["room"], "Fill in this field.");

    // Oversized: refused while reading, before the action runs.
    let big = format!("room=1&nights=2&name={}", "a".repeat(3 << 20));
    let reply = call(&state, &cookie, Some(&token), &big).await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);

    assert!(state.requests_for(1).is_empty());
    assert!(state.requests_for(9).is_empty());
}

#[tokio::test]
async fn calls_without_a_valid_token_are_refused() {
    let state = AppState::demo();
    let (token, cookie) = token(&state).await;
    let body = "room=1&name=Mallory&nights=2";

    for (cookie, token) in [
        // No token in the header.
        (cookie.as_str(), None),
        // A token that is not the cookie's.
        (
            cookie.as_str(),
            Some("0".repeat(64) + "." + &"0".repeat(64)),
        ),
        // The header without the cookie it repeats.
        ("", Some(token.clone())),
    ] {
        let reply = call(&state, cookie, token.as_deref(), body).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{cookie:?} {token:?}");
    }

    // Another site's page can make the browser ask for a token, but is refused.
    let reply = send(
        &state,
        Request::get("/_cf/csrf")
            .header(header::COOKIE, &cookie)
            .header("sec-fetch-site", "cross-site")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(reply.body.is_empty());

    // And so is a call it makes.
    let request = Request::post(<request_booking as Action>::PATH)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::COOKIE, &cookie)
        .header("x-cf-csrf", &token)
        .header("x-cf-call", "1")
        .header("sec-fetch-site", "cross-site")
        .body(Body::from(body))
        .unwrap();
    assert_eq!(send(&state, request).await.status, StatusCode::FORBIDDEN);

    assert!(state.requests_for(1).is_empty());
}

/// The `value` of the hidden input named `name`.
fn hidden(html: &str, name: &str) -> String {
    let (_, rest) = html
        .split_once(&format!(r#"name="{name}" value=""#))
        .unwrap_or_else(|| panic!("no {name} in {html}"));
    rest.split_once('"').unwrap().0.replace("&amp;", "&")
}

/// Post the booking page's form as a browser with scripts off.
async fn post(state: &AppState, page: &Reply, cookie: &str, name: &str, nights: &str) -> Reply {
    let fields = [
        ("_cf_csrf", hidden(&page.body, "_cf_csrf")),
        ("_cf_page", hidden(&page.body, "_cf_page")),
        ("room", hidden(&page.body, "room")),
        ("name", name.to_owned()),
        ("nights", nights.to_owned()),
    ];
    let request = Request::post(<request_booking as Action>::PATH)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::COOKIE, cookie)
        .body(Body::from(serde_urlencoded::to_string(fields).unwrap()))
        .unwrap();
    send(state, request).await
}

async fn get(state: &AppState, path: &str, cookie: &str) -> Reply {
    let request = Request::get(path).header(header::COOKIE, cookie);
    send(state, request.body(Body::empty()).unwrap()).await
}

#[tokio::test]
async fn without_javascript_the_island_page_is_a_plain_form() {
    let state = AppState::demo();
    let page = send(
        &state,
        Request::get("/rooms/1/book").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    let cookie = cookie_set(&page, "cf_csrf").expect("the CSRF cookie");
    // The fields are an island, inside a real form that posts to the action.
    let action = format!(
        r#"<form method="post" action="{}" data-cf-form>"#,
        <request_booking as Action>::PATH
    );
    assert!(page.body.contains(&action), "{}", page.body);
    assert!(page.body.contains(r#"data-cf="BookingFields""#));
    assert!(page.body.contains(r#"data-load="interaction""#));

    // Bad input: the page again, the errors by the fields and what was typed kept.
    // It comes back as a redirect to the page (so the address bar shows the page), which shows
    // the post kept in the session.
    let reply = post(&state, &page, &cookie, " ", "forty <2>").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(reply.location.as_deref(), Some("/rooms/1/book"));
    let session = cookie_set(&reply, "cf_session").expect("the session cookie");
    let reply = get(&state, "/rooms/1/book", &format!("{cookie}; {session}")).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("Tell us your name"), "{}", reply.body);
    assert!(reply.body.contains("Choose from 1 to 14 nights"));
    assert!(
        reply.body.contains(r#"value="forty &lt;2&gt;""#),
        "{}",
        reply.body
    );
    assert!(state.requests_for(1).is_empty());

    // Fixed: back to the same page, with the notice and the count.
    let reply = post(&state, &reply, &cookie, "Ada", "3").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(reply.location.as_deref(), Some("/rooms/1/book"));
    let session = cookie_set(&reply, "cf_session").expect("the session cookie");
    let page = get(&state, "/rooms/1/book", &format!("{cookie}; {session}")).await;
    assert!(
        page.body
            .contains(r#"<p class="notice">Thanks Ada, we got your request.</p>"#),
        "{}",
        page.body
    );
    // The count is reactive in the island, so it sits between hydration markers.
    assert!(
        page.body.contains("<!--[-->1<!--]--> requests so far."),
        "{}",
        page.body
    );
    assert_eq!(state.requests_for(1).len(), 1);
}
