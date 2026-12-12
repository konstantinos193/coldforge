//! Every class of Next.js security advisory (84 of them, 2017 to 12/2026), tried against
//! Coldforge in process. Each test names the advisories it stands for. The wire-level ones
//! (request smuggling, traversal on Windows, slow clients) are in `wire.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use std::time::Duration;

use coldforge::Action;
use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::http::{HeaderMap, Method, Request, StatusCode, header};
use coldforge_security_tests::actions::{go, note};
use coldforge_security_tests::{ADMIN_KEY, ADMIN_SECRET, AppState};
use tower::ServiceExt;

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Reply {
    fn header(&self, name: impl header::AsHeaderName) -> Option<&str> {
        self.headers.get(name).map(|value| value.to_str().unwrap())
    }

    fn cookie(&self) -> String {
        self.header(header::SET_COOKIE)
            .expect("a cookie")
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    }
}

async fn send(request: Request<Body>) -> Reply {
    let response = coldforge_security_tests::router()
        .with_state(AppState)
        .oneshot(request)
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = to_bytes(response.into_body(), 16 << 20).await.unwrap();
    Reply {
        status,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    }
}

async fn get(path: &str) -> Reply {
    send(Request::get(path).body(Body::empty()).unwrap()).await
}

/// A visitor's own, legitimate CSRF token and cookie, as `/form` hands them out.
async fn token() -> (String, String) {
    let page = get("/form").await;
    let (_, rest) = page.body.split_once(r#"name="_cf_csrf" value=""#).unwrap();
    (rest.split_once('"').unwrap().0.to_owned(), page.cookie())
}

/// Post `fields` to an action as a browser on this site would, plus `extra` headers.
async fn post(path: &str, cookie: &str, fields: &[(&str, &str)], extra: &[(&str, &str)]) -> Reply {
    let mut request = Request::post(path)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::COOKIE, cookie);
    for (name, value) in extra {
        request = request.header(*name, *value);
    }
    send(
        request
            .body(Body::from(serde_urlencoded::to_string(fields).unwrap()))
            .unwrap(),
    )
    .await
}

/// Where a browser goes for `location`: it drops tabs and line breaks, and treats `\` as `/`.
fn leaves_the_site(location: &str) -> bool {
    let seen: String = location
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .map(|c| if c == '\\' { '/' } else { c })
        .collect();
    !seen.starts_with('/') || seen.starts_with("//") || seen.contains("://")
}

// --- Middleware / proxy bypass ----------------------------------------------------------------
// CVE-2025-29927 (critical), CVE-2026-44573, -44574, -44575, -45109, -64642, CVE-2024-51479.

#[tokio::test]
async fn the_fixture_middleware_guards_admin() {
    assert_eq!(get("/admin").await.status, StatusCode::UNAUTHORIZED);
    let allowed = send(
        Request::get("/admin")
            .header(header::AUTHORIZATION, ADMIN_KEY)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(allowed.status, StatusCode::OK);
    assert!(allowed.body.contains(ADMIN_SECRET));
}

#[tokio::test]
async fn no_internal_header_skips_middleware() {
    // CVE-2025-29927: `x-middleware-subrequest` made Next.js skip middleware. Coldforge has no
    // such header, and none of Next's internal ones (or look-alikes) may do anything.
    for (name, value) in [
        (
            "x-middleware-subrequest",
            "middleware:middleware:middleware:middleware:middleware",
        ),
        ("x-middleware-subrequest", "src/middleware"),
        ("x-middleware-prefetch", "1"),
        ("x-middleware-invoke", "1"),
        ("x-invoke-path", "/"),
        ("x-matched-path", "/"),
        ("x-nextjs-data", "1"),
        ("next-router-prefetch", "1"),
        ("next-router-segment-prefetch", "/_tree"),
        ("rsc", "1"),
        ("x-cf-call", "1"),
        ("x-cf-internal", "1"),
        ("x-original-url", "/"),
        ("x-rewrite-url", "/"),
        ("x-forwarded-prefix", "/"),
        ("x-http-method-override", "GET"),
        ("x-forwarded-host", "localhost"),
    ] {
        let reply = send(
            Request::get("/admin")
                .header(name, value)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{name}: {value}");
        assert!(!reply.body.contains(ADMIN_SECRET), "{name}");
    }
}

#[tokio::test]
async fn no_spelling_of_the_path_reaches_the_page_around_middleware() {
    // CVE-2026-44573/-44574/-44575/-64642: i18n prefixes, segment prefetch routes, route params
    // and locales let a request reach a page under another spelling than middleware checked.
    for path in [
        "/admin/",
        "/admin?x=1",
        "/ADMIN",
        "/Admin",
        "/%61dmin",
        "/%61%64%6d%69%6e",
        "/admin%2f",
        "/admin%2F",
        "//admin",
        "///admin",
        "/./admin",
        "/x/../admin",
        "/x/..%2fadmin",
        "/%2e/admin",
        "/admin;x",
        "/admin.json",
        "/admin.txt",
        "/admin/.",
        "/admin/index",
        "/admin%00",
        "/admin%20",
        "/admin%09",
        "/%2fadmin",
        "/%5cadmin",
        "/en/admin",
        "/_cf/../admin",
        "/admin?_rsc=1",
        "/admin/_tree",
    ] {
        for method in [Method::GET, Method::HEAD, Method::OPTIONS, Method::POST] {
            let reply = send(
                Request::builder()
                    .method(method.clone())
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
            assert!(
                !reply.body.contains(ADMIN_SECRET),
                "{method} {path} answered {} with the protected page",
                reply.status
            );
        }
    }
}

#[tokio::test]
async fn a_failed_action_does_not_render_a_page_middleware_protects() {
    // The `Invalid` re-render: an action that refuses its input renders the form's page again
    // in the same request. The page comes from the posted `_cf_page`, which the client chooses.
    // It must go through `app/middleware.rs` like any other request for that page.
    let (token, cookie) = token().await;
    for page in ["/admin", "/admin/", "/admin?x=1"] {
        let reply = post(
            note::PATH,
            &cookie,
            &[("_cf_csrf", &token), ("_cf_page", page), ("text", "")],
            &[],
        )
        .await;
        assert!(
            !reply.body.contains(ADMIN_SECRET),
            "posting an invalid form with _cf_page={page} rendered the protected page ({}):\n{}",
            reply.status,
            reply.body
        );
    }
}

// --- Open redirects -----------------------------------------------------------------------------
// CVE-2020-15242, CVE-2021-37699, CVE-2025-57822 (redirect handling), CVE-2026-44572.

#[tokio::test]
async fn redirect_back_never_leaves_the_site() {
    let (token, cookie) = token().await;
    for page in [
        "//evil.example/",
        "/\\evil.example/",
        "\\\\evil.example/",
        "/\t/evil.example/",
        "/\n/evil.example/",
        "/\r/evil.example/",
        "/%2F/evil.example/",
        "/%5Cevil.example/",
        "/%09/evil.example/",
        "https://evil.example/",
        "https:evil.example",
        "//evil.example%2F@site/",
        "/ /evil.example/",
        "/\u{3000}/evil.example/",
        "/\u{ff0f}evil.example/",
        "javascript:alert(1)",
        "/a\r\nSet-Cookie: pwned=1",
        "",
    ] {
        let reply = post(
            note::PATH,
            &cookie,
            &[("_cf_csrf", &token), ("_cf_page", page), ("text", "hi")],
            &[],
        )
        .await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{page:?}");
        let location = reply.header(header::LOCATION).unwrap();
        assert!(
            !leaves_the_site(location),
            "{page:?} redirected to {location:?}"
        );
        assert!(
            reply
                .header("set-cookie")
                .is_none_or(|c| !c.contains("pwned"))
        );
    }
}

#[tokio::test]
async fn a_typed_route_redirect_never_leaves_the_site() {
    // `Redirect::to(Route::...)` promises that a redirect cannot leave the site. With a dynamic
    // first segment, an empty value makes `//second-segment`, which browsers read as a host.
    let (token, cookie) = token().await;
    for (owner, repo) in [
        ("", "evil.example"),
        ("", ""),
        (".", "evil.example"),
        ("..", "evil.example"),
        ("/", "evil.example"),
        ("\\", "evil.example"),
        ("a", "b"),
    ] {
        let reply = post(
            go::PATH,
            &cookie,
            &[("_cf_csrf", &token), ("owner", owner), ("repo", repo)],
            &[],
        )
        .await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{owner:?} {repo:?}");
        let location = reply.header(header::LOCATION).unwrap();
        assert!(
            !leaves_the_site(location),
            "Route::OwnerRepo {{ owner: {owner:?}, repo: {repo:?} }} redirected to {location:?}"
        );
    }
}

// --- CSRF on server actions -------------------------------------------------------------------
// CVE-2026-27978 (null origin bypasses Server Actions CSRF), CVE-2026-27977 (dev HMR).

#[tokio::test]
async fn an_action_needs_this_sites_token_whatever_the_origin_says() {
    let (token, cookie) = token().await;
    let forged = [
        // A null origin (sandboxed iframe, data: URL) with no token.
        (
            vec![("_cf_page", "/form"), ("text", "x")],
            cookie.clone(),
            vec![("origin", "null")],
        ),
        // A same-origin `Origin` claim with no token.
        (
            vec![("_cf_page", "/form"), ("text", "x")],
            cookie.clone(),
            vec![("origin", "http://localhost")],
        ),
        // The right token, but the browser says the post came from another site.
        (
            vec![("_cf_csrf", token.as_str()), ("text", "x")],
            cookie.clone(),
            vec![("origin", "null"), ("sec-fetch-site", "cross-site")],
        ),
        // A token the server never signed, in both places.
        (
            vec![("_cf_csrf", "00.00"), ("text", "x")],
            "cf_csrf=00.00".to_owned(),
            vec![("origin", "null")],
        ),
        // The token with no cookie.
        (
            vec![("_cf_csrf", token.as_str()), ("text", "x")],
            String::new(),
            vec![],
        ),
    ];
    for (fields, cookie, headers) in forged {
        let reply = post(note::PATH, &cookie, &fields, &headers).await;
        assert_eq!(
            reply.status,
            StatusCode::FORBIDDEN,
            "{fields:?} {headers:?}"
        );
    }
}

#[tokio::test]
async fn a_sibling_subdomain_cannot_post_with_a_token_it_planted() {
    // Cookie tossing: a page on another subdomain of the same site (`evil.example.com` next to
    // `app.example.com`) fetches a token for itself, which the server signs like any other,
    // sets it in the victim's browser with `Domain=example.com`, and posts it in the form. The
    // signature only proves this server minted the token, not that it minted it for this
    // browser. The browser marks the post `Sec-Fetch-Site: same-site`.
    let (attacker_token, attacker_cookie) = token().await;
    let reply = post(
        note::PATH,
        &attacker_cookie,
        &[
            ("_cf_csrf", &attacker_token),
            ("_cf_page", "/form"),
            ("text", "x"),
        ],
        &[
            ("sec-fetch-site", "same-site"),
            ("origin", "https://evil.example.com"),
        ],
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::FORBIDDEN,
        "a same-site post with a tossed cookie ran the action (Location: {:?})",
        reply.header(header::LOCATION)
    );
}

// --- SSRF -------------------------------------------------------------------------------------
// CVE-2024-34351 (Server Actions follow the Host header), CVE-2026-64649, CVE-2026-64645,
// CVE-2026-44578 (WebSocket upgrades), CVE-2025-57822.

#[tokio::test]
async fn no_request_header_makes_the_server_connect_anywhere() {
    // A listener stands in for an internal service. Point every host-ish header at it, post an
    // action that redirects, ask for a WebSocket upgrade, and check nothing ever connects.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = listener.local_addr().unwrap().to_string();
    let (token, cookie) = token().await;
    let hosty = [
        ("host", target.as_str()),
        ("x-forwarded-host", target.as_str()),
        ("forwarded", &format!("host={target}")),
        ("origin", &format!("http://{target}")),
        ("referer", &format!("http://{target}/form")),
    ];
    let hosty: Vec<(&str, &str)> = hosty.iter().map(|(n, v)| (*n, *v)).collect();
    let reply = post(
        note::PATH,
        &cookie,
        &[("_cf_csrf", &token), ("_cf_page", "/form"), ("text", "x")],
        &hosty,
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    let location = reply.header(header::LOCATION).unwrap();
    assert_eq!(
        location, "/form",
        "the redirect took a host from the request"
    );
    let mut upgrade = Request::get("/")
        .header("upgrade", "websocket")
        .header("connection", "upgrade");
    for (name, value) in &hosty {
        upgrade = upgrade.header(*name, *value);
    }
    let reply = send(upgrade.body(Body::empty()).unwrap()).await;
    assert_ne!(reply.status, StatusCode::SWITCHING_PROTOCOLS);
    let reply = get(&format!("/_next/image?url=http://{target}/&w=64&q=75")).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    let accepted = tokio::time::timeout(Duration::from_millis(500), listener.accept()).await;
    assert!(accepted.is_err(), "the server connected to {target}");
}

// --- XSS and content injection ----------------------------------------------------------------
// CVE-2018-18282 (404/_error page), CVE-2021-39178, CVE-2022-23646, CVE-2025-55173 (image
// optimizer), CVE-2026-44580 (beforeInteractive scripts), CVE-2026-44581 (CSP nonces).

const PAYLOADS: &[&str] = &[
    "<script>alert(1)</script>",
    "\"><img src=x onerror=alert(1)>",
    "'><svg onload=alert(1)>",
    "</script><script>alert(1)</script>",
    "</style><script>alert(1)</script>",
    "<!--<script>",
    "\u{2028}alert(1)//",
    "<SCRIPT>alert(1)</SCRIPT>",
    "<scr\0ipt>alert(1)</scr\0ipt>",
];

fn has_live_markup(html: &str) -> Option<&'static str> {
    let lower = html.to_ascii_lowercase();
    // The page's own markup has one <script> and one <style>, both empty of tags.
    [
        "<img",
        "<svg",
        "<script>alert",
        "</script><script",
        "</style><script",
        "<!--<script",
    ]
    .into_iter()
    .find(|needle| lower.contains(needle))
}

#[tokio::test]
async fn echoed_input_stays_text_in_every_context() {
    // Every `<` and `"` in the page must be the page's own: the payload adds none.
    let markup = |body: &str| (body.matches('<').count(), body.matches('"').count());
    let baseline = markup(&get("/echo?q=harmless").await.body);
    for payload in PAYLOADS {
        let query = serde_urlencoded::to_string([("q", payload)]).unwrap();
        let reply = get(&format!("/echo?{query}")).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(markup(&reply.body), baseline, "{payload:?}: {}", reply.body);
        assert!(
            has_live_markup(&reply.body).is_none(),
            "{payload:?}: {}",
            reply.body
        );
    }
}

#[tokio::test]
async fn text_put_inside_a_script_element_runs_as_code() {
    // CVE-2026-44580's lesson: escaping keeps input from closing the element, but inside
    // `<script>` the text is code. The CSP stops it unless the app gives the script a nonce.
    let reply = get("/echo?q=alert(document.domain)").await;
    assert!(
        !reply
            .body
            .contains("<script>alert(document.domain)</script>"),
        "`<script>{{q}}</script>` compiles and puts the visitor's text in a script: {}",
        reply.body
    );
}

#[tokio::test]
async fn a_javascript_url_never_reaches_an_href() {
    // React 19 blocks `javascript:` URLs in `href`. The CSP (no 'unsafe-inline') stops them
    // running in modern browsers, so this is the second line, not the first.
    for url in [
        "javascript:alert(1)",
        "JaVaScRiPt:alert(1)",
        " javascript:alert(1)",
        "java\tscript:alert(1)",
        "data:text/html,<script>alert(1)</script>",
    ] {
        let query = serde_urlencoded::to_string([("q", url)]).unwrap();
        let reply = get(&format!("/echo?{query}")).await;
        let (_, rest) = reply.body.split_once("<a href=\"").unwrap();
        let href = rest.split_once('"').unwrap().0;
        let seen: String = href
            .replace("&#9;", "")
            .chars()
            .filter(|c| !c.is_ascii_whitespace() && !c.is_ascii_control())
            .collect::<String>()
            .to_ascii_lowercase();
        assert!(
            !seen.starts_with("javascript:") && !seen.starts_with("data:"),
            "{url:?} became href={href:?}"
        );
    }
}

#[tokio::test]
async fn not_found_and_error_pages_do_not_reflect_the_request() {
    for path in [
        "/%3Cscript%3Ealert(1)%3C/script%3E",
        "/%22%3E%3Cimg%20src=x%20onerror=alert(1)%3E",
        "/_error?statusCode=%3Cscript%3E",
        "/404?x=%3Cscript%3Ealert(1)%3C/script%3E",
    ] {
        let reply = get(path).await;
        assert!(reply.status.is_client_error(), "{path}: {}", reply.status);
        assert!(
            has_live_markup(&reply.body).is_none(),
            "{path}: {}",
            reply.body
        );
        assert!(
            !reply.body.contains("alert"),
            "{path} echoed: {}",
            reply.body
        );
    }
}

#[tokio::test]
async fn the_csp_nonce_is_fresh_and_the_request_cannot_choose_it() {
    let nonce = |reply: &Reply| {
        let csp = reply
            .header(header::CONTENT_SECURITY_POLICY)
            .unwrap()
            .to_owned();
        let (_, rest) = csp.split_once("'nonce-").unwrap();
        rest.split_once('\'').unwrap().0.to_owned()
    };
    let request = || {
        Request::get("/echo?q=x")
            .header("x-nonce", "attacker")
            .header("x-csp-nonce", "attacker")
            .header(
                header::CONTENT_SECURITY_POLICY,
                "script-src * 'unsafe-inline'",
            )
            .header(header::COOKIE, "nonce=attacker")
            .body(Body::empty())
            .unwrap()
    };
    let (first, second) = (send(request()).await, send(request()).await);
    let csp = first.header(header::CONTENT_SECURITY_POLICY).unwrap();
    let script_src = csp
        .split(';')
        .find(|d| d.trim().starts_with("script-src "))
        .unwrap();
    assert!(
        !script_src.contains("unsafe-inline") && !script_src.contains('*'),
        "{csp}"
    );
    assert!(!csp.contains("attacker"));
    assert_ne!(nonce(&first), nonce(&second));
    assert!(nonce(&first).len() >= 22, "a nonce of 128 bits");
}

#[tokio::test]
async fn svg_files_cannot_run_script_on_the_sites_origin() {
    // CVE-2022-23646: the image optimizer served SVGs that ran script when opened directly.
    // Next now sends `Content-Security-Policy: script-src 'none'; sandbox` with them.
    let reply = get("/pic.svg").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(
        reply.header(header::X_CONTENT_TYPE_OPTIONS),
        Some("nosniff")
    );
    let csp = reply
        .header(header::CONTENT_SECURITY_POLICY)
        .unwrap_or_default();
    assert!(
        csp.contains("sandbox") || csp.contains("script-src 'none'"),
        "an SVG from public/ is served with CSP {csp:?} and type {:?}",
        reply.header(header::CONTENT_TYPE)
    );
}

// --- Cache poisoning and cross-user leaks -----------------------------------------------------
// CVE-2023-46298, CVE-2024-46982, CVE-2025-32421, CVE-2025-49826, CVE-2025-49005 (Vary),
// CVE-2026-44576, -44582, -64647, -64648, -94543, -94484, -119346, -119349.

#[tokio::test]
async fn whatever_sets_a_cookie_or_reads_the_session_is_never_stored_by_a_shared_cache() {
    for path in ["/form", "/_cf/csrf", "/me"] {
        let reply = get(path).await;
        let cache = reply.header(header::CACHE_CONTROL).unwrap_or_default();
        assert!(
            cache.contains("no-store") || cache.contains("private"),
            "{path}: Cache-Control {cache:?}, Set-Cookie {:?}",
            reply.header(header::SET_COOKIE)
        );
    }
}

#[tokio::test]
async fn errors_are_never_cached() {
    // CVE-2023-46298: a CDN cached an empty error reply and served it to everyone.
    let reply = get("/boom").await;
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(reply.header(header::CACHE_CONTROL), Some("no-store"));
}

#[tokio::test]
async fn request_headers_do_not_change_a_cacheable_page() {
    // CVE-2024-46982, CVE-2025-49826, CVE-2026-44576: a header (RSC, prefetch, x-now-route-matches)
    // turned a cacheable URL into another kind of response, which a cache stored for everyone.
    let plain = get("/").await;
    assert_eq!(plain.status, StatusCode::OK);
    let strip = |body: &str| {
        // Only the per-request nonce may differ.
        body.split("nonce").next().unwrap_or_default().to_owned()
    };
    for (name, value) in [
        ("rsc", "1"),
        ("next-router-prefetch", "1"),
        ("next-router-state-tree", "%5B%5D"),
        ("x-now-route-matches", "1"),
        ("x-cf-call", "1"),
        ("accept", "application/json"),
        ("accept", "text/x-component"),
        ("x-http-method-override", "POST"),
        ("x-forwarded-host", "evil.example"),
        ("host", "evil.example"),
        ("purpose", "prefetch"),
    ] {
        let reply = send(
            Request::get("/")
                .header(name, value)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(reply.status, plain.status, "{name}");
        assert_eq!(strip(&reply.body), strip(&plain.body), "{name}: {value}");
        assert_eq!(
            reply.header(header::CONTENT_TYPE),
            plain.header(header::CONTENT_TYPE)
        );
        assert!(!reply.body.contains("evil.example"));
    }
}

#[tokio::test]
async fn compressed_answers_vary_on_accept_encoding() {
    for path in ["/hello.txt", "/"] {
        let reply = send(
            Request::get(path)
                .header(header::ACCEPT_ENCODING, "gzip")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        if reply.header(header::CONTENT_ENCODING).is_some() || path == "/hello.txt" {
            let vary = reply
                .header(header::VARY)
                .unwrap_or_default()
                .to_ascii_lowercase();
            assert!(vary.contains("accept-encoding"), "{path}: Vary {vary:?}");
        }
    }
}

#[tokio::test]
async fn no_response_header_repeats_a_request_cookie() {
    // CVE-2026-119346: an internal response header carried the request's HttpOnly cookies.
    let reply = send(
        Request::get("/form")
            .header(
                header::COOKIE,
                "sid=SECRET-SESSION-VALUE; cf_session=SECRET-SESSION-VALUE",
            )
            .header(header::AUTHORIZATION, "Bearer SECRET-SESSION-VALUE")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    for (name, value) in &reply.headers {
        assert!(
            !value
                .to_str()
                .unwrap_or_default()
                .contains("SECRET-SESSION-VALUE"),
            "{name} repeats a request secret"
        );
    }
    assert!(!reply.body.contains("SECRET-SESSION-VALUE"));
    for internal in [
        "x-middleware-rewrite",
        "x-middleware-next",
        "x-powered-by",
        "server",
        "x-cf-internal",
    ] {
        assert!(reply.headers.get(internal).is_none(), "{internal}");
    }
}

// --- Information disclosure -------------------------------------------------------------------
// GHSA-w37m-7fhw-fmv9 (Server Actions source code), CVE-2026-64643 (Server Function endpoints),
// CVE-2026-94485, CVE-2025-48068 and CVE-2026-94486 (dev server).

#[tokio::test]
async fn source_secrets_and_dotfiles_are_never_served() {
    for path in [
        "/.env",
        "/.hidden",
        "/public/.env",
        "/%2eenv",
        "/.env%00",
        "/.git/config",
        "/Cargo.toml",
        "/build.rs",
        "/src/lib.rs",
        "/app/admin/page.rs",
        "/app/form/actions.rs",
        "/public/hello.txt",
        "/../Cargo.toml",
        "/%2e%2e/Cargo.toml",
        "/..%2fCargo.toml",
        "/..%5cCargo.toml",
        "/hello.txt/..%2f..%2fCargo.toml",
        "/coldforge.toml",
        "/target/debug/build",
        "/_next/static/chunks/app/page.js",
        "/__nextjs_original-stack-frame?file=../../Cargo.toml",
        "/_next/webpack-hmr",
        "/_next/mcp",
        "/_cf/dev",
        "/_cf/routes",
        "/_cf/actions",
    ] {
        let reply = get(path).await;
        assert!(reply.status.is_client_error(), "{path}: {}", reply.status);
        for leak in [
            "DB_PASSWORD",
            "HIDDEN_DOTFILE_CONTENT",
            "[package]",
            "fn main",
            "coldforge::",
            "#[page]",
            "#[action]",
        ] {
            assert!(!reply.body.contains(leak), "{path} leaked {leak}");
        }
    }
}

#[tokio::test]
async fn an_action_endpoint_shows_nothing_but_its_answer() {
    for method in [
        Method::GET,
        Method::HEAD,
        Method::OPTIONS,
        Method::PUT,
        Method::DELETE,
    ] {
        let reply = send(
            Request::builder()
                .method(method.clone())
                .uri(note::PATH)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert!(reply.status.is_client_error(), "{method}: {}", reply.status);
        assert!(!reply.body.contains("Write something") && !reply.body.contains("Invalid::"));
    }
    // A post without a token learns nothing about the action either.
    let reply = post(note::PATH, "", &[("text", "")], &[]).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(!reply.body.contains("Write something"));
}

#[tokio::test]
async fn an_internal_error_hides_its_cause() {
    let reply = get("/boom").await;
    assert_eq!(reply.body, "Internal Server Error");
    assert!(!reply.body.contains("hunter2"));
}

// --- Denial of service ------------------------------------------------------------------------
// CVE-2021-43803, CVE-2022-21721, CVE-2022-36046, CVE-2024-39693, CVE-2024-56332,
// GHSA-mwv6/5j59/h25m/q4gf/8h8q (Server Components), CVE-2026-64641, -64646, -94482.

#[tokio::test]
async fn oversized_action_bodies_are_cut_off() {
    let (token, cookie) = token().await;
    let huge = "a".repeat(3 * 1024 * 1024);
    let reply = post(
        note::PATH,
        &cookie,
        &[("_cf_csrf", &token), ("text", &huge)],
        &[],
    )
    .await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);

    let boundary = "XyZ";
    let upload = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"f\"; filename=\"a.bin\"\r\n\r\n{}\r\n--{boundary}--\r\n",
        "a".repeat(11 * 1024 * 1024)
    );
    let reply = send(
        Request::post(note::PATH)
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .header(header::COOKIE, &cookie)
            .body(Body::from(upload))
            .unwrap(),
    )
    .await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn hostile_form_bodies_answer_quickly_and_never_crash() {
    let (token, cookie) = token().await;
    let many_fields = "a=1&".repeat(400_000);
    let deep = format!("{}=1", "a[".repeat(50_000));
    let bodies: Vec<Vec<u8>> = vec![
        many_fields.into_bytes(),
        deep.into_bytes(),
        b"text=%ff%fe%00".to_vec(),
        b"text=%".to_vec(),
        b"%%%%%%%%=&&&&====".to_vec(),
        vec![0xff; 4096],
        b"_cf_csrf=a&_cf_csrf=b&_cf_page=/&_cf_page=//evil&text=x".to_vec(),
        format!("_cf_csrf={token}&text=x&text=y").into_bytes(),
        format!("_cf_csrf={token}&__proto__[admin]=1&constructor[prototype][x]=1&text=x")
            .into_bytes(),
    ];
    for body in bodies {
        let started = std::time::Instant::now();
        let reply = send(
            Request::post(note::PATH)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header(header::COOKIE, &cookie)
                .body(Body::from(body.clone()))
                .unwrap(),
        )
        .await;
        assert!(
            reply.status.is_client_error() || reply.status.is_redirection(),
            "{}: {}",
            String::from_utf8_lossy(&body[..body.len().min(60)]),
            reply.status
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "took {:?}",
            started.elapsed()
        );
    }
}

#[tokio::test]
async fn hostile_island_calls_are_refused_without_crashing() {
    // React2Shell (GHSA-9qr9-h5gf-34mp, CVE-2025-55182) and the Flight-protocol DoS family came
    // from deserializing a rich wire format. Island calls send a plain form; nothing else is
    // decoded, so hostile JSON or Flight payloads go nowhere.
    let (token, cookie) = token().await;
    let deep_json = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    let flight = r#"0:{"then":"$1:__proto__:then","status":"resolved_model","value":"{\"then\":\"$B0\"}","_response":{"_prefix":"process.mainModule.require('child_process').execSync('calc')","_formData":{"get":"$1:constructor:constructor"}}}"#;
    for (content_type, body) in [
        ("application/json", deep_json.as_str()),
        ("text/x-component", flight),
        ("application/json", flight),
        ("text/plain;charset=UTF-8", flight),
    ] {
        let reply = send(
            Request::post(note::PATH)
                .header(header::CONTENT_TYPE, content_type)
                .header(header::COOKIE, &cookie)
                .header("x-cf-csrf", &token)
                .header("x-cf-call", "1")
                .header("next-action", "abc")
                .body(Body::from(body.to_owned()))
                .unwrap(),
        )
        .await;
        assert!(
            reply.status.is_client_error(),
            "{content_type}: {}",
            reply.status
        );
    }
}

#[tokio::test]
async fn hostile_cookies_and_queries_do_not_break_pages() {
    for (cookie, path) in [
        ("cf_session=".to_owned() + &"A".repeat(30_000), "/me"),
        ("cf_session=%%%%;cf_csrf=\u{0}".replace('\u{0}', ""), "/me"),
        ("cf_session=.....".to_owned(), "/form"),
        ("cf_csrf=".to_owned() + &"f".repeat(10_000), "/form"),
        (";;;;=;=;==".to_owned(), "/me"),
    ] {
        let reply = send(
            Request::get(path)
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
    }
    for path in [
        "/echo?q=%ff%fe",
        "/echo?q=%",
        "/echo?q=a&q=b&q=c",
        "/echo?%00=%00",
    ] {
        let reply = get(path).await;
        assert!(
            reply.status == StatusCode::OK || reply.status.is_client_error(),
            "{path}: {}",
            reply.status
        );
    }
}

#[tokio::test]
async fn nextjs_only_endpoints_do_not_exist() {
    // Image Optimization (CVE-2021-39178, -2022-23646, -2024-47831, -2025-57752, -55173,
    // -59471, -2026-27980, -44577, -64644, -94483, -119347, GHSA-2xp9, GHSA-2464), next/og
    // (GHSA-vcvr), PPR resume (CVE-2025-59472, -2026-27979), `use cache`, draft mode.
    for path in [
        "/_next/image?url=%2Fpic.svg&w=64&q=75",
        "/_next/image?url=http://127.0.0.1:1/&w=64&q=75",
        "/_cf/image?url=/pic.svg",
        "/_vercel/image?url=/pic.svg",
        "/api/og",
        "/opengraph-image",
        "/_next/data/build/index.json",
        "/__nextjs_launch-editor?file=Cargo.toml",
        "/api/draft",
    ] {
        let reply = get(path).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
    }
    let reply = send(
        Request::post("/")
            .header("next-resume", "1")
            .header(header::CONTENT_TYPE, "text/plain")
            .body(Body::from("x".repeat(1024 * 1024)))
            .unwrap(),
    )
    .await;
    assert!(reply.status.is_client_error(), "{}", reply.status);
}
