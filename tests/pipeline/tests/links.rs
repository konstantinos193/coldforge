//! Pages the browser fetches ahead of a click (`Speculation-Rules`), and what a failed post keeps
//! of a password: nothing.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use coldforge::Action;
use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::http::{HeaderMap, Request, StatusCode, header};
use coldforge_pipeline_tests::AppState;
use coldforge_pipeline_tests::actions::sign_in;
use tower::ServiceExt;

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

/// A browser: it keeps its cookies.
struct Browser {
    state: AppState,
    cookies: Vec<(String, String)>,
}

impl Browser {
    fn new() -> Self {
        Self {
            state: AppState::new(),
            cookies: Vec::new(),
        }
    }

    async fn send(&mut self, mut request: Request<Body>) -> Reply {
        let jar: Vec<String> = self
            .cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        if !jar.is_empty() {
            request
                .headers_mut()
                .insert(header::COOKIE, jar.join("; ").parse().unwrap());
        }
        let response = coldforge_pipeline_tests::router()
            .with_state(self.state.clone())
            .oneshot(request)
            .await
            .unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        for cookie in headers.get_all(header::SET_COOKIE) {
            let pair = cookie.to_str().unwrap().split(';').next().unwrap();
            let (name, value) = pair.split_once('=').unwrap();
            self.cookies.retain(|(known, _)| known != name);
            if !value.is_empty() {
                self.cookies.push((name.to_owned(), value.to_owned()));
            }
        }
        let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        Reply {
            status,
            headers,
            body: String::from_utf8(body.to_vec()).unwrap(),
        }
    }

    async fn get(&mut self, path: &str) -> Reply {
        self.send(Request::get(path).body(Body::empty()).unwrap())
            .await
    }

    /// Fetch `path` the way Chrome does for a speculation rule.
    async fn prefetch(&mut self, path: &str) -> Reply {
        self.send(
            Request::get(path)
                .header("sec-purpose", "prefetch")
                .header("sec-fetch-dest", "document")
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    async fn sign_in(&mut self, password: &str) -> Reply {
        let page = self.get("/signin").await;
        let token = page
            .body
            .split_once(r#"name="_cf_csrf" value=""#)
            .unwrap()
            .1
            .split_once('"')
            .unwrap()
            .0
            .to_owned();
        let fields = [
            ("_cf_csrf", token.as_str()),
            ("_cf_page", "/signin"),
            ("email", "ada@example.com"),
            ("password", password),
        ];
        self.send(
            Request::post(sign_in::PATH)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(serde_urlencoded::to_string(fields).unwrap()))
                .unwrap(),
        )
        .await
    }
}

fn header_text<'a>(reply: &'a Reply, name: &str) -> Option<&'a str> {
    reply.headers.get(name).map(|value| value.to_str().unwrap())
}

#[tokio::test]
async fn pages_name_the_rules_and_the_policy_stays_as_it_was() {
    let mut browser = Browser::new();
    let page = browser.get("/search?q=x").await;
    let rules = header_text(&page, "speculation-rules").unwrap();
    let url = rules.trim_matches('"').to_owned();
    let policy = header_text(&page, "content-security-policy").unwrap();
    assert!(!policy.contains("speculation"), "{policy}");

    let reply = browser.get(&url).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(
        header_text(&reply, "content-type"),
        Some("application/speculationrules+json")
    );
    assert!(reply.body.starts_with(r#"{"prefetch":"#), "{}", reply.body);
    assert!(header_text(&reply, "speculation-rules").is_none());
}

#[tokio::test]
async fn a_prefetch_never_uses_up_a_flash_message() {
    let mut browser = Browser::new();
    let answer = browser.sign_in("open sesame").await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    assert_eq!(
        header_text(&answer, "clear-site-data"),
        Some("\"prefetchCache\"")
    );

    let ahead = browser.prefetch("/signin").await;
    assert_eq!(ahead.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(ahead.headers.get(header::SET_COOKIE).is_none());

    let page = browser.get("/signin").await;
    assert!(page.body.contains("Welcome back."), "{}", page.body);
    // Shown: nothing waits any more, so pages may be fetched ahead again.
    let ahead = browser.prefetch("/signin").await;
    assert_eq!(ahead.status, StatusCode::OK);
    assert!(!ahead.body.contains("Welcome back."));
}

#[tokio::test]
async fn a_prefetch_never_uses_up_a_failed_post() {
    let mut browser = Browser::new();
    assert_eq!(browser.sign_in("guess").await.status, StatusCode::SEE_OTHER);
    assert_eq!(
        browser.prefetch("/signin").await.status,
        StatusCode::SERVICE_UNAVAILABLE
    );
    let page = browser.get("/signin").await;
    assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(page.body.contains("Wrong email or password"));
}

#[tokio::test]
async fn a_handler_refuses_a_prefetch_but_not_a_fetch() {
    let mut browser = Browser::new();
    let ahead = browser.prefetch("/old-guestbook").await;
    assert_eq!(ahead.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(header_text(&ahead, "cache-control"), Some("no-store"));
    let followed = browser.get("/old-guestbook").await;
    assert_ne!(followed.status, StatusCode::SERVICE_UNAVAILABLE);
}

/// The action needs the password; nothing else may have it afterwards.
#[tokio::test]
async fn a_failed_post_forgets_the_password_and_keeps_the_rest() {
    let mut browser = Browser::new();
    browser.sign_in("hunter2-hunter2").await;
    assert_eq!(browser.state.entries(), ["hunter2-hunter2"]);
    let page = browser.get("/signin").await;
    assert_eq!(page.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(page.body.contains(r#"value="ada@example.com""#));
    assert!(!page.body.contains("hunter2"), "{}", page.body);
}
