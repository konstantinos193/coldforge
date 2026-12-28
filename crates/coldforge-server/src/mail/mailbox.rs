//! `/_cf/mail`: the emails development kept instead of sending.
//!
//! They hold links that sign in, so only this computer reads them: never in production, and
//! only for a request that came from this computer and names it in `Host` too. The second stops
//! a website that points its own name at 127.0.0.1, and a tunnel that shares the app.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::SystemTime;

use axum::Router;
use axum::extract::{Extension, FromRequestParts, Path};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use coldforge_view::escape;

use super::{Kept, Sent};
use crate::config::Mode;

pub(crate) const PATH: &str = "/_cf/mail";

/// What every mailer of this process keeps in development.
pub(super) fn kept() -> Kept {
    static KEPT: OnceLock<Kept> = OnceLock::new();
    KEPT.get_or_init(|| Kept::new(Mutex::new(VecDeque::new())))
        .clone()
}

pub(crate) fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route(PATH, get(list))
        .route("/_cf/mail/{id}", get(one))
        .route("/_cf/mail/{id}/html", get(html))
}

/// Proof that the request may read the mailbox. Anyone else gets a plain 404.
struct ThisComputer;

impl<S: Send + Sync> FromRequestParts<S> for ThisComputer {
    type Rejection = StatusCode;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, StatusCode> {
        let production = parts.extensions.get::<Mode>() == Some(&Mode::Production);
        let peer: Option<SocketAddr> = parts
            .extensions
            .get::<crate::conn::PeerAddr>()
            .map(|peer| peer.0);
        let host = parts
            .headers
            .get(header::HOST)
            .and_then(|host| host.to_str().ok())
            .and_then(|host| host.parse::<axum::http::uri::Authority>().ok());
        // Whoever it was passed on for is somewhere else.
        let passed_on = [
            "forwarded",
            "x-forwarded-for",
            "x-forwarded-host",
            "x-real-ip",
            "via",
        ]
        .iter()
        .any(|name| parts.headers.contains_key(*name));
        if !production
            && !passed_on
            && peer.is_some_and(|peer| peer.ip().to_canonical().is_loopback())
            && host.is_some_and(|host| super::is_loopback(host.host()))
        {
            Ok(Self)
        } else {
            Err(StatusCode::NOT_FOUND)
        }
    }
}

/// The id in the page's URL is the `Message-ID` up to its `@`.
fn id(sent: &Sent) -> &str {
    let id = sent.message_id.trim_start_matches('<');
    id.split('@').next().unwrap_or(id)
}

fn find(wanted: &str) -> Result<Sent, StatusCode> {
    let kept = kept();
    let kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    kept.iter()
        .find(|sent| id(sent) == wanted)
        .cloned()
        .ok_or(StatusCode::NOT_FOUND)
}

fn ago(at: SystemTime) -> String {
    match at.elapsed().unwrap_or_default().as_secs() {
        seconds @ 0..60 => format!("{seconds} s ago"),
        seconds @ 60..3600 => format!("{} min ago", seconds / 60),
        seconds => format!("{} h ago", seconds / 3600),
    }
}

async fn list(_: ThisComputer, nonce: Option<Extension<crate::CspNonce>>) -> Response {
    let mut body = String::from("<h1>Emails kept, not sent</h1>");
    let kept = kept();
    let kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.is_empty() {
        body.push_str("<p>None yet. An email the app sends in development shows here.</p>");
    } else {
        body.push_str("<ul>");
        for sent in kept.iter() {
            body.push_str(&format!(
                "<li><a href=\"{PATH}/{}\">{}</a><span>{}, {}</span></li>",
                escape(id(sent)),
                escape(&sent.subject),
                escape(&sent.to),
                ago(sent.at),
            ));
        }
        body.push_str("</ul>");
    }
    page("Emails", &body, nonce)
}

async fn one(
    _: ThisComputer,
    Path(id): Path<String>,
    nonce: Option<Extension<crate::CspNonce>>,
) -> Result<Response, StatusCode> {
    let sent = find(&id)?;
    let body = format!(
        "<p><a href=\"{PATH}\">All emails</a></p><h1>{}</h1>\
         <p>From {}<br>To {}<br>{}</p>\
         <p><a href=\"{PATH}/{}/html\">See the HTML version</a></p><pre>{}</pre>",
        escape(&sent.subject),
        escape(&sent.from),
        escape(&sent.to),
        ago(sent.at),
        escape(&id),
        linked(&sent.text),
    );
    Ok(page(&sent.subject, &body, nonce))
}

/// The email as a mailbox shows it: its own styles, no scripts, no forms, and an origin of its
/// own, so nothing in it acts as the app.
async fn html(_: ThisComputer, Path(id): Path<String>) -> Result<Response, StatusCode> {
    let sent = find(&id)?;
    Ok(answer(
        sent.html,
        HeaderValue::from_static(
            "default-src 'none'; img-src * data:; style-src 'unsafe-inline'; font-src * data:; \
             base-uri 'none'; form-action 'none'; frame-ancestors 'none'; \
             sandbox allow-popups allow-popups-to-escape-sandbox",
        ),
    ))
}

/// `text`, escaped, with its web addresses as links.
fn linked(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = ["https://", "http://"]
        .iter()
        .filter_map(|scheme| rest.find(scheme))
        .min()
    {
        out.push_str(&escape(&rest[..start]));
        rest = &rest[start..];
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | '<' | '>' | '"'))
            .unwrap_or(rest.len());
        let url = escape(&rest[..end]);
        out.push_str(&format!("<a href=\"{url}\">{url}</a>"));
        rest = &rest[end..];
    }
    out.push_str(&escape(rest));
    out
}

fn page(title: &str, body: &str, nonce: Option<Extension<crate::CspNonce>>) -> Response {
    let nonce = nonce.map_or_else(String::new, |nonce| nonce.0.as_str().to_owned());
    let html = format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width\"><title>{}</title>\
         <style nonce=\"{nonce}\">:root{{color-scheme:light dark}}\
         body{{font:16px/1.5 system-ui,sans-serif;max-width:44rem;margin:2rem auto;padding:0 1rem}}\
         h1{{font-size:1.4rem}}ul{{list-style:none;padding:0}}\
         li{{padding:.6rem 0;border-bottom:1px solid #8884}}li span{{display:block;opacity:.7}}\
         pre{{font:inherit;white-space:pre-wrap;overflow-wrap:anywhere;border:1px solid #8884;\
         padding:1rem;border-radius:4px}}</style></head><body>{body}</body></html>",
        escape(title)
    );
    let policy = format!(
        "default-src 'none'; style-src 'nonce-{nonce}'; base-uri 'none'; form-action 'none'; \
         frame-ancestors 'none'"
    );
    match HeaderValue::from_str(&policy) {
        Ok(policy) => answer(html, policy),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

fn answer(html: String, policy: HeaderValue) -> Response {
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            ),
            (header::CONTENT_SECURITY_POLICY, policy),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
            // The address of an email is no one else's business.
            (
                header::REFERRER_POLICY,
                HeaderValue::from_static("no-referrer"),
            ),
        ],
        html,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests: panics are failures.

    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use tower::ServiceExt as _;

    async fn get(
        path: &str,
        peer: &str,
        host: &str,
        change: impl FnOnce(&mut Request<Body>),
    ) -> (StatusCode, String, String) {
        let mut request = Request::get(path)
            .header("host", host)
            .extension(crate::conn::PeerAddr(peer.parse().unwrap()))
            .body(Body::empty())
            .unwrap();
        change(&mut request);
        let response = crate::http_layers(Router::<()>::new())
            .oneshot(request)
            .await
            .unwrap();
        let status = response.status();
        let policy = response
            .headers()
            .get("content-security-policy")
            .map(|value| value.to_str().unwrap().to_owned())
            .unwrap_or_default();
        let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        (status, policy, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn only_this_computer_reads_it_and_only_in_development() {
        let (here, name) = ("127.0.0.1:5000", "localhost:3000");
        assert_eq!(get(PATH, here, name, |_| {}).await.0, StatusCode::OK);
        assert_eq!(
            get(PATH, "[::1]:5000", "[::1]:3000", |_| {}).await.0,
            StatusCode::OK
        );
        for (peer, host) in [
            ("192.168.1.9:5000", "localhost:3000"),
            (here, "rebound.example:3000"),
            (here, "localhost.example"),
        ] {
            assert_eq!(
                get(PATH, peer, host, |_| {}).await.0,
                StatusCode::NOT_FOUND,
                "{peer} {host}"
            );
        }
        let production = |request: &mut Request<Body>| {
            request.extensions_mut().insert(Mode::Production);
        };
        assert_eq!(
            get(PATH, here, name, production).await.0,
            StatusCode::NOT_FOUND
        );
        let passed_on = |request: &mut Request<Body>| {
            request
                .headers_mut()
                .insert("x-forwarded-for", HeaderValue::from_static("9.9.9.9"));
        };
        assert_eq!(
            get(PATH, here, name, passed_on).await.0,
            StatusCode::NOT_FOUND
        );
        let unknown_peer = |request: &mut Request<Body>| {
            request.extensions_mut().remove::<crate::conn::PeerAddr>();
        };
        assert_eq!(
            get(PATH, here, name, unknown_peer).await.0,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn an_email_is_shown_escaped_and_its_html_apart() {
        let sent = Sent {
            to: "<b>@example.com".to_owned(),
            subject: "<script>alert(1)</script>".to_owned(),
            html: "<script>alert(2)</script>".to_owned(),
            text: "Go (https://a.example/?a=1&b=2) <i>".to_owned(),
            message_id: "<shown-escaped@example.com>".to_owned(),
            from: "app@localhost".to_owned(),
            at: SystemTime::now(),
        };
        kept().lock().unwrap().push_front(sent);
        let here = ("127.0.0.1:5000", "localhost:3000");
        let (_, _, list) = get(PATH, here.0, here.1, |_| {}).await;
        assert!(list.contains("/_cf/mail/shown-escaped"));
        assert!(!list.contains("<script>") && !list.contains("<b>@"));
        let (_, policy, page) = get("/_cf/mail/shown-escaped", here.0, here.1, |_| {}).await;
        assert!(!page.contains("<script>") && !page.contains("<i>"));
        assert!(
            page.contains("<a href=\"https://a.example/?a=1&amp;b=2\">"),
            "{page}"
        );
        assert!(policy.starts_with("default-src 'none'"));
        let (_, policy, _) = get("/_cf/mail/shown-escaped/html", here.0, here.1, |_| {}).await;
        assert!(
            policy.contains("sandbox") && !policy.contains("script-src"),
            "{policy}"
        );
        let (status, _, _) = get("/_cf/mail/none", here.0, here.1, |_| {}).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}
