//! Security headers on every response, with no switch to turn them off.
//!
//! Each header is added only when the response does not already have it, so an app sets its own
//! (in `middleware.rs`, a handler or a page) to change one:
//!
//! | Header | Value | Stops |
//! | --- | --- | --- |
//! | `Content-Security-Policy` (HTML only) | see [`policy`] | injected scripts and styles, framing, `<base>` and form hijacking |
//! | `X-Content-Type-Options` | `nosniff` | browsers running an upload as script |
//! | `X-Frame-Options` | `DENY` | clickjacking, in browsers older than `frame-ancestors` |
//! | `Referrer-Policy` | `strict-origin-when-cross-origin` | full URLs (with their tokens) leaking to other sites |
//! | `Cross-Origin-Opener-Policy` | `same-origin` | other windows reaching this one (XS-Leaks, tabnabbing) |
//! | `Permissions-Policy` | camera, microphone, geolocation, payment, USB off | an injected frame asking for them |
//! | `Strict-Transport-Security` (HTTPS only) | `max-age=63072000` | downgrade to HTTP on later visits |
//!
//! HTML also names the prefetch rules in `Speculation-Rules` (see `links`), which stop nothing.
//!
//! The policy allows scripts from the site itself and inline ones carrying the response's
//! [`CspNonce`]. Inline `style="..."` attributes stay allowed (they cannot run code); `<style>`
//! elements need the nonce. Islands' WebAssembly is allowed to compile (`'wasm-unsafe-eval'`).

use std::convert::Infallible;
use std::fmt;
use std::sync::Arc;

use axum::extract::{FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// The `Content-Security-Policy` nonce of this response: put it on your own inline scripts and
/// `<style>` elements so the browser runs them.
///
/// ```ignore
/// #[page]
/// fn home(nonce: CspNonce) -> View {
///     view! { <script nonce={nonce.as_str()}>"console.log('allowed')"</script> }
/// }
/// ```
///
/// It is 128 random bits, new for every request. A script injected into the page cannot know it,
/// so it does not run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CspNonce(Arc<str>);

impl CspNonce {
    /// A fresh nonce, or `None` when the system has no randomness (the policy then allows no
    /// inline script at all).
    pub(crate) fn generate() -> Option<Self> {
        crate::csrf::random::<16>().map(|bytes| Self(URL_SAFE_NO_PAD.encode(bytes).into()))
    }

    /// The nonce, ready for a `nonce="..."` attribute (base64url, nothing to escape).
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CspNonce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<S: Send + Sync> FromRequestParts<S> for CspNonce {
    type Rejection = Infallible;

    /// The nonce Coldforge put on this request. Outside Coldforge's layers (in a unit test, say)
    /// there is none and no policy either, so any fresh value does.
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(parts
            .extensions
            .get::<Self>()
            .cloned()
            .or_else(Self::generate)
            .unwrap_or_else(|| Self(Arc::from(""))))
    }
}

/// The middleware: give the request a nonce, then add the headers to whatever it answers.
pub(crate) async fn layer(mut request: Request, next: Next) -> Response {
    let nonce = CspNonce::generate();
    if let Some(nonce) = &nonce {
        request.extensions_mut().insert(nonce.clone());
    }
    let https = crate::submit::is_https(request.uri(), request.headers(), request.extensions());
    let links = crate::links::Links::of(request.extensions());
    let mut response = next.run(request).await;
    if is_html(response.headers()) {
        links.announce(response.headers_mut());
    }
    apply(
        response.headers_mut(),
        nonce.as_ref(),
        https,
        crate::dev::port(),
    );
    // An error answer must not be stored and shown to everyone else (CVE-2023-46298 was a CDN
    // caching an empty error). An app that sets its own `Cache-Control` keeps it.
    if response.status().as_u16() >= 400 {
        response
            .headers_mut()
            .entry(header::CACHE_CONTROL)
            .or_insert(HeaderValue::from_static("no-store"));
    }
    response
}

const PERMISSIONS: &str = "camera=(), microphone=(), geolocation=(), payment=(), usb=()";
/// Two years, the value browsers' HSTS preload lists ask for. Without `includeSubDomains`: other
/// hosts under the same domain may not be on HTTPS, and that is theirs to decide.
const HSTS: &str = "max-age=63072000";

fn apply(headers: &mut HeaderMap, nonce: Option<&CspNonce>, https: bool, dev_port: Option<u16>) {
    let defaults: [(HeaderName, &'static str); 5] = [
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::REFERRER_POLICY, "strict-origin-when-cross-origin"),
        (
            HeaderName::from_static("cross-origin-opener-policy"),
            "same-origin",
        ),
        (HeaderName::from_static("permissions-policy"), PERMISSIONS),
    ];
    for (name, value) in defaults {
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    }
    if https {
        headers
            .entry(header::STRICT_TRANSPORT_SECURITY)
            .or_insert(HeaderValue::from_static(HSTS));
    }
    if is_html(headers) && !headers.contains_key(header::CONTENT_SECURITY_POLICY) {
        let policy = policy(nonce.map(CspNonce::as_str), https, dev_port);
        if let Ok(value) = HeaderValue::from_str(&policy) {
            headers.insert(header::CONTENT_SECURITY_POLICY, value);
        }
    }
}

fn is_html(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/html"))
}

/// The default `Content-Security-Policy` for an HTML response.
///
/// Under `coldforge dev`, the live reload script also connects to the dev server's port.
pub(crate) fn policy(nonce: Option<&str>, https: bool, dev_port: Option<u16>) -> String {
    let nonce = nonce.map_or_else(String::new, |nonce| format!(" 'nonce-{nonce}'"));
    let dev = dev_port.map_or_else(String::new, |port| {
        format!(" http://*:{port} https://*:{port}")
    });
    let upgrade = if https {
        "; upgrade-insecure-requests"
    } else {
        ""
    };
    format!(
        "default-src 'self'; \
         script-src 'self'{nonce} 'wasm-unsafe-eval'; \
         style-src 'self'{nonce}; \
         style-src-attr 'unsafe-inline'; \
         img-src 'self' data: blob:; \
         font-src 'self' data:; \
         connect-src 'self'{dev}; \
         object-src 'none'; \
         base-uri 'none'; \
         frame-ancestors 'none'; \
         form-action 'self'{upgrade}"
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests: panics are failures.

    use super::*;
    use axum::Router;
    use axum::body::Body;
    use axum::http::StatusCode;
    use axum::response::{Html, IntoResponse};
    use tower::ServiceExt;

    fn app() -> Router {
        crate::http_layers(
            Router::new()
                .route(
                    "/",
                    axum::routing::get(|nonce: CspNonce| async move {
                        Html(format!("<script nonce=\"{nonce}\"></script>"))
                    }),
                )
                .route("/text", axum::routing::get(|| async { "plain" }))
                .route(
                    "/own",
                    axum::routing::get(|| async {
                        (
                            [
                                (header::CONTENT_SECURITY_POLICY, "default-src *"),
                                (header::X_FRAME_OPTIONS, "SAMEORIGIN"),
                            ],
                            Html("<p>mine</p>"),
                        )
                            .into_response()
                    }),
                ),
        )
    }

    async fn get(path: &str, https: bool) -> Response {
        let mut request = Request::get(path);
        if https {
            request = request.extension(crate::submit::ServedOverTls);
        }
        app()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    fn header<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
        response.headers().get(name).and_then(|v| v.to_str().ok())
    }

    #[tokio::test]
    async fn html_gets_a_policy_whose_nonce_matches_the_page() {
        let response = get("/", false).await;
        let policy = header(&response, "content-security-policy")
            .unwrap()
            .to_owned();
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        let nonce = body
            .strip_prefix("<script nonce=\"")
            .and_then(|rest| rest.split('"').next())
            .unwrap();
        assert_eq!(nonce.len(), 22, "{body}");
        assert!(
            policy.contains(&format!("script-src 'self' 'nonce-{nonce}'")),
            "{policy}"
        );
        for directive in [
            "default-src 'self'",
            "object-src 'none'",
            "base-uri 'none'",
            "frame-ancestors 'none'",
            "form-action 'self'",
        ] {
            assert!(policy.contains(directive), "{directive} missing: {policy}");
        }
        let scripts = policy
            .split(';')
            .find(|directive| directive.trim().starts_with("script-src"))
            .unwrap();
        assert!(!scripts.contains("'unsafe-eval'"), "{policy}");
        assert!(!scripts.contains("'unsafe-inline'"), "{policy}");
        assert!(!policy.contains("upgrade-insecure-requests"), "{policy}");
    }

    #[tokio::test]
    async fn error_answers_are_never_cached_unless_the_app_says_so() {
        let app = crate::http_layers(
            Router::new()
                .route(
                    "/fail",
                    axum::routing::get(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
                )
                .route(
                    "/bad",
                    axum::routing::get(|| async { (StatusCode::BAD_REQUEST, "no") }),
                )
                .route(
                    "/own",
                    axum::routing::get(|| async {
                        (
                            StatusCode::NOT_FOUND,
                            [(header::CACHE_CONTROL, "public, max-age=60")],
                        )
                    }),
                )
                .route("/ok", axum::routing::get(|| async { "fine" })),
        );
        let cache = |path: &'static str| {
            let app = app.clone();
            async move {
                let response = app
                    .oneshot(Request::get(path).body(Body::empty()).unwrap())
                    .await
                    .unwrap();
                header(&response, "cache-control").map(str::to_owned)
            }
        };
        assert_eq!(cache("/fail").await.as_deref(), Some("no-store"));
        assert_eq!(cache("/bad").await.as_deref(), Some("no-store"));
        assert_eq!(cache("/missing").await.as_deref(), Some("no-store"));
        assert_eq!(cache("/own").await.as_deref(), Some("public, max-age=60"));
        assert_eq!(cache("/ok").await, None);
    }

    #[tokio::test]
    async fn every_request_gets_a_new_nonce() {
        let first = get("/", false).await;
        let second = get("/", false).await;
        assert_ne!(
            header(&first, "content-security-policy"),
            header(&second, "content-security-policy")
        );
    }

    #[tokio::test]
    async fn every_response_gets_the_other_headers_even_404() {
        for path in ["/", "/text", "/.env", "/wp-login.php"] {
            let response = get(path, false).await;
            assert_eq!(header(&response, "x-content-type-options"), Some("nosniff"));
            assert_eq!(header(&response, "x-frame-options"), Some("DENY"));
            assert_eq!(
                header(&response, "referrer-policy"),
                Some("strict-origin-when-cross-origin")
            );
            assert_eq!(
                header(&response, "cross-origin-opener-policy"),
                Some("same-origin")
            );
            assert!(header(&response, "permissions-policy").is_some());
            // Plain HTTP: HSTS there is ignored by browsers, and would be wrong behind no TLS.
            assert!(header(&response, "strict-transport-security").is_none());
        }
        assert!(
            header(&get("/text", false).await, "content-security-policy").is_none(),
            "only HTML needs a policy"
        );
    }

    #[tokio::test]
    async fn https_adds_hsts_and_upgrades_requests() {
        let response = get("/", true).await;
        assert_eq!(
            header(&response, "strict-transport-security"),
            Some("max-age=63072000")
        );
        assert!(
            header(&response, "content-security-policy")
                .unwrap()
                .ends_with("; upgrade-insecure-requests")
        );
    }

    #[tokio::test]
    async fn an_app_header_wins() {
        let response = get("/own", false).await;
        assert_eq!(
            header(&response, "content-security-policy"),
            Some("default-src *")
        );
        assert_eq!(header(&response, "x-frame-options"), Some("SAMEORIGIN"));
        assert_eq!(header(&response, "x-content-type-options"), Some("nosniff"));
    }

    #[test]
    fn the_dev_server_port_may_be_reached_only_under_coldforge_dev() {
        assert!(policy(None, false, Some(4123)).contains("connect-src 'self' http://*:4123"));
        assert!(policy(None, false, None).contains("connect-src 'self';"));
        // Without randomness, no inline script is allowed at all.
        assert!(policy(None, false, None).contains("script-src 'self' 'wasm-unsafe-eval'"));
    }
}
