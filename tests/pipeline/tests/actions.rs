//! Actions end to end: mounted from `app/`, posted through `<ActionForm>` the way a browser with
//! scripts off does it, guarded by the CSRF token, and rendering the form again when invalid.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use coldforge::Action;
use coldforge::Form;
use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::extract::State;
use coldforge::axum::http::{Request, StatusCode, header};
use coldforge::axum::response::IntoResponse;
use coldforge_pipeline_tests::actions::{clear, sign, wave};
use coldforge_pipeline_tests::{AppState, Entry};
use tower::ServiceExt;

struct Reply {
    status: StatusCode,
    location: Option<String>,
    /// The CSRF cookie set, if one was.
    set_cookie: Option<String>,
    /// Every `name=value` the response set.
    cookies: Vec<String>,
    body: String,
}

async fn send(state: &AppState, request: Request<Body>) -> Reply {
    let app = coldforge_pipeline_tests::router().with_state(state.clone());
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let header = |name| {
        response
            .headers()
            .get(name)
            .map(|value: &header::HeaderValue| value.to_str().unwrap().to_owned())
    };
    let location = header(header::LOCATION);
    let cookies: Vec<String> = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| value.to_str().unwrap().to_owned())
        .collect();
    let set_cookie = cookies
        .iter()
        .find(|cookie| cookie.starts_with("cf_csrf="))
        .cloned();
    let cookies = cookies
        .iter()
        .map(|cookie| cookie.split(';').next().unwrap().to_owned())
        .collect();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    Reply {
        status,
        location,
        set_cookie,
        cookies,
        body: String::from_utf8(body.to_vec()).unwrap(),
    }
}

/// A `<form>` as a browser sees it: where it goes and the hidden fields it sends.
struct HtmlForm {
    method: String,
    action: String,
    hidden: Vec<(String, String)>,
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let (_, value) = tag.split_once(&format!(r#" {name}=""#))?;
    Some(unescape(value.split_once('"')?.0))
}

/// Every `<form>` in `html`, read the way a browser would.
fn forms(html: &str) -> Vec<HtmlForm> {
    html.split("<form")
        .skip(1)
        .map(|rest| {
            let (tag, rest) = rest.split_once('>').unwrap();
            let (inner, _) = rest.split_once("</form>").unwrap();
            let hidden = inner
                .split("<input")
                .skip(1)
                .map(|input| input.split_once('>').unwrap().0)
                .filter(|input| attribute(input, "type").as_deref() == Some("hidden"))
                .map(|input| {
                    (
                        attribute(input, "name").unwrap(),
                        attribute(input, "value").unwrap(),
                    )
                })
                .collect();
            HtmlForm {
                method: attribute(tag, "method").unwrap(),
                action: attribute(tag, "action").unwrap(),
                hidden,
            }
        })
        .collect()
}

/// A browser with scripts off: it keeps the cookie it is given and fills in forms.
struct Browser {
    state: AppState,
    /// The CSRF cookie, `cf_csrf=...`.
    cookie: Option<String>,
    /// The session cookie, `cf_session=...`.
    session: Option<String>,
}

impl Browser {
    fn new(state: &AppState) -> Self {
        Self {
            state: state.clone(),
            cookie: None,
            session: None,
        }
    }

    async fn send(&mut self, mut request: Request<Body>) -> Reply {
        let jar: Vec<&str> = [&self.cookie, &self.session]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        if !jar.is_empty() && !request.headers().contains_key(header::COOKIE) {
            request
                .headers_mut()
                .insert(header::COOKIE, jar.join("; ").parse().unwrap());
        }
        let reply = send(&self.state, request).await;
        for cookie in &reply.cookies {
            if cookie.starts_with("cf_csrf=") {
                self.cookie = Some(cookie.clone());
            } else if cookie.starts_with("cf_session=") {
                self.session = (cookie != "cf_session=").then(|| cookie.clone());
            }
        }
        reply
    }

    /// A failed post sends the browser back to its page (`303`); go there, as a browser does.
    async fn follow(&mut self, reply: Reply) -> Reply {
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
        let location = reply.location.unwrap();
        assert!(!location.starts_with("/_cf/"), "{location}");
        self.get(&location).await
    }

    async fn get(&mut self, path: &str) -> Reply {
        self.send(Request::get(path).body(Body::empty()).unwrap())
            .await
    }

    /// Fill in the form on `page` that posts to `action` with `fields`, and send it.
    async fn submit(&mut self, page: &Reply, action: &str, fields: &[(&str, &str)]) -> Reply {
        let form = forms(&page.body)
            .into_iter()
            .find(|form| form.action == action)
            .unwrap_or_else(|| panic!("no form posting to {action} in {}", page.body));
        let mut pairs: Vec<(String, String)> = form.hidden;
        pairs.extend(
            fields
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
        );
        let request = Request::builder()
            .method(form.method.to_uppercase().as_str())
            .uri(&form.action)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(serde_urlencoded::to_string(&pairs).unwrap()))
            .unwrap();
        self.send(request).await
    }
}

fn post_form(path: &str, body: impl Into<String>) -> Request<Body> {
    Request::post(path)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(body.into()))
        .unwrap()
}

/// A browser that has loaded `/guestbook`, and the page it got.
async fn on_guestbook(state: &AppState) -> (Browser, Reply) {
    let mut browser = Browser::new(state);
    let page = browser.get("/guestbook").await;
    assert_eq!(page.status, StatusCode::OK);
    (browser, page)
}

/// The CSRF token a browser holds, from its cookie.
fn token(browser: &Browser) -> String {
    let cookie = browser.cookie.as_deref().unwrap();
    cookie.strip_prefix("cf_csrf=").unwrap().to_owned()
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
async fn action_form_works_without_javascript() {
    let state = AppState::new();
    let (mut browser, page) = on_guestbook(&state).await;

    let form = &forms(&page.body)[0];
    assert_eq!(form.method, "post");
    assert_eq!(form.action, sign::PATH);
    let names: Vec<_> = form.hidden.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["_cf_csrf", "_cf_page"]);
    assert_eq!(form.hidden[1].1, "/guestbook");

    // `Entry` refuses unknown fields, so this also proves the `_cf_` fields were taken out.
    let reply = browser
        .submit(&page, sign::PATH, &[("name", "Ada <b>")])
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(reply.location.as_deref(), Some("/guestbook"));
    assert_eq!(state.entries(), ["Ada <b>"]);

    let page = browser.get("/guestbook").await;
    assert!(
        page.body.contains("<li>Ada &lt;b&gt;</li>"),
        "{}",
        page.body
    );
}

#[tokio::test]
async fn the_csrf_cookie_is_set_once_and_only_for_pages_with_forms() {
    let state = AppState::new();
    let mut browser = Browser::new(&state);

    let search = browser.get("/search?q=x").await;
    assert_eq!(search.status, StatusCode::OK);
    assert!(search.set_cookie.is_none());

    let first = browser.get("/guestbook").await;
    let cookie = first
        .set_cookie
        .expect("a page with a form sets the cookie");
    assert!(cookie.contains("HttpOnly"), "{cookie}");
    assert!(cookie.contains("SameSite=Lax"), "{cookie}");
    let token = token(&browser);
    assert!(first.body.contains(&format!(r#"value="{token}""#)));

    let second = browser.get("/guestbook").await;
    assert!(second.set_cookie.is_none());
    assert!(second.body.contains(&format!(r#"value="{token}""#)));
}

#[tokio::test]
async fn posts_without_a_matching_token_are_refused() {
    let state = AppState::new();
    let (browser, page) = on_guestbook(&state).await;
    let token = token(&browser);
    let cookie = format!("cf_csrf={token}");
    let (_, other_page) = on_guestbook(&state).await;
    let other_token = forms(&other_page.body)[0].hidden[0].1.clone();
    let planted = format!("{}.{}", "ab".repeat(32), "cd".repeat(32));

    let attempts = [
        // Another site's form: no cookie, no token.
        post_form(sign::PATH, "name=Mallory"),
        // The cookie rides along, but the attacker cannot read it to fill in the field.
        Request::post(sign::PATH)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, &cookie)
            .body(Body::from("name=Mallory"))
            .unwrap(),
        // A token of the attacker's own, which is not this browser's.
        Request::post(sign::PATH)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, &cookie)
            .body(Body::from(format!("_cf_csrf={other_token}&name=Mallory")))
            .unwrap(),
        // The field without the cookie.
        post_form(sign::PATH, format!("_cf_csrf={token}&name=Mallory")),
        // Cookie and field agree, but the token was not made by this server.
        Request::post(sign::PATH)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, format!("cf_csrf={planted}"))
            .body(Body::from(format!("_cf_csrf={planted}&name=Mallory")))
            .unwrap(),
        // A valid token, but the browser says the post came from another site.
        Request::post(sign::PATH)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, &cookie)
            .header("sec-fetch-site", "cross-site")
            .body(Body::from(format!("_cf_csrf={token}&name=Mallory")))
            .unwrap(),
        // A body-less post with no header token.
        Request::post(clear::PATH)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap(),
    ];
    state.edit_guestbook(|entries| entries.push("Ada".to_owned()));
    for (i, attempt) in attempts.into_iter().enumerate() {
        let reply = send(&state, attempt).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "attempt {i}");
    }
    assert_eq!(state.entries(), ["Ada"]);

    // The real form from the same page still goes through.
    let mut browser = browser;
    let reply = browser.submit(&page, sign::PATH, &[("name", "Lin")]).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(state.entries(), ["Ada", "Lin"]);
}

/// Two tabs opened at once on a first visit each get a token; the second cookie wins. The first
/// tab's post runs nothing, and comes back as its page with what was typed and the token that
/// works now.
#[tokio::test]
async fn a_post_from_a_tab_whose_token_lost_comes_back_ready_to_send_again() {
    let state = AppState::new();
    let (_, first_tab) = on_guestbook(&state).await;
    let stale = forms(&first_tab.body)[0].hidden[0].1.clone();
    let (browser, _) = on_guestbook(&state).await;
    let current = token(&browser);
    assert_ne!(stale, current);

    let post = |token: &str, fetch_site: Option<&str>| {
        let mut request = Request::post(sign::PATH)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, format!("cf_csrf={current}"));
        if let Some(site) = fetch_site {
            request = request.header("sec-fetch-site", site);
        }
        request
            .body(Body::from(format!(
                "_cf_csrf={token}&_cf_page=%2Fguestbook&name=Lin"
            )))
            .unwrap()
    };
    let reply = send(&state, post(&stale, Some("same-origin"))).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(reply.location.as_deref(), Some("/guestbook"));
    let session = reply
        .cookies
        .iter()
        .find(|cookie| cookie.starts_with("cf_session="))
        .unwrap();
    let reply = send(
        &state,
        Request::get("/guestbook")
            .header(header::COOKIE, format!("cf_csrf={current}; {session}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        reply.body
    );
    assert!(state.entries().is_empty(), "the action ran");
    assert!(reply.body.contains(r#"value="Lin""#), "{}", reply.body);
    let form = &forms(&reply.body)[0];
    assert_eq!(
        form.hidden[0].1, current,
        "the form carries the browser's token"
    );

    // Without the browser saying it is this origin, it stays a plain refusal.
    for site in [None, Some("cross-site"), Some("none")] {
        let reply = send(&state, post(&stale, site)).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{site:?}");
    }
    // A token this server did not make is refused too.
    let planted = format!("{}.{}", "ab".repeat(32), "cd".repeat(32));
    let reply = send(&state, post(&planted, Some("same-origin"))).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);

    let reply = send(&state, post(&current, Some("same-origin"))).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(state.entries(), ["Lin"]);
}

#[tokio::test]
async fn invalid_input_renders_the_page_again_with_errors_and_old_input() {
    let state = AppState::new();
    let (mut browser, page) = on_guestbook(&state).await;
    let long = format!("<{}>", "x".repeat(45));

    let reply = browser.submit(&page, sign::PATH, &[("name", &long)]).await;
    let reply = browser.follow(reply).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(state.entries().is_empty());
    // The whole page, layout included, with the error and the old value (escaped).
    assert!(reply.body.starts_with("<body>"), "{}", reply.body);
    assert!(
        reply
            .body
            .contains(r#"<p class="error">Use at most 40 characters</p>"#),
        "{}",
        reply.body
    );
    let old = format!(r#"value="&lt;{}&gt;""#, "x".repeat(45));
    assert!(reply.body.contains(&old), "{}", reply.body);

    // The form on the page shown again still works, and remembers the page it belongs to.
    let again = &forms(&reply.body)[0];
    assert_eq!(again.hidden[1].1, "/guestbook");
    let reply = browser.submit(&reply, sign::PATH, &[("name", "Ada")]).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(state.entries(), ["Ada"]);

    // A message about the whole form, and the other form on the page shows nothing.
    let page = browser.get("/guestbook").await;
    let reply = browser.submit(&page, sign::PATH, &[("name", "Ada")]).await;
    let reply = browser.follow(reply).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        reply
            .body
            .contains(r#"<p class="message">That name is already in the guestbook</p>"#),
        "{}",
        reply.body
    );
    assert!(!reply.body.contains(r#"class="error""#), "{}", reply.body);
}

#[tokio::test]
async fn a_form_that_does_not_fit_its_type_renders_the_page_again() {
    let state = AppState::new();
    let (mut browser, page) = on_guestbook(&state).await;

    // A field `Entry` does not know (it denies unknown fields): a message about the whole form.
    let reply = browser
        .submit(&page, sign::PATH, &[("nickname", "Ada")])
        .await;
    let reply = browser.follow(reply).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        reply
            .body
            .contains(r#"<p class="message">The form sent a field"#),
        "{}",
        reply.body
    );

    // No `name` field at all: `Form<Entry>` cannot be built, so the action never runs.
    let reply = browser.submit(&reply, sign::PATH, &[]).await;
    let reply = browser.follow(reply).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.starts_with("<body>"), "{}", reply.body);
    assert!(
        reply
            .body
            .contains(r#"<p class="error">Fill in this field.</p>"#),
        "{}",
        reply.body
    );
    assert!(state.entries().is_empty());

    // The form shown again still works.
    let reply = browser.submit(&reply, sign::PATH, &[("name", "Ada")]).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(state.entries(), ["Ada"]);
}

#[tokio::test]
async fn invalid_without_a_page_answers_422_text() {
    let state = AppState::new();
    let (browser, _) = on_guestbook(&state).await;
    let token = token(&browser);
    let request = Request::post(sign::PATH)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::COOKIE, browser.cookie.as_deref().unwrap())
        .header("x-cf-csrf", &token)
        .body(Body::from("name=+"))
        .unwrap();
    let reply = send(&state, request).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(reply.body, "name: Write your name");
}

#[tokio::test]
async fn redirect_back_returns_to_the_forms_page() {
    let state = AppState::new();
    let mut browser = Browser::new(&state);
    let page = browser.get("/guestbook?sort=new&x=%3C").await;
    let reply = browser.submit(&page, wave::PATH, &[]).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(reply.location.as_deref(), Some("/guestbook?sort=new&x=%3C"));
    assert_eq!(state.waves(), 1);

    // A page that would leave the site is ignored: back falls back to `/`.
    let token = token(&browser);
    let request = Request::post(wave::PATH)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::COOKIE, browser.cookie.as_deref().unwrap())
        .body(Body::from(format!(
            "_cf_csrf={token}&_cf_page=%2F%2Fevil.example%2F"
        )))
        .unwrap();
    let reply = send(&state, request).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(reply.location.as_deref(), Some("/"));
    assert_eq!(state.waves(), 2);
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
    let (browser, _) = on_guestbook(&state).await;
    let token = token(&browser);
    let cookie = browser.cookie.clone().unwrap();

    let missing_field = Request::post(sign::PATH)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::COOKIE, &cookie)
        .body(Body::from(format!("_cf_csrf={token}&nickname=Ada")))
        .unwrap();
    assert_eq!(
        send(&state, missing_field).await.status,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    let not_a_form = Request::post(sign::PATH)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::COOKIE, &cookie)
        .header("x-cf-csrf", &token)
        .body(Body::from(r#"{"name":"Ada"}"#))
        .unwrap();
    assert_eq!(
        send(&state, not_a_form).await.status,
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    assert!(state.entries().is_empty());
}

#[tokio::test]
async fn actions_without_a_body_take_the_token_in_a_header() {
    let state = AppState::new();
    let (browser, _) = on_guestbook(&state).await;
    state.edit_guestbook(|entries| entries.push("Ada".to_owned()));
    let request = Request::post(clear::PATH)
        .header(header::COOKIE, browser.cookie.as_deref().unwrap())
        .header("x-cf-csrf", token(&browser))
        .body(Body::empty())
        .unwrap();
    let reply = send(&state, request).await;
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

/// A `multipart/form-data` body as a browser sends it: `(name, file name, value)`.
fn multipart(fields: &[(&str, Option<&str>, &str)]) -> String {
    let mut body = String::new();
    for (name, file, value) in fields {
        body.push_str("--BoUnDaRy\r\n");
        match file {
            Some(file) => body.push_str(&format!(
                "Content-Disposition: form-data; name=\"{name}\"; filename=\"{file}\"\r\n\
                 Content-Type: application/octet-stream\r\n\r\n"
            )),
            None => body.push_str(&format!(
                "Content-Disposition: form-data; name=\"{name}\"\r\n\r\n"
            )),
        }
        body.push_str(value);
        body.push_str("\r\n");
    }
    body.push_str("--BoUnDaRy--\r\n");
    body
}

impl Browser {
    /// Send the upload form on `page` with a caption and a file, as multipart.
    async fn upload(&mut self, page: &Reply, caption: &str, file: Option<(&str, &str)>) -> Reply {
        let form = &forms(&page.body)[0];
        let mut fields: Vec<(&str, Option<&str>, &str)> = form
            .hidden
            .iter()
            .map(|(name, value)| (name.as_str(), None, value.as_str()))
            .collect();
        fields.push(("caption", None, caption));
        if let Some((name, contents)) = file {
            fields.push(("photo", Some(name), contents));
        }
        let request = Request::post(&form.action)
            .header(
                header::CONTENT_TYPE,
                "multipart/form-data; boundary=BoUnDaRy",
            )
            .body(Body::from(multipart(&fields)))
            .unwrap();
        self.send(request).await
    }
}

#[tokio::test]
async fn upload_forms_post_multipart_with_the_token_in_the_body() {
    let state = AppState::new();
    let mut browser = Browser::new(&state);
    let page = browser.get("/uploads").await;
    assert!(
        page.body.contains(r#"enctype="multipart/form-data""#),
        "{}",
        page.body
    );

    // The token travels as a multipart field, and the action sees only its own fields.
    let reply = browser
        .upload(&page, "A cat", Some(("cat.txt", "meow")))
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(reply.location.as_deref(), Some("/uploads"));
    assert_eq!(
        state.uploads(),
        [("A cat".to_owned(), "cat.txt".to_owned(), 4)]
    );

    // Invalid: the page again, with the error and the caption that was typed.
    let page = browser.get("/uploads").await;
    let reply = browser.upload(&page, "   ", None).await;
    let reply = browser.follow(reply).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.starts_with("<body>"), "{}", reply.body);
    assert!(
        reply
            .body
            .contains(r#"<p class="error">Write a caption</p>"#),
        "{}",
        reply.body
    );
    assert!(
        reply.body.contains(r#"<input name="caption" value="   ">"#),
        "{}",
        reply.body
    );

    // Without the cookie the same upload is refused.
    browser.cookie = None;
    let reply = browser
        .upload(&page, "Mallory", Some(("evil.txt", "x")))
        .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(state.uploads().len(), 1);
}
