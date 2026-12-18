use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;
use crate::highlight::Lang;

pub fn metadata() -> Metadata {
    Metadata::new().title("Testing · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("setup", "Setup"),
    ("pages", "Testing a page"),
    ("forms", "Testing a form"),
    ("compile-errors", "What the compiler covers"),
];

const CARGO: &str = r#"[dev-dependencies]
tower = { version = "0.5", features = ["util"] }
serde_urlencoded = "0.7""#;

const PAGE: &str = r#"use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::http::{Request, StatusCode};
use my_app::AppState;
use tower::ServiceExt;

async fn get(path: &str) -> (StatusCode, String) {
    let app = my_app::router().with_state(AppState::demo());
    let request = Request::get(path).body(Body::empty()).unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn room_page_shows_the_room() {
    let (status, html) = get("/rooms/1").await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("<h3>Garden room</h3>"), "{html}");
}"#;

const FORM: &str = r#"// 1. Load the page as a browser would, and keep the cookie it sets.
let page = get(&state, "/rooms/1", None).await;
let cookie = page.set_cookie.unwrap();

// 2. Send the form back with its hidden fields.
let fields = [
    ("_cf_csrf", hidden(&page.html, "_cf_csrf")),
    ("_cf_page", hidden(&page.html, "_cf_page")),
    ("name", "Ada".to_owned()),
    ("nights", "3".to_owned()),
];
let request = Request::post(action(&page.html))
    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
    .header(header::COOKIE, cookie)
    .body(Body::from(serde_urlencoded::to_string(fields).unwrap()))
    .unwrap();

// 3. A good post redirects with 303; a bad one renders the page again with 422.
let reply = send(&state, request).await;
assert_eq!(reply.status, StatusCode::SEE_OTHER);"#;

const RUN: &str = "cargo test -p my_app";

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Building your app" title="Testing" toc={TOC}
            prev={Some((Route::DocsCaching, "Caching and static pages"))}
            next={Some((Route::DocsConfiguration, "Configuration"))}>
            <p class="lede">
                "The generated " <code>"router()"</code> " is a normal Axum router, so tests send "
                "it requests directly. No server, no port and no browser."
            </p>

            <h2 id="setup">"Setup"</h2>
            <p>
                "Integration tests live in tests/ as usual. Add tower for " <code>"oneshot"</code>
                ", and serde_urlencoded if you test forms."
            </p>
            <Code lang={Lang::Toml} file="Cargo.toml" code={CARGO} />
            <Code lang={Lang::Shell} file="Terminal" code={RUN} />

            <h2 id="pages">"Testing a page"</h2>
            <p>
                "Build the router with test state, send one request, and check the status and the "
                "HTML. Layouts and metadata run exactly as they do in production."
            </p>
            <Code file="tests/routes.rs" code={PAGE} />

            <h2 id="forms">"Testing a form"</h2>
            <p>
                "Actions check a CSRF token, so a test posts the way a browser with JavaScript "
                "turned off does: load the page, keep the " <code>"cf_csrf"</code> " cookie, and "
                "send the form back with its hidden fields. The hello example's "
                <code>"tests/booking.rs"</code> " has the small helpers used here."
            </p>
            <Code file="tests/booking.rs" code={FORM} />
            <p>
                "The same approach tests the failure paths: a missing cookie or a token from "
                "another session answers 403, and invalid input renders the page again with 422 "
                "and the field errors."
            </p>

            <h2 id="compile-errors">"What the compiler covers"</h2>
            <p>
                "Some mistakes never reach a test. Broken links, wrong route parameters, unknown "
                "component props and forms pointed at something that is not an action all fail "
                "to compile, so tests can focus on behaviour."
            </p>
        </DocPage>
    }
}
