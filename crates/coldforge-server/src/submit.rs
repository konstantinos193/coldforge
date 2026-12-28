//! What happens around a form post: the hidden fields a page puts in its forms, and the checks
//! and follow-up an action gets when the form comes back.
//!
//! A page renders its forms through [`FormContext`]: each `<ActionForm>` gets the CSRF token and
//! the page's own URL as hidden fields. When the form is posted, [`run_action`]
//!
//! 1. refuses it if the browser says it came from another site, or the token does not match,
//! 2. strips the `_cf_` fields, so the action's `Form<T>` sees only its own,
//! 3. runs the action,
//! 4. on [`Invalid`], keeps the errors and old input in the session and redirects to the page
//!    the form came from, which shows them (or renders that page in this response, when there is
//!    no session or the post is too large to keep),
//! 5. on [`Redirect::back`](crate::Redirect::back), sends the browser back to that page.
//!
//! An island calling the action (`ServerAction::call`, which sends [`CALL_HEADER`]) posts the
//! same form, with the token in a header. It gets JSON instead of steps 4 and 5: the field errors
//! with `422`, or where the form would have gone and the flash messages the action left, with
//! `200`. See [`call_reply`].

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::http::request::Parts;
use axum::http::{Extensions, HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use coldforge_view::escape;
use tower::ServiceExt;

use crate::config::Mode;
use crate::invalid::{Invalid, Submission};
use crate::{Action, Error, IslandsScript, JsIslandsScript, Session, Stylesheets, csrf};

/// The form field that says which page a form was on.
const PAGE_FIELD: &str = "_cf_page";
/// Fields starting with this belong to Coldforge, not to the action.
pub(crate) const RESERVED_PREFIX: &str = "_cf_";
/// The largest form an action reads, like Axum's default body limit.
const FORM_LIMIT: usize = 2 * 1024 * 1024;
/// The header an island's call sends, so the action answers it with JSON rather than a page.
/// A custom header also means another site cannot send it without a CORS preflight we never
/// grant.
pub(crate) const CALL_HEADER: &str = "x-cf-call";
/// The longest a client may take to send a form, so one that trickles its body a byte at a time
/// cannot hold a connection.
const FORM_TIMEOUT: Duration = Duration::from_secs(30);

/// Read a whole form within [`FORM_LIMIT`] and [`FORM_TIMEOUT`], else answer `413` or `408`.
async fn read_form(body: Body) -> Result<axum::body::Bytes, Response> {
    match tokio::time::timeout(FORM_TIMEOUT, to_bytes(body, FORM_LIMIT)).await {
        Ok(Ok(bytes)) => Ok(bytes),
        Ok(Err(_)) => {
            Err(Error::new(StatusCode::PAYLOAD_TOO_LARGE, "The form is too large.").into_response())
        }
        Err(_) => Err(too_slow()),
    }
}

fn too_slow() -> Response {
    Error::new(
        StatusCode::REQUEST_TIMEOUT,
        "The form took too long to arrive. Send it again.",
    )
    .into_response()
}

/// Marks a [`Redirect::back`](crate::Redirect::back) response, whose `Location` the action runner
/// replaces with the page the form came from.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Back;

/// The request data a page needs to fill in its forms: the CSRF token and the page's own URL.
#[derive(Debug)]
pub struct FormContext {
    token: Option<String>,
    minted: bool,
    page: String,
    secure: bool,
    production: bool,
    stylesheets: &'static [&'static str],
    nonce: Option<crate::CspNonce>,
    islands: Option<&'static str>,
    js_islands: Option<&'static str>,
    deadline: Option<tokio::time::Instant>,
    capturing: bool,
    in_order: bool,
    transitions: bool,
}

impl FormContext {
    /// Read the context from a page request. Reuses the browser's token, or makes a new one that
    /// [`respond`](crate::respond) sets as a cookie if the page renders a form.
    #[must_use]
    pub fn from_parts(parts: &Parts) -> Self {
        let secure = secure_cookies(&parts.extensions, &parts.uri, &parts.headers);
        // A session renewed earlier in this request sends its new token itself.
        let renewed = parts
            .extensions
            .get::<crate::Session>()
            .and_then(crate::Session::renewed_csrf);
        let existing =
            renewed.or_else(|| csrf::cookie_token(&parts.headers, secure).map(str::to_owned));
        let minted = existing.is_none();
        Self {
            token: existing.or_else(csrf::mint),
            minted,
            page: parts
                .uri
                .path_and_query()
                .map_or_else(|| "/".to_owned(), ToString::to_string),
            secure,
            production: parts.extensions.get::<Mode>() == Some(&Mode::Production),
            stylesheets: parts
                .extensions
                .get::<Stylesheets>()
                .map_or(&[], |stylesheets| stylesheets.0),
            nonce: parts.extensions.get::<crate::CspNonce>().cloned(),
            islands: parts
                .extensions
                .get::<IslandsScript>()
                .map(|script| script.0),
            js_islands: parts
                .extensions
                .get::<JsIslandsScript>()
                .map(|script| script.0),
            deadline: parts
                .extensions
                .get::<crate::http::Deadline>()
                .map(|deadline| deadline.0),
            capturing: parts.extensions.get::<crate::cache::Capture>().is_some(),
            in_order: parts.extensions.get::<crate::config::StreamOrder>()
                == Some(&crate::config::StreamOrder::InOrder),
            transitions: crate::links::Links::of(&parts.extensions).transitions(),
        }
    }

    /// The page cache is rendering this page to keep: forms get a mark, not this request's
    /// fields.
    pub(crate) fn capturing(&self) -> bool {
        self.capturing
    }

    /// `<Await>` blocks are sent in document order, in place (`streaming = "in-order"`).
    pub(crate) fn in_order(&self) -> bool {
        self.in_order
    }

    /// Pages link the stylesheet that fades between them (`transitions = true`).
    pub(crate) fn transitions(&self) -> bool {
        self.transitions
    }

    /// When the request must be answered by, in production: `<Await>` blocks still running then
    /// keep their fallbacks.
    pub(crate) fn deadline(&self) -> Option<tokio::time::Instant> {
        self.deadline
    }

    /// This response's `Content-Security-Policy` nonce, for scripts Coldforge adds to the page.
    pub(crate) fn nonce(&self) -> Option<&str> {
        self.nonce.as_ref().map(crate::CspNonce::as_str)
    }

    /// The URL of the islands script, when the app has islands.
    pub(crate) fn islands_script(&self) -> Option<&'static str> {
        self.islands
    }

    /// The URL of the npm components loader, when the app uses `<JsIsland>`.
    pub(crate) fn js_islands_script(&self) -> Option<&'static str> {
        self.js_islands
    }

    /// The app's stylesheets, which every page links.
    pub(crate) fn stylesheets(&self) -> &'static [&'static str] {
        self.stylesheets
    }

    pub(crate) fn is_production(&self) -> bool {
        self.production
    }

    /// The hidden inputs every form on the page gets.
    pub(crate) fn hidden_fields(&self) -> String {
        let mut fields = String::new();
        if let Some(token) = &self.token {
            fields.push_str(&format!(
                r#"<input type="hidden" name="{}" value="{token}">"#,
                csrf::FIELD
            ));
        }
        fields.push_str(&format!(
            r#"<input type="hidden" name="{PAGE_FIELD}" value="{}">"#,
            escape(&self.page)
        ));
        fields
    }

    /// The `Set-Cookie` header for a token made for this request, if one was.
    pub(crate) fn set_cookie(&self) -> Option<HeaderValue> {
        let token = self.token.as_deref().filter(|_| self.minted)?;
        csrf::set_cookie(token, self.secure)
    }
}

/// Put on every request that `serve()` received over its own TLS listener. An HTTP/1.1 request
/// line carries no scheme, so without it such requests would look like plain HTTP. Being an
/// extension, a client cannot send it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ServedOverTls;

/// Production always uses secure cookies. Development uses them on HTTPS requests.
pub(crate) fn secure_cookies(extensions: &Extensions, uri: &Uri, headers: &HeaderMap) -> bool {
    extensions.get::<Mode>() == Some(&Mode::Production) || is_https(uri, headers, extensions)
}

/// Whether the request reached us over HTTPS: on `serve()`'s own TLS listener, directly, or
/// through a proxy that says so.
pub(crate) fn is_https(uri: &Uri, headers: &HeaderMap, extensions: &Extensions) -> bool {
    if extensions.get::<ServedOverTls>().is_some() {
        return true;
    }
    let forwarded_proto = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .is_some_and(|proto| proto.trim().eq_ignore_ascii_case("https"));
    let forwarded = headers
        .get(header::FORWARDED)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .is_some_and(|first| {
            first.split(';').any(|pair| {
                pair.trim()
                    .split_once('=')
                    .is_some_and(|(k, v)| k.eq_ignore_ascii_case("proto") && v == "https")
            })
        });
    uri.scheme_str() == Some("https") || forwarded_proto || forwarded
}

/// A path on this site that a form may name as its page: absolute, not `//host` or `/\host`, and
/// fit for a header. Anything else is ignored, so `_cf_page` cannot make an open redirect.
fn local_page(value: &str) -> Option<String> {
    let is_local = value.starts_with('/')
        && !value.starts_with("//")
        && !value.contains('\\')
        && HeaderValue::from_str(value).is_ok()
        && value
            .parse::<Uri>()
            .is_ok_and(|uri| uri.scheme().is_none() && uri.authority().is_none());
    is_local.then(|| value.to_owned())
}

pub(crate) fn is_urlencoded(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|mime| {
            mime.trim()
                .eq_ignore_ascii_case("application/x-www-form-urlencoded")
        })
}

/// The boundary of a `multipart/form-data` body, if the request has one.
fn multipart_boundary(headers: &HeaderMap) -> Option<String> {
    let content_type = headers.get(header::CONTENT_TYPE)?.to_str().ok()?;
    multer::parse_boundary(content_type).ok()
}

/// The largest failed post kept in a cookie session, as JSON, with the rest of the session: the
/// sealed cookie must stay under the 4 KB browsers keep.
const COOKIE_SUBMISSION_LIMIT: usize = 2600;
/// The largest failed post kept with a session store.
const STORED_SUBMISSION_LIMIT: usize = 64 * 1024;

/// Post, redirect, get: keep the failed post in the session and send the browser back to its
/// page with `303`, which shows it with its errors (see `session::layer`). The address bar then
/// shows the page, not the action's URL. `None` (render the page in this response instead)
/// without a session, or when the post is too large to keep.
fn back_with(
    page: &str,
    submission: &Submission,
    extensions: &axum::http::Extensions,
    carried: &Carried,
) -> Option<Response> {
    let session = carried.session.as_ref()?;
    let flashed = crate::invalid::Flashed::new(page, submission);
    let size = serde_json::to_string(&flashed).ok()?.len();
    let fits = if extensions.get::<crate::Sessions>().is_some() {
        size <= STORED_SUBMISSION_LIMIT
    } else {
        size + session.approximate_len() <= COOKIE_SUBMISSION_LIMIT
    };
    if !fits {
        return None;
    }
    session
        .insert(crate::invalid::SUBMISSION_KEY, flashed)
        .ok()?;
    let location = HeaderValue::try_from(page).ok()?;
    let mut response = StatusCode::SEE_OTHER.into_response();
    response.headers_mut().insert(header::LOCATION, location);
    Some(response)
}

/// The message on a form sent with a stale token (see [`run_action`]).
pub(crate) const STALE: &str =
    "This form was opened in another tab first. Check it and send it again.";

/// The browser says the request came from a page of this origin. Unlike
/// [`csrf::is_foreign_site`], a missing header does not pass.
fn is_same_origin(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"same-origin"))
}

fn refused() -> Response {
    Error::new(
        StatusCode::FORBIDDEN,
        "This form has expired or did not come from this site. Go back, reload the page and send \
         it again.",
    )
    .into_response()
}

/// The guard of an action outside every guarded folder: lets the request through.
#[doc(hidden)]
pub fn no_guard(parts: Parts) -> std::future::Ready<(Parts, Result<(), Response>)> {
    std::future::ready((parts, Ok(())))
}

/// Run `methods`, one route's handlers, for a request its guard let through.
#[doc(hidden)]
pub async fn run_guarded<S>(
    methods: axum::routing::MethodRouter<S>,
    state: S,
    request: Request,
) -> Response
where
    S: Clone + Send + Sync + 'static,
{
    match methods.with_state(state).oneshot(request).await {
        Ok(response) => response,
        Err(never) => match never {},
    }
}

/// Run action `A` for one `POST`, with CSRF checks before and form handling after.
///
/// `guard` is the `guard.rs` of the action's folder. It runs before the body is read, so a
/// visitor it refuses cannot make the server take in an upload, and its answer is sent as the
/// action's own would be.
///
/// `handle` runs the action's extractors and body. `pages` builds the router of the app's pages
/// for the given state, used to render the form's page again when the action answers [`Invalid`].
/// That router must run the app's middleware first, as for any request: the page is chosen by the
/// client (`_cf_page`), so rendering it around the middleware would skip its checks. When the
/// middleware answers with a redirect, `401` or `403` instead of the page, that answer is the
/// action's answer, so a form posted after the session ended goes to sign in.
pub async fn run_action<A, S, G, F>(
    request: Request,
    state: &S,
    guard: impl FnOnce(Parts) -> G,
    handle: impl FnOnce(Request) -> F,
    pages: fn(&S) -> Router,
) -> Response
where
    A: Action,
    S: Clone + Send + Sync + 'static,
    G: Future<Output = (Parts, Result<(), Response>)>,
    F: Future<Output = Response>,
{
    let links = crate::links::Links::of(request.extensions());
    let mut response = answer_action::<A, S, G, F>(request, state, guard, handle, pages).await;
    // Whatever the browser fetched ahead is from before this action.
    links.forget_prefetched(response.headers_mut());
    response
}

async fn answer_action<A, S, G, F>(
    request: Request,
    state: &S,
    guard: impl FnOnce(Parts) -> G,
    handle: impl FnOnce(Request) -> F,
    pages: fn(&S) -> Router,
) -> Response
where
    A: Action,
    S: Clone + Send + Sync + 'static,
    G: Future<Output = (Parts, Result<(), Response>)>,
    F: Future<Output = Response>,
{
    let (parts, body) = request.into_parts();
    let call = parts.headers.contains_key(CALL_HEADER);
    if csrf::is_foreign_site(&parts.headers) {
        tracing::debug!(action = A::NAME, "refused a cross-site or same-site post");
        return refused();
    }
    let (mut parts, allowed) = guard(parts).await;
    if let Err(response) = allowed {
        if call {
            return call_reply(response, None, parts.extensions.get::<Session>());
        }
        return response;
    }

    let mut submitted = parts
        .headers
        .get(csrf::HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let mut page = None;
    let mut old = Vec::new();
    let body = if is_urlencoded(&parts.headers) {
        let bytes = match read_form(body).await {
            Ok(bytes) => bytes,
            Err(response) => return response,
        };
        let Ok(pairs) = serde_urlencoded::from_bytes::<Vec<(String, String)>>(&bytes) else {
            return Error::new(StatusCode::BAD_REQUEST, "The form could not be read.")
                .into_response();
        };
        for (name, value) in pairs {
            match name.as_str() {
                csrf::FIELD => submitted = Some(value),
                PAGE_FIELD => page = local_page(&value),
                reserved if reserved.starts_with(RESERVED_PREFIX) => {}
                _ => old.push((name, value)),
            }
        }
        let Ok(encoded) = serde_urlencoded::to_string(&old) else {
            return Error::internal("cannot encode the form again").into_response();
        };
        parts
            .headers
            .insert(header::CONTENT_LENGTH, encoded.len().into());
        Body::from(encoded)
    } else if let Some(boundary) = multipart_boundary(&parts.headers) {
        // An upload: read it whole (it goes to the action afterwards), and take the token, the
        // page and the text fields out of it. The `_cf_` fields stay in the body; `Multipart`
        // skips them for the action.
        if let Some(limit) = A::UPLOAD_LIMIT {
            parts
                .extensions
                .insert(crate::multipart::UploadLimit(limit));
        }
        let limit = crate::multipart::upload_limit(&parts.extensions);
        let time = crate::upload::time_for(limit);
        let more_time = parts
            .extensions
            .get::<crate::http::MoreTime>()
            .filter(|_| limit > crate::multipart::UPLOAD_LIMIT)
            .cloned();
        if let Some(more_time) = &more_time {
            more_time.allow(time);
        }
        let upload = match tokio::time::timeout(time, crate::upload::receive(body, limit)).await {
            Ok(Ok(upload)) => upload,
            Ok(Err(error)) => return error.into_response(),
            Err(_) => return too_slow(),
        };
        if let Some(more_time) = more_time {
            // The action itself gets the time any request has.
            parts.extensions.insert(more_time.restart());
        }
        let (fields, body) = match upload.text_fields(boundary).await {
            Ok(read) => read,
            Err(error) => return error.into_response(),
        };
        for (name, value) in fields {
            match name.as_str() {
                csrf::FIELD => submitted = Some(value),
                PAGE_FIELD => page = local_page(&value),
                reserved if reserved.starts_with(RESERVED_PREFIX) => {}
                _ => old.push((name, value)),
            }
        }
        body
    } else {
        body
    };

    let secure = secure_cookies(&parts.extensions, &parts.uri, &parts.headers);
    let carried = Carried {
        session: parts.extensions.get::<Session>().cloned(),
        stylesheets: parts.extensions.get::<Stylesheets>().copied(),
        mode: parts.extensions.get::<Mode>().copied(),
        islands: parts.extensions.get::<IslandsScript>().copied(),
        js_islands: parts.extensions.get::<JsIslandsScript>().copied(),
    };
    if !csrf::verify(&parts.headers, secure, submitted.as_deref()) {
        // A form this server made, posted from this origin, whose token is no longer the
        // browser's: two tabs opened at once on a first visit each got a token, and the other
        // tab's cookie won. Nothing runs; the page comes back with what was typed and the
        // browser's current token, so sending it again works.
        if !call
            && is_same_origin(&parts.headers)
            && submitted.as_deref().is_some_and(csrf::is_signed)
            && csrf::cookie_token(&parts.headers, secure).is_some()
            && let Some(page) = &page
        {
            tracing::debug!(action = A::NAME, "a post with a stale CSRF token");
            let submission = Submission::new(A::NAME, old, Invalid::message(STALE));
            if let Some(redirect) = back_with(page, &submission, &parts.extensions, &carried) {
                return redirect;
            }
            if let Some(rendered) =
                render_again(page, parts.headers, carried, submission, state, pages).await
            {
                return rendered;
            }
        }
        tracing::debug!(
            action = A::NAME,
            "refused a post without a valid CSRF token"
        );
        return refused();
    }

    let headers = parts.headers.clone();
    let extensions = parts.extensions.clone();
    let mut response = handle(Request::from_parts(parts, body)).await;

    if call {
        return call_reply(response, page, carried.session.as_ref());
    }

    if let Some(invalid) = response.extensions_mut().remove::<Invalid>() {
        let Some(page) = page else {
            return response;
        };
        let submission = Submission::new(A::NAME, old, invalid);
        if let Some(redirect) = back_with(&page, &submission, &extensions, &carried) {
            return redirect;
        }
        return match render_again(&page, headers, carried, submission, state, pages).await {
            Some(rendered) => rendered,
            None => response,
        };
    }

    if response.extensions_mut().remove::<Back>().is_some()
        && let Some(location) = page.and_then(|page| HeaderValue::try_from(page).ok())
    {
        response.headers_mut().insert(header::LOCATION, location);
    }
    response
}

/// The answer to an island's call, as JSON with `Cache-Control: no-store`:
///
/// - The action answered [`Invalid`]: `422` and `{"message": ..., "fields": {"name": "..."}}`,
///   the first message about the form and the first error per field.
/// - It redirected (`3xx` with a `Location`): `200` and `{"location": "...", "flash": {...}}`,
///   with [`Redirect::back`](crate::Redirect::back) resolved to the form's page and the flash
///   messages the action left taken out of the session, since the island shows them now.
/// - Anything else (an error, or a response the action built itself) is passed on as it is.
fn call_reply(mut response: Response, page: Option<String>, session: Option<&Session>) -> Response {
    if let Some(invalid) = response.extensions_mut().remove::<Invalid>() {
        let mut fields = serde_json::Map::new();
        for (field, message) in invalid.field_errors() {
            fields
                .entry(field)
                .or_insert_with(|| serde_json::Value::from(message));
        }
        let body = serde_json::json!({
            "message": invalid.messages().next(),
            "fields": fields,
        });
        return json(StatusCode::UNPROCESSABLE_ENTITY, &body);
    }
    if !response.status().is_redirection() {
        return response;
    }
    let back = response.extensions_mut().remove::<Back>().is_some();
    let location = if back {
        page
    } else {
        response
            .headers()
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    let flash = session.map(Session::take_all_flash).unwrap_or_default();
    let mut reply = json(
        StatusCode::OK,
        &serde_json::json!({ "location": location, "flash": flash }),
    );
    // Keep what the action set, like a cookie of its own.
    for (name, value) in response.headers() {
        if name == header::SET_COOKIE {
            reply.headers_mut().append(name, value.clone());
        }
    }
    reply
}

fn json(status: StatusCode, body: &serde_json::Value) -> Response {
    (
        status,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::CONTENT_TYPE, "application/json"),
        ],
        body.to_string(),
    )
        .into_response()
}

/// What the page rendered again after a failed post keeps from the post's request.
struct Carried {
    session: Option<Session>,
    stylesheets: Option<Stylesheets>,
    mode: Option<Mode>,
    islands: Option<IslandsScript>,
    js_islands: Option<JsIslandsScript>,
}

/// Render `page` again for a failed post, as the browser would get it, with `422` instead of
/// `200`. `None` if `page` is not a page that renders (a `route.rs` handler, or gone). The page
/// sees the action's session, with anything the action wrote to it, and the app's stylesheets and
/// islands script.
async fn render_again<S>(
    page: &str,
    headers: HeaderMap,
    carried: Carried,
    submission: Submission,
    state: &S,
    pages: fn(&S) -> Router,
) -> Option<Response>
where
    S: Clone + Send + Sync + 'static,
{
    let mut request = Request::new(Body::empty());
    *request.method_mut() = Method::GET;
    *request.uri_mut() = page.parse().ok()?;
    *request.headers_mut() = headers;
    for body_header in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::TRANSFER_ENCODING,
    ] {
        request.headers_mut().remove(body_header);
    }
    request.extensions_mut().insert(Arc::new(submission));
    if let Some(session) = carried.session {
        request.extensions_mut().insert(session);
    }
    if let Some(stylesheets) = carried.stylesheets {
        request.extensions_mut().insert(stylesheets);
    }
    if let Some(mode) = carried.mode {
        request.extensions_mut().insert(mode);
    }
    if let Some(islands) = carried.islands {
        request.extensions_mut().insert(islands);
    }
    if let Some(js_islands) = carried.js_islands {
        request.extensions_mut().insert(js_islands);
    }

    let Ok(mut response) = pages(state).oneshot(request).await;
    if response.status().is_redirection()
        || response.status() == StatusCode::UNAUTHORIZED
        || response.status() == StatusCode::FORBIDDEN
    {
        return Some(response);
    }
    if response.status() != StatusCode::OK {
        return None;
    }
    *response.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
    Some(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(request: axum::http::request::Builder) -> Parts {
        request.body(()).unwrap().into_parts().0
    }

    /// A body whose client sent the headers and then nothing more.
    struct Stalled;

    impl http_body::Body for Stalled {
        type Data = axum::body::Bytes;
        type Error = std::convert::Infallible;

        fn poll_frame(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
            std::task::Poll::Pending
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_body_that_never_arrives_answers_408() {
        let response = read_form(Body::new(Stalled)).await.unwrap_err();
        assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
        let response = read_form(Body::from("x".repeat(FORM_LIMIT + 1)))
            .await
            .unwrap_err();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(read_form(Body::from("ok")).await.unwrap(), "ok");
    }

    #[tokio::test(start_paused = true)]
    async fn an_upload_that_never_arrives_answers_408() {
        let request = Request::post(Upload::PATH)
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=XyZ")
            .body(Body::new(Stalled))
            .unwrap();
        let response = run_action::<Upload, (), _, _>(
            request,
            &(),
            no_guard,
            |_| async { StatusCode::OK.into_response() },
            |_| Router::new(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
    }

    #[derive(Clone, Copy)]
    struct Upload;

    impl Action for Upload {
        const NAME: &'static str = "upload";
        const PATH: &'static str = "/_cf/action/upload";
    }

    #[tokio::test]
    async fn uploads_past_the_configured_limit_answer_413_before_the_action() {
        let body = "--XyZ
Content-Disposition: form-data; name=\"photo\";                     filename=\"a.bin\"

0123456789abcdef0123456789abcdef
--XyZ--
";
        let mut request = Request::post(Upload::PATH)
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=XyZ")
            .body(Body::from(body))
            .unwrap();
        request
            .extensions_mut()
            .insert(crate::multipart::UploadLimit(16));
        let response = run_action::<Upload, (), _, _>(
            request,
            &(),
            no_guard,
            |_| async { StatusCode::OK.into_response() },
            |_| Router::new(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    async fn render(pages: fn(&()) -> Router) -> Option<Response> {
        let carried = Carried {
            session: None,
            stylesheets: None,
            mode: None,
            islands: None,
            js_islands: None,
        };
        let submission = Submission {
            action: "test".into(),
            old: Vec::new(),
            invalid: Invalid::default(),
        };
        render_again("/admin", HeaderMap::new(), carried, submission, &(), pages).await
    }

    #[tokio::test]
    async fn a_page_answered_by_middleware_is_the_actions_answer() {
        let guarded =
            render(|_| Router::new().fallback(|| async { StatusCode::FORBIDDEN.into_response() }))
                .await;
        assert_eq!(guarded.map(|r| r.status()), Some(StatusCode::FORBIDDEN));
        let sign_in = render(|_| {
            Router::new().fallback(|| async { axum::response::Redirect::to("/sign-in") })
        })
        .await;
        assert_eq!(sign_in.map(|r| r.status()), Some(StatusCode::SEE_OTHER));
        let page = render(|_| Router::new().fallback(|| async { "page" })).await;
        assert_eq!(
            page.map(|r| r.status()),
            Some(StatusCode::UNPROCESSABLE_ENTITY)
        );
        let missing = render(|_| Router::new()).await;
        assert!(missing.is_none());
    }

    #[test]
    fn only_local_pages_are_kept() {
        assert_eq!(local_page("/rooms/1?x=2"), Some("/rooms/1?x=2".to_owned()));
        assert_eq!(local_page("/"), Some("/".to_owned()));
        for bad in [
            "",
            "rooms",
            "//evil.example/",
            "/\\evil.example/",
            "https://evil.example/",
            "/a\r\nSet-Cookie: x=y",
        ] {
            assert_eq!(local_page(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn form_context_reuses_the_cookie_or_mints_one() {
        let fresh = FormContext::from_parts(&parts(axum::http::Request::get("/rooms?a=1&b=2")));
        assert!(fresh.minted);
        let token = fresh.token.clone().unwrap();
        assert!(csrf::is_signed(&token));
        assert_eq!(
            fresh.hidden_fields(),
            format!(
                r#"<input type="hidden" name="_cf_csrf" value="{token}"><input type="hidden" name="_cf_page" value="/rooms?a=1&amp;b=2">"#
            )
        );
        assert!(fresh.set_cookie().is_some());

        let again = FormContext::from_parts(&parts(
            axum::http::Request::get("/").header(header::COOKIE, format!("cf_csrf={token}")),
        ));
        assert!(!again.minted);
        assert_eq!(again.token.as_deref(), Some(token.as_str()));
        assert!(again.set_cookie().is_none());
    }

    #[test]
    fn https_is_read_from_the_request_or_the_proxy() {
        let https = |parts: Parts| is_https(&parts.uri, &parts.headers, &parts.extensions);
        assert!(!https(parts(axum::http::Request::get("/"))));
        let proxied = parts(axum::http::Request::get("/").header("x-forwarded-proto", "https"));
        assert!(https(proxied));
        let forwarded =
            parts(axum::http::Request::get("/").header("forwarded", "for=1.2.3.4;proto=https"));
        assert!(https(forwarded));
        let direct = parts(axum::http::Request::get("https://example.com/"));
        assert!(https(direct));
        let own_tls = parts(axum::http::Request::get("/").extension(ServedOverTls));
        assert!(https(own_tls));
    }

    #[test]
    fn production_always_has_secure_cookies_but_is_not_taken_for_https() {
        let secure = |parts: Parts| secure_cookies(&parts.extensions, &parts.uri, &parts.headers);
        assert!(!secure(parts(axum::http::Request::get("/"))));
        let proxied = parts(axum::http::Request::get("/").header("x-forwarded-proto", "https"));
        assert!(secure(proxied));
        let production = || parts(axum::http::Request::get("/").extension(Mode::Production));
        assert!(secure(production()));
        // So HSTS and `upgrade-insecure-requests` still follow the real scheme.
        let production = production();
        assert!(!is_https(
            &production.uri,
            &production.headers,
            &production.extensions
        ));
    }

    #[test]
    fn urlencoded_content_type_allows_parameters_and_case() {
        let mut headers = HeaderMap::new();
        assert!(!is_urlencoded(&headers));
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("Application/X-WWW-Form-Urlencoded; charset=UTF-8"),
        );
        assert!(is_urlencoded(&headers));
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("multipart/form-data"),
        );
        assert!(!is_urlencoded(&headers));
    }
}
