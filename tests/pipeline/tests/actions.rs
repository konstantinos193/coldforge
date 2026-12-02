//! `#[action]`: mounted from `app/`, posted to as a form, called directly.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use coldforge::Action;
use coldforge::axum::Form;
use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::extract::State;
use coldforge::axum::http::{Request, StatusCode, header};
use coldforge::axum::response::IntoResponse;
use coldforge_pipeline_tests::actions::{clear, sign};
use coldforge_pipeline_tests::{AppState, Entry};
use tower::ServiceExt;

struct Reply {
    status: StatusCode,
    location: Option<String>,
    body: String,
}

async fn send(state: &AppState, request: Request<Body>) -> Reply {
    let app = coldforge_pipeline_tests::router().with_state(state.clone());
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let location = response
        .headers()
        .get(header::LOCATION)
        .map(|value| value.to_str().unwrap().to_owned());
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    Reply {
        status,
        location,
        body: String::from_utf8(body.to_vec()).unwrap(),
    }
}

fn post_form(path: &str, body: &'static str) -> Request<Body> {
    Request::post(path)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(body))
        .unwrap()
}

#[test]
fn action_urls_are_a_hash_of_the_name() {
    // Pinned: a changed URL breaks forms already open in browsers during a deploy.
    assert_eq!(sign::PATH, "/_cf/action/d92516ef6ff92286");
    assert_eq!(<sign as Action>::NAME, "sign");
    assert_eq!(<clear as Action>::NAME, "clear");
    assert!(clear::PATH.starts_with("/_cf/action/"));
    assert_ne!(sign::PATH, clear::PATH);
}

#[tokio::test]
async fn posting_the_form_runs_the_action() {
    let state = AppState::new();
    let reply = send(&state, post_form(sign::PATH, "name=Ada+%3Cb%3E")).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(reply.location.as_deref(), Some("/guestbook"));
    assert_eq!(state.entries(), ["Ada <b>"]);

    let page = send(
        &state,
        Request::get("/guestbook").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    let form = format!(r#"<form method="post" action="{}">"#, sign::PATH);
    assert!(page.body.contains(&form), "{}", page.body);
    assert!(
        page.body.contains("<li>Ada &lt;b&gt;</li>"),
        "{}",
        page.body
    );
}

async fn guestbook(state: &AppState) -> Reply {
    send(
        state,
        Request::get("/guestbook").body(Body::empty()).unwrap(),
    )
    .await
}

/// The `method` and `action` of the first `<form>` in `html`, read the way a browser would.
fn first_form(html: &str) -> (String, String) {
    let (_, rest) = html.split_once("<form").expect("no <form> in the page");
    let (tag, _) = rest.split_once('>').expect("unclosed <form>");
    let attribute = |name: &str| {
        let (_, value) = tag
            .split_once(&format!(r#" {name}=""#))
            .unwrap_or_else(|| panic!("no {name} in <form{tag}>"));
        value.split_once('"').unwrap().0.to_owned()
    };
    (attribute("method"), attribute("action"))
}

#[tokio::test]
async fn action_form_works_without_javascript() {
    let state = AppState::new();

    // Fill in the form the page rendered, as a browser does with scripts off.
    let page = guestbook(&state).await;
    let (method, action) = first_form(&page.body);
    assert_eq!(method, "post");
    assert_eq!(action, sign::PATH);
    let submit = Request::builder()
        .method(method.to_uppercase().as_str())
        .uri(&action)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from("name=Lin"))
        .unwrap();
    let reply = send(&state, submit).await;

    // 303 back to the page, which now shows the entry.
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(reply.location.as_deref(), Some("/guestbook"));
    let page = guestbook(&state).await;
    assert!(page.body.contains("<li>Lin</li>"), "{}", page.body);
}

#[tokio::test]
async fn actions_only_answer_post() {
    let state = AppState::new();
    let reply = send(
        &state,
        Request::get(sign::PATH).body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn bad_input_is_rejected_before_the_action_runs() {
    let state = AppState::new();
    let missing_field = send(&state, post_form(sign::PATH, "nickname=Ada")).await;
    assert_eq!(missing_field.status, StatusCode::UNPROCESSABLE_ENTITY);

    let not_a_form = Request::post(sign::PATH)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"name":"Ada"}"#))
        .unwrap();
    assert_eq!(
        send(&state, not_a_form).await.status,
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    assert!(state.entries().is_empty());
}

#[tokio::test]
async fn actions_without_a_body_work() {
    let state = AppState::new();
    state.edit_guestbook(|entries| entries.push("Ada".to_owned()));
    let reply = send(
        &state,
        Request::post(clear::PATH).body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert!(reply.body.is_empty());
    assert!(state.entries().is_empty());
}

#[tokio::test]
async fn actions_can_be_called_directly() {
    let state = AppState::new();
    let entry = Entry {
        name: "Grace".to_owned(),
    };
    let response = sign::call(State(state.clone()), Form(entry))
        .await
        .into_response();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(state.entries(), ["Grace"]);
}
