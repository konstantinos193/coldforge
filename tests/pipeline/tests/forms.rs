//! Rules stated once on a form's type: checked before the action runs, all reported at once, and
//! written on its inputs. And uploads, limited per action.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use coldforge::Action;
use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::http::{Request, StatusCode, header};
use coldforge_pipeline_tests::AppState;
use coldforge_pipeline_tests::actions::{archive, avatar, join};
use tower::ServiceExt;

/// A browser on one page: its cookies, and the token in the forms it shows.
struct Visit {
    state: AppState,
    cookies: Vec<(String, String)>,
    token: String,
    greek: bool,
}

impl Visit {
    async fn to(path: &str) -> (Self, String) {
        let mut visit = Self {
            state: AppState::new(),
            cookies: Vec::new(),
            token: String::new(),
            greek: false,
        };
        let (_, body) = visit.get(path).await;
        visit.token = body
            .split_once(r#"name="_cf_csrf" value=""#)
            .unwrap()
            .1
            .split_once('"')
            .unwrap()
            .0
            .to_owned();
        (visit, body)
    }

    async fn send(&mut self, mut request: Request<Body>) -> (StatusCode, String) {
        let jar: Vec<_> = self
            .cookies
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        let headers = request.headers_mut();
        if !jar.is_empty() {
            headers.insert(header::COOKIE, jar.join("; ").parse().unwrap());
        }
        if self.greek {
            headers.insert("x-greek", "1".parse().unwrap());
        }
        let response = coldforge_pipeline_tests::router()
            .with_state(self.state.clone())
            .oneshot(request)
            .await
            .unwrap();
        for cookie in response.headers().get_all(header::SET_COOKIE) {
            let pair = cookie.to_str().unwrap().split(';').next().unwrap();
            let (name, value) = pair.split_once('=').unwrap();
            self.cookies.retain(|(known, _)| known != name);
            if !value.is_empty() {
                self.cookies.push((name.to_owned(), value.to_owned()));
            }
        }
        let status = response.status();
        let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    async fn get(&mut self, path: &str) -> (StatusCode, String) {
        self.send(Request::get(path).body(Body::empty()).unwrap())
            .await
    }

    /// Post `/join`'s form, then load the page it answers with.
    async fn join(&mut self, fields: &[(&str, &str)]) -> (StatusCode, String) {
        let mut all = vec![("_cf_csrf", self.token.as_str()), ("_cf_page", "/join")];
        all.extend(fields);
        let body = serde_urlencoded::to_string(all).unwrap();
        let request = Request::post(join::PATH)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap();
        assert_eq!(self.send(request).await.0, StatusCode::SEE_OTHER);
        self.get("/join").await
    }

    /// Post a file of `size` bytes to an action of `/files`.
    async fn file(&mut self, action: &str, size: usize) -> StatusCode {
        let mut body = Vec::new();
        for (name, value) in [("_cf_csrf", self.token.as_str()), ("_cf_page", "/files")] {
            body.extend(
                format!(
                    "--B\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
                )
                .into_bytes(),
            );
        }
        body.extend(
            b"--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"f.bin\"\r\n\r\n",
        );
        body.resize(body.len() + size, b'x');
        body.extend(b"\r\n--B--\r\n");
        let request = Request::post(action)
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=B")
            .body(Body::from(body))
            .unwrap();
        self.send(request).await.0
    }
}

const GOOD: [(&str, &str); 5] = [
    ("full-name", "Ada"),
    ("email", "ada@example.com"),
    ("password", "correct horse battery"),
    ("guests", "2"),
    ("code", ""),
];

fn with<'a>(field: &'a str, value: &'a str) -> Vec<(&'a str, &'a str)> {
    let mut fields = GOOD.to_vec();
    fields.retain(|(name, _)| *name != field);
    fields.push((field, value));
    fields
}

#[tokio::test]
async fn the_rules_are_on_the_inputs() {
    let (_, page) = Visit::to("/join").await;
    let input = |name: &str| {
        page.split("<input ")
            .find(|input| input.contains(&format!("name=\"{name}\"")))
            .unwrap()
            .split_once('>')
            .unwrap()
            .0
            .to_owned()
    };
    assert!(input("full-name").contains("required"));
    let email = input("email");
    assert!(
        email.contains("type=\"email\"") && email.contains("required"),
        "{email}"
    );
    assert!(input("password").contains("minlength=\"12\""));
    let guests = input("guests");
    assert!(
        guests.contains("min=\"1\"") && guests.contains("max=\"8\""),
        "{guests}"
    );
    let code = input("code");
    assert!(code.contains("pattern=\"[A-Z]{3}[0-9]{2}\""), "{code}");
    assert!(!code.contains("required"), "{code}");
    assert!(!page.contains("aria-invalid"), "nothing is wrong yet");
}

#[tokio::test]
async fn every_problem_is_shown_at_once_and_the_action_never_runs() {
    let (mut visit, _) = Visit::to("/join").await;
    let (status, page) = visit
        .join(&[
            ("full-name", " "),
            ("email", "nobody"),
            ("password", "short-one"),
            ("guests", "two"),
            ("code", "abc"),
        ])
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    for problem in [
        "Tell us your name",
        "Enter an email address.",
        "Use at least 12 characters.",
        "Enter a number from 1 to 8.",
        "Enter a valid value.",
    ] {
        assert!(page.contains(problem), "{problem} in {page}");
    }
    assert_eq!(page.matches("aria-invalid=\"true\"").count(), 5, "{page}");
    assert!(page.contains("value=\"nobody\"") && page.contains("value=\"two\""));
    assert!(!page.contains("short-one"), "a password came back");
    assert!(visit.state.entries().is_empty(), "the action ran");
}

#[tokio::test]
async fn good_input_reaches_the_action() {
    let (mut visit, _) = Visit::to("/join").await;
    let (status, _) = visit.join(&GOOD).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(visit.state.entries(), ["Ada x2"]);
    // An optional field that is sent has to follow its rule, and one that does passes.
    visit.join(&with("code", "NEW01")).await;
    assert_eq!(visit.state.entries().len(), 2);
}

/// The browser's own checks are a courtesy: a client that skips them meets the same rules.
#[tokio::test]
async fn each_rule_holds_on_its_own() {
    for (field, value, problem) in [
        ("full-name", "", "Tell us your name"),
        ("email", "", "Fill in this field."),
        ("email", "a@b@c", "Enter an email address."),
        ("password", "elevenchars", "Use at least 12 characters."),
        ("guests", "0", "Enter a number from 1 to 8."),
        ("guests", "9", "Enter a number from 1 to 8."),
        ("guests", "1.5", "Enter a number from 1 to 8."),
        ("guests", "NaN", "Enter a number from 1 to 8."),
        ("code", "XABC12X", "Enter a valid value."),
        ("code", "OLD99", "This code has expired"),
    ] {
        let (mut visit, _) = Visit::to("/join").await;
        let (status, page) = visit.join(&with(field, value)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{field}={value}");
        assert!(page.contains(problem), "{field}={value}: {page}");
        assert_eq!(
            page.matches("aria-invalid=\"true\"").count(),
            1,
            "{field}={value}"
        );
        assert!(visit.state.entries().is_empty(), "{field}={value} ran");
    }
}

#[tokio::test]
async fn a_field_that_was_not_sent_is_missing() {
    let (mut visit, _) = Visit::to("/join").await;
    let (status, page) = visit.join(&[("full-name", "Ada")]).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(page.matches("Fill in this field.").count(), 3, "{page}");
}

#[tokio::test]
async fn messages_follow_the_visitors_language() {
    let (mut visit, _) = Visit::to("/join").await;
    visit.greek = true;
    let mut fields = with("email", "");
    fields.retain(|(name, _)| *name != "full-name");
    fields.push(("full-name", ""));
    let (_, page) = visit.join(&fields).await;
    assert!(page.contains("Συμπληρώστε: email"), "{page}");
    // Words written next to the rule stay, unless the app has its own for them.
    assert!(page.contains("Tell us your name"), "{page}");
}

#[tokio::test]
async fn each_action_has_its_own_upload_limit() {
    const MB: usize = 1 << 20;
    let (mut visit, _) = Visit::to("/files").await;
    // Over the default of 10 MiB, which this action raised.
    assert_eq!(
        visit.file(archive::PATH, 12 * MB).await,
        StatusCode::SEE_OTHER
    );
    assert_eq!(
        visit.state.uploads(),
        [(String::new(), "f.bin".to_owned(), 12 * MB)]
    );
    assert_eq!(
        visit.file(archive::PATH, 21 * MB).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    // Lowered next to it.
    assert_eq!(visit.file(avatar::PATH, 100).await, StatusCode::SEE_OTHER);
    assert_eq!(
        visit.file(avatar::PATH, 4096).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        visit.state.uploads().len(),
        2,
        "a refused upload reached its action"
    );
}
