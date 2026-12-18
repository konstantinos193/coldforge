//! M2 acceptance: on a room's page, a form posts, validates, shows field errors with the old
//! input, redirects, works with JavaScript off, and CSRF is enforced.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::http::{Request, StatusCode, header};
use hello::AppState;
use tower::ServiceExt;

struct Reply {
    status: StatusCode,
    location: Option<String>,
    set_cookie: Option<String>,
    html: String,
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
    let (location, set_cookie) = (header(header::LOCATION), header(header::SET_COOKIE));
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    Reply {
        status,
        location,
        set_cookie,
        html: String::from_utf8(body.to_vec()).unwrap(),
    }
}

/// The `value` of the hidden input named `name`.
fn hidden(html: &str, name: &str) -> String {
    let (_, rest) = html
        .split_once(&format!(r#"name="{name}" value=""#))
        .unwrap_or_else(|| panic!("no {name} in {html}"));
    rest.split_once('"').unwrap().0.replace("&amp;", "&")
}

/// The form's `action`.
fn action(html: &str) -> String {
    let (_, rest) = html.split_once(r#"<form method="post" action=""#).unwrap();
    rest.split_once('"').unwrap().0.to_owned()
}

/// Post the booking form from `page`, as a browser with scripts off, with `cookie`.
async fn ask(state: &AppState, page: &Reply, cookie: &str, name: &str, nights: &str) -> Reply {
    let fields = [
        ("_cf_csrf", hidden(&page.html, "_cf_csrf")),
        ("_cf_page", hidden(&page.html, "_cf_page")),
        ("room", hidden(&page.html, "room")),
        ("name", name.to_owned()),
        ("nights", nights.to_owned()),
    ];
    let request = Request::post(action(&page.html))
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::COOKIE, cookie)
        .body(Body::from(serde_urlencoded::to_string(fields).unwrap()))
        .unwrap();
    send(state, request).await
}

async fn get(state: &AppState, path: &str, cookie: Option<&str>) -> Reply {
    let mut request = Request::get(path);
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    send(state, request.body(Body::empty()).unwrap()).await
}

#[tokio::test]
async fn booking_form_validates_redirects_and_is_csrf_protected() {
    let state = AppState::demo();

    // The room page renders a real form, and hands out the CSRF cookie with it.
    let page = get(&state, "/rooms/1", None).await;
    assert_eq!(page.status, StatusCode::OK);
    let set_cookie = page.set_cookie.clone().expect("the CSRF cookie");
    let cookie = set_cookie.split(';').next().unwrap().to_owned();
    assert!(
        page.html
            .contains("<p class=\"requests\">0 requests so far.</p>")
    );

    // Bad input: the same page again, 422, an error per field, what was typed kept.
    // Sent back to the page with a redirect, so the address bar shows the room, not the action.
    let reply = ask(&state, &page, &cookie, " ", "forty <2>").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.html);
    assert_eq!(reply.location.as_deref(), Some("/rooms/1"));
    let session = reply
        .set_cookie
        .expect("the session cookie, holding the post");
    let session = session.split(';').next().unwrap();
    let reply = get(&state, "/rooms/1", Some(&format!("{cookie}; {session}"))).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.html.starts_with("<!DOCTYPE html>"), "{}", reply.html);
    assert!(
        reply.html.contains("<h3>Garden room</h3>"),
        "{}",
        reply.html
    );
    assert!(
        reply
            .html
            .contains(r#"<p class="error">Tell us your name</p>"#)
    );
    assert!(
        reply
            .html
            .contains(r#"<p class="error">Choose from 1 to 14 nights</p>"#)
    );
    assert!(
        reply.html.contains(r#"value="forty &lt;2&gt;""#),
        "{}",
        reply.html
    );
    assert!(state.requests_for(1).is_empty());

    // Fixed: back to the room, which now counts the request.
    let reply = ask(&state, &reply, &cookie, "Ada", "3").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.html);
    assert_eq!(reply.location.as_deref(), Some("/rooms/1"));
    // The action left a note in the session cookie, encrypted.
    let session = reply.set_cookie.expect("the session cookie");
    assert!(session.starts_with("cf_session="), "{session}");
    assert!(!session.contains("Ada"));
    let session = session.split(';').next().unwrap();
    let cookies = format!("{cookie}; {session}");
    let page = get(&state, "/rooms/1", Some(&cookies)).await;
    assert!(
        page.html
            .contains("<p class=\"requests\">1 requests so far.</p>")
    );
    assert!(!page.html.contains("class=\"error\""));
    assert!(
        page.html
            .contains(r#"<p class="notice">Thanks Ada, we got your request.</p>"#),
        "{}",
        page.html
    );
    // Shown once: the page deletes the note, and the next visit has none.
    let deleted = page.set_cookie.clone().expect("the session cookie deleted");
    assert!(
        deleted.starts_with("cf_session=; Path=/; Max-Age=0"),
        "{deleted}"
    );
    let again = get(&state, "/rooms/1", Some(&cookie)).await;
    assert!(!again.html.contains("class=\"notice\""));

    // Without the cookie the same form is refused: another site cannot post it for you.
    let reply = ask(&state, &page, "", "Mallory", "2").await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(state.requests_for(1).len(), 1);
}
