//! Attacks on the accounts that `coldforge new --auth` writes: session fixation, finding out who
//! has an account, links used twice or late, and guarded pages and actions without signing in.
//!
//! `crates/coldforge-cli/tests/auth.rs` puts this file in a freshly generated app and runs it there,
//! once with SQLite and once with Postgres. `demo` is that app's name.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use std::collections::BTreeMap;

use coldforge::axum::Router;
use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::http::{Method, Request, StatusCode, header};
use coldforge::mail::Mailer;
use demo::{AppState, accounts, db};
use tower::ServiceExt;

const PASSWORD: &str = "correct horse battery";

/// The app, with a mailer that keeps what it is given. Tests share a database, so each uses
/// addresses of its own, and one at a time runs the queued jobs.
async fn app() -> (AppState, tokio::sync::MutexGuard<'static, ()>) {
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let turn = ONE.lock().await;
    let state = AppState::new(db::connect().await.unwrap(), Mailer::for_test());
    accounts::jobs(&state).run_due().await.unwrap();
    (state, turn)
}

struct Page {
    status: StatusCode,
    location: String,
    body: String,
}

/// A browser without JavaScript: cookies, links and forms.
#[derive(Clone)]
struct Browser {
    app: Router,
    cookies: BTreeMap<String, String>,
    host: &'static str,
}

impl Browser {
    fn new(state: &AppState) -> Self {
        Self {
            app: demo::router().with_state(state.clone()),
            cookies: BTreeMap::new(),
            host: "localhost",
        }
    }

    async fn send(&mut self, method: Method, path: &str, form: Option<String>) -> Page {
        let cookies: Vec<_> = self
            .cookies
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, self.host)
            .header(header::COOKIE, cookies.join("; "));
        if form.is_some() {
            request = request.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        }
        let request = request.body(Body::from(form.unwrap_or_default())).unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        for cookie in response.headers().get_all(header::SET_COOKIE) {
            let cookie = cookie.to_str().unwrap();
            let (name, value) = cookie.split(';').next().unwrap().split_once('=').unwrap();
            if value.is_empty() || cookie.contains("Max-Age=0") {
                self.cookies.remove(name);
            } else {
                self.cookies.insert(name.to_owned(), value.to_owned());
            }
        }
        let status = response.status();
        let location = response
            .headers()
            .get(header::LOCATION)
            .map_or_else(String::new, |value| value.to_str().unwrap().to_owned());
        let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        Page {
            status,
            location,
            body: String::from_utf8(body.to_vec()).unwrap(),
        }
    }

    async fn get(&mut self, path: &str) -> Page {
        self.send(Method::GET, path, None).await
    }

    /// Open `path`, fill in the form with this button, and press it.
    async fn submit(&mut self, path: &str, button: &str, fields: &[(&str, &str)]) -> Page {
        let page = self.get(path).await;
        let (action, body) = fill(&page.body, button, fields);
        self.send(Method::POST, &action, Some(body)).await
    }

    /// Sign in, and return the page that is shown then: the account, or the form with the error.
    async fn sign_in(&mut self, email: &str, password: &str) -> Page {
        let fields = [("email", email), ("password", password)];
        let answer = self.submit("/sign-in", "Sign in", &fields).await;
        assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.body);
        self.get(&answer.location).await
    }

    async fn is_signed_in(&mut self) -> bool {
        self.get("/account").await.status == StatusCode::OK
    }
}

/// Where the form with this button posts, and what: its hidden fields, then `fields`.
fn fill(html: &str, button: &str, fields: &[(&str, &str)]) -> (String, String) {
    let form = html
        .split("<form")
        .skip(1)
        .map(|form| form.split("</form>").next().unwrap())
        .find(|form| form.contains(&format!(">{button}</button>")))
        .unwrap_or_else(|| panic!("no form with {button} in {html}"));
    let attribute = |tag: &str, name: &str| {
        let after = tag.split_once(&format!("{name}=\""))?.1;
        Some(after.split('"').next().unwrap().to_owned())
    };
    let mut pairs = Vec::new();
    for input in form.split("<input").skip(1) {
        let input = input.split('>').next().unwrap();
        if input.contains("type=\"hidden\"") {
            pairs.push((
                attribute(input, "name").unwrap(),
                attribute(input, "value").unwrap_or_default(),
            ));
        }
    }
    pairs.extend(
        fields
            .iter()
            .map(|&(name, value)| (name.to_owned(), value.to_owned())),
    );
    let body: Vec<_> = pairs
        .iter()
        .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
        .collect();
    (attribute(form, "action").unwrap(), body.join("&"))
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// Do what is queued, and return the path of the link in the newest email.
async fn emailed_link(state: &AppState, to: &str) -> String {
    accounts::jobs(state).run_due().await.unwrap();
    let sent = state.mail.sent();
    let email = sent.last().expect("no email was sent");
    assert_eq!(email.to, to);
    let start = "http://localhost/choose-password/";
    let after = email.text.split_once(start).expect(&email.text).1;
    let secret: String = after
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    format!("/choose-password/{secret}")
}

/// Sign up from the first page to the last. The browser is signed in afterwards.
async fn sign_up(state: &AppState, email: &str) -> Browser {
    let mut browser = Browser::new(state);
    browser
        .submit("/sign-up", "Sign up", &[("email", email)])
        .await;
    let link = emailed_link(state, email).await;
    let done = browser
        .submit(&link, "Save password", &[("password", PASSWORD)])
        .await;
    assert_eq!(done.status, StatusCode::SEE_OTHER, "{}", done.body);
    assert!(browser.is_signed_in().await);
    browser
}

#[tokio::test]
async fn the_whole_way_works_without_javascript() {
    let (state, _turn) = app().await;
    let mut browser = sign_up(&state, "whole@example.com").await;
    let account = browser.get("/account").await;
    assert!(account.body.contains("whole@example.com"));

    let out = browser.submit("/account", "Sign out", &[]).await;
    assert_eq!(out.status, StatusCode::SEE_OTHER);
    assert!(!browser.is_signed_in().await);

    let wrong = browser.sign_in("whole@example.com", "wrong password").await;
    assert!(wrong.body.contains("do not match"), "{}", wrong.body);
    assert!(!wrong.body.contains("wrong password"), "{}", wrong.body);
    assert!(!browser.is_signed_in().await);
    // Capitals in the address are the same person.
    browser.sign_in("Whole@Example.com", PASSWORD).await;
    assert!(browser.is_signed_in().await);
}

#[tokio::test]
async fn nobody_signs_in_before_the_address_is_confirmed() {
    let (state, _turn) = app().await;
    let mut browser = Browser::new(&state);
    browser
        .submit("/sign-up", "Sign up", &[("email", "early@example.com")])
        .await;
    emailed_link(&state, "early@example.com").await;
    browser.sign_in("early@example.com", PASSWORD).await;
    assert!(!browser.is_signed_in().await);
}

#[tokio::test]
async fn a_session_planted_before_sign_in_leads_nowhere() {
    let (state, _turn) = app().await;
    sign_up(&state, "fixed@example.com").await;

    // The attacker visits, and gets the victim to use the same cookies.
    let mut attacker = Browser::new(&state);
    attacker.get("/sign-in").await;
    let mut victim = attacker.clone();
    victim.sign_in("fixed@example.com", PASSWORD).await;
    assert!(victim.is_signed_in().await);
    assert!(!attacker.is_signed_in().await);

    // Nor does the form token they both had work any more.
    let page = victim.get("/account").await;
    let (action, body) = fill(&page.body, "Sign out everywhere", &[]);
    let mut mixed = victim.clone();
    for (name, value) in &attacker.cookies {
        if name.contains("csrf") {
            mixed.cookies.insert(name.clone(), value.clone());
        }
    }
    assert_ne!(mixed.cookies, victim.cookies, "the form token did not change");
    let forged = mixed.send(Method::POST, &action, Some(body)).await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN);
    assert!(victim.is_signed_in().await);
}

/// Without what differs between any two answers: tokens and what was typed.
fn comparable(page: &Page, email: &str) -> String {
    let mut body = page.body.replace(email, "EMAIL");
    for marker in ["name=\"_cf_csrf\" value=\"", "nonce=\""] {
        body = body
            .split(marker)
            .enumerate()
            .map(|(index, part)| match index {
                0 => part,
                _ => part.split_once('"').unwrap().1,
            })
            .collect();
    }
    format!("{} {} {body}", page.status, page.location)
}

#[tokio::test]
async fn no_form_tells_who_has_an_account() {
    let (state, _turn) = app().await;
    sign_up(&state, "known@example.com").await;
    let forms: [(&str, &str, &[(&str, &str)]); 3] = [
        ("/sign-up", "Sign up", &[]),
        ("/forgot-password", "Send the link", &[]),
        ("/sign-in", "Sign in", &[("password", "wrong password")]),
    ];
    for (path, button, more) in forms {
        let mut answers = Vec::new();
        for email in ["known@example.com", "other@example.com"] {
            let mut browser = Browser::new(&state);
            let mut fields = vec![("email", email)];
            fields.extend(more);
            let answer = browser.submit(path, button, &fields).await;
            // And the page after it, where a message would show.
            let next = browser.get(path).await;
            let queued = accounts::jobs(&state).run_due().await.unwrap();
            answers.push((
                comparable(&answer, email),
                comparable(&next, email),
                // The same work, so the same time.
                queued,
            ));
        }
        assert_eq!(answers[0], answers[1], "{path}");
    }
    // What happened is only in the mailboxes.
    let sent: Vec<_> = state
        .mail
        .sent()
        .into_iter()
        .map(|email| (email.to, email.subject))
        .collect();
    let to = |email: &str, subject: &str| (email.to_owned(), subject.to_owned());
    assert_eq!(
        sent[1..],
        [
            to("known@example.com", "You already have an account"),
            to("other@example.com", "Confirm your email"),
            to("known@example.com", "Choose a new password"),
        ]
    );
}

#[tokio::test]
async fn a_link_works_once() {
    let (state, _turn) = app().await;
    sign_up(&state, "once@example.com").await;
    let mut browser = Browser::new(&state);
    let mut links = Vec::new();
    for _ in 0..2 {
        browser
            .submit(
                "/forgot-password",
                "Send the link",
                &[("email", "once@example.com")],
            )
            .await;
        links.push(emailed_link(&state, "once@example.com").await);
    }
    // Opening it, as mail scanners do, does not use it up.
    let opened = browser.get(&links[0]).await;
    let (action, body) = fill(&opened.body, "Save password", &[("password", "a new password")]);
    let mut racer = browser.clone();
    let (first, second) = tokio::join!(
        browser.send(Method::POST, &action, Some(body.clone())),
        racer.send(Method::POST, &action, Some(body.clone())),
    );
    let worked = [&first, &second]
        .iter()
        .filter(|page| page.location.ends_with("/account"))
        .count();
    assert_eq!(worked, 1, "{} {}", first.body, second.body);

    // Used, and so is the other one that was sent.
    for link in &links {
        let page = Browser::new(&state).get(link).await;
        assert!(!page.body.contains("Save password"), "{}", page.body);
    }
    let mut late = Browser::new(&state);
    late.cookies = racer.cookies.clone();
    let (_, body) = fill(&opened.body, "Save password", &[("password", "a third password")]);
    late.send(Method::POST, &action, Some(body)).await;
    let refused = Browser::new(&state)
        .sign_in("once@example.com", "a third password")
        .await;
    assert!(refused.body.contains("do not match"), "{}", refused.body);
    let mut owner = Browser::new(&state);
    owner.sign_in("once@example.com", "a new password").await;
    assert!(owner.is_signed_in().await);
}

#[tokio::test]
async fn a_late_or_made_up_link_opens_nothing() {
    let (state, _turn) = app().await;
    sign_up(&state, "late@example.com").await;
    let mut browser = Browser::new(&state);
    browser
        .submit(
            "/forgot-password",
            "Send the link",
            &[("email", "late@example.com")],
        )
        .await;
    let link = emailed_link(&state, "late@example.com").await;
    let opened = browser.get(&link).await;
    let (action, body) = fill(&opened.body, "Save password", &[("password", "a late password")]);

    // The database has nothing that opens it.
    let secret = link.rsplit('/').next().unwrap();
    let stored: Vec<String> = sqlx::query_scalar("SELECT token FROM account_links")
        .fetch_all(&state.db)
        .await
        .unwrap();
    assert!(!stored.is_empty() && stored.iter().all(|token| token != secret));
    for token in &stored {
        let page = browser.get(&format!("/choose-password/{token}")).await;
        assert!(!page.body.contains("Save password"));
    }

    sqlx::query("UPDATE account_links SET expires_at = expires_at - 86400")
        .execute(&state.db)
        .await
        .unwrap();
    assert!(!browser.get(&link).await.body.contains("Save password"));
    browser.send(Method::POST, &action, Some(body)).await;
    assert!(!browser.is_signed_in().await);
    browser.sign_in("late@example.com", "a late password").await;
    assert!(!browser.is_signed_in().await);
}

#[tokio::test]
async fn the_link_never_follows_the_host_header() {
    let (state, _turn) = app().await;
    sign_up(&state, "host@example.com").await;
    let mut attacker = Browser::new(&state);
    attacker.host = "evil.example";
    attacker
        .submit(
            "/forgot-password",
            "Send the link",
            &[("email", "host@example.com")],
        )
        .await;
    emailed_link(&state, "host@example.com").await;
    let email = state.mail.sent().pop().unwrap();
    assert!(!email.html.contains("evil") && !email.text.contains("evil"));
}

#[tokio::test]
async fn nothing_behind_the_guard_answers_a_stranger() {
    let (state, _turn) = app().await;
    let mut member = sign_up(&state, "member@example.com").await;
    let page = member.get("/account").await;

    let mut stranger = Browser::new(&state);
    stranger.get("/sign-in").await;
    for path in ["/account", "/account/", "/account/nothing"] {
        let answer = stranger.get(path).await;
        assert_ne!(answer.status, StatusCode::OK, "{path}");
        assert!(!answer.body.contains("member@example.com"), "{path}");
    }
    assert_eq!(stranger.get("/account").await.location, "/sign-in");

    // The actions of the page, posted straight to their address with a good form token.
    let token = {
        let form = stranger.get("/sign-in").await.body;
        fill(&form, "Sign in", &[]).1
    };
    for button in ["Sign out", "Sign out everywhere"] {
        let (action, _) = fill(&page.body, button, &[]);
        let answer = stranger
            .send(Method::POST, &action, Some(token.clone()))
            .await;
        assert_eq!(answer.location, "/sign-in", "{button}: {}", answer.body);
    }
    assert!(member.is_signed_in().await);
}

#[tokio::test]
async fn signing_out_everywhere_reaches_copied_sessions() {
    let (state, _turn) = app().await;
    let mut owner = sign_up(&state, "every@example.com").await;
    // Someone copied the cookies, and another account is left alone.
    let mut thief = owner.clone();
    let mut other = sign_up(&state, "else@example.com").await;
    assert!(thief.is_signed_in().await);
    owner.submit("/account", "Sign out everywhere", &[]).await;
    assert!(!thief.is_signed_in().await);
    assert!(!owner.is_signed_in().await);
    assert!(other.is_signed_in().await);

    // So does a new password.
    owner.sign_in("every@example.com", PASSWORD).await;
    let mut thief = owner.clone();
    owner
        .submit(
            "/forgot-password",
            "Send the link",
            &[("email", "every@example.com")],
        )
        .await;
    let link = emailed_link(&state, "every@example.com").await;
    owner
        .submit(&link, "Save password", &[("password", "another password")])
        .await;
    assert!(owner.is_signed_in().await);
    assert!(!thief.is_signed_in().await);
}

#[tokio::test]
async fn guessing_stops_and_so_does_filling_a_mailbox() {
    let (state, _turn) = app().await;
    sign_up(&state, "guess@example.com").await;
    let mut guesser = Browser::new(&state);
    for _ in 0..10 {
        let answer = guesser.sign_in("guess@example.com", "a wrong guess").await;
        assert!(answer.body.contains("do not match"), "{}", answer.body);
    }
    // Even the right one now, or guessing would go on.
    let answer = guesser.sign_in("guess@example.com", PASSWORD).await;
    assert!(answer.body.contains("Too many attempts"), "{}", answer.body);
    assert!(!guesser.is_signed_in().await);

    for _ in 0..20 {
        guesser
            .submit(
                "/forgot-password",
                "Send the link",
                &[("email", "guess@example.com")],
            )
            .await;
    }
    let sent = accounts::jobs(&state).run_due().await.unwrap();
    assert!(sent <= 5, "{sent} emails");
}

#[tokio::test]
async fn sql_and_markup_in_a_field_stay_text() {
    let (state, _turn) = app().await;
    sign_up(&state, "text@example.com").await;
    let mut browser = Browser::new(&state);
    for email in [
        "text@example.com' OR '1'='1",
        "text@example.com'--",
        "\"><script>alert(1)</script>@example.com",
    ] {
        let answer = browser.sign_in(email, "x' OR '1'='1").await;
        assert!(answer.body.contains("role=\"alert\""), "{}", answer.body);
        assert!(!answer.body.contains("<script>alert"), "{}", answer.body);
        assert!(!browser.is_signed_in().await);
    }
}

#[tokio::test]
async fn one_visitor_cannot_have_the_app_write_to_everyone() {
    let (state, _turn) = app().await;
    let mut spammer = Browser::new(&state);
    for n in 0..40 {
        let email = format!("stranger{n}@example.com");
        spammer
            .submit("/sign-up", "Sign up", &[("email", &email)])
            .await;
    }
    let sent = accounts::jobs(&state).run_due().await.unwrap();
    assert!((1..=30).contains(&sent), "{sent} emails");
}

#[tokio::test]
async fn a_refused_password_leaves_the_link_working_and_out_of_the_session() {
    let (state, _turn) = app().await;
    let mut browser = Browser::new(&state);
    browser
        .submit("/sign-up", "Sign up", &[("email", "short@example.com")])
        .await;
    let link = emailed_link(&state, "short@example.com").await;
    // Fields named a secret are not kept with a form that failed.
    let page = browser.get(&link).await;
    assert!(
        page.body.contains("name=\"link_secret\""),
        "the link's secret is in a field that a session keeps: {}",
        page.body
    );
    let refused = browser
        .submit(&link, "Save password", &[("password", "short")])
        .await;
    let shown = browser.get(&refused.location).await;
    assert!(shown.body.contains("role=\"alert\""), "{}", shown.body);
    assert!(!browser.is_signed_in().await);
    browser
        .submit(&link, "Save password", &[("password", PASSWORD)])
        .await;
    assert!(browser.is_signed_in().await);
}
