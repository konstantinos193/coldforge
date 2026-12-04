//! Axum integration and request pipeline for Coldforge.
//!
//! The router that `coldforge-router` generates calls into this crate: every layout and the page
//! of a route run concurrently as segments ([`IntoSegment`]), then [`respond`] composes them from
//! the inside out and sends the HTML.
//!
//! Actions run through [`run_action`], which checks the CSRF token, and renders the form's page
//! again when the action answers [`Invalid`].

use std::borrow::Cow;
use std::convert::Infallible;
use std::fmt;
use std::net::SocketAddr;

use axum::Router;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use coldforge_view::{HtmlWriter, Render, View};

mod body;
mod boundary;
mod client_ip;
mod conn;
mod csrf;
pub mod dev;
mod form;
mod headers;
mod http;
mod invalid;
mod metadata;
pub mod multipart;
pub use metadata::{IntoMetadata, extract_metadata};

pub use http::{StaticAsset, http_layers, static_response, trace_routes};
#[doc(hidden)]
pub use tower;
pub mod path;
mod rate_limit;
mod redirect;
mod session;
mod submit;
#[cfg(feature = "tls")]
pub mod tls;

pub use body::Form;
pub use boundary::{Fallbacks, PageError, UrlPattern, fallback_response, finish_page};
pub use client_ip::ClientIp;
pub use form::{ActionForm, ActionFormProps};
pub use headers::CspNonce;
pub use invalid::{FormState, Invalid};
pub use multipart::Multipart;
pub use redirect::{AppRoute, Redirect};
pub use session::Session;
pub use submit::{FormContext, run_action};

/// `Result` with [`Error`] as the default error, for pages, layouts and handlers.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// An error a page can return: a status code, plus the cause for the logs.
///
/// Any `std::error::Error` converts into it with `?` and becomes a 500. The cause is logged and
/// never sent to the browser. Use [`Error::not_found`] or [`Error::new`] for other statuses.
///
/// An [`Invalid`] converts too, so `invalid.check()?` in an action shows the form's errors.
pub struct Error {
    status: StatusCode,
    message: Option<Cow<'static, str>>,
    source: Option<Box<dyn std::error::Error + Send + Sync + 'static>>,
    invalid: Option<Box<Invalid>>,
}

impl Error {
    /// An error with `status`, showing `message` to the user.
    #[must_use]
    pub fn new(status: StatusCode, message: impl Into<Cow<'static, str>>) -> Self {
        Self {
            status,
            message: Some(message.into()),
            source: None,
            invalid: None,
        }
    }

    /// 404 Not Found.
    #[must_use]
    pub fn not_found() -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: None,
            source: None,
            invalid: None,
        }
    }

    /// A 500 whose `message` goes to the logs only.
    #[must_use]
    pub fn internal(message: impl Into<Cow<'static, str>>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: Some(message.into()),
            source: None,
            invalid: None,
        }
    }

    /// The HTTP status this error responds with.
    #[must_use]
    pub fn status(&self) -> StatusCode {
        self.status
    }
}

impl<E> From<E> for Error
where
    E: std::error::Error + Send + Sync + 'static,
{
    fn from(error: E) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: None,
            source: Some(Box::new(error)),
            invalid: None,
        }
    }
}

impl From<Invalid> for Error {
    fn from(invalid: Invalid) -> Self {
        Self {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            message: None,
            source: None,
            invalid: Some(Box::new(invalid)),
        }
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Error")
            .field("status", &self.status)
            .field("message", &self.message)
            .field("source", &self.source)
            .field("invalid", &self.invalid)
            .finish()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.message, &self.source, &self.invalid) {
            (Some(message), _, _) => write!(f, "{}: {message}", self.status),
            (None, Some(source), _) => write!(f, "{}: {source}", self.status),
            (None, None, Some(invalid)) => write!(f, "{}: {invalid}", self.status),
            (None, None, None) => write!(f, "{}", self.status),
        }
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        if let Some(invalid) = self.invalid {
            return invalid.into_response();
        }
        let reason = self.status.canonical_reason().unwrap_or("Error");
        if self.status.is_server_error() {
            tracing::error!(status = %self.status, error = %self, "request failed");
            let mut response = (self.status, reason).into_response();
            response
                .extensions_mut()
                .insert(PageError::new(self.status, None));
            return response;
        }
        let message = self.message.map(Cow::into_owned);
        let page_error = PageError::new(self.status, message.clone());
        let mut response = match message {
            Some(message) => (self.status, message).into_response(),
            None => (self.status, reason).into_response(),
        };
        // For `error.rs` and `not_found.rs`, which show the message in the app's layouts.
        response.extensions_mut().insert(page_error);
        response
    }
}

/// What a page or layout returns: a [`View`], or a `Result` whose error becomes a response.
pub trait IntoSegment {
    /// The rendered view, or the response to send instead.
    fn into_segment(self) -> std::result::Result<View, Response>;
}

impl IntoSegment for View {
    fn into_segment(self) -> std::result::Result<View, Response> {
        Ok(self)
    }
}

impl<E: IntoResponse> IntoSegment for std::result::Result<View, E> {
    fn into_segment(self) -> std::result::Result<View, Response> {
        self.map_err(IntoResponse::into_response)
    }
}

/// Where a layout puts the page (or nested layout) it wraps: take it as an argument and render
/// `{children}` once.
///
/// It is a placeholder, not the rendered child. Layouts and the page render at the same time,
/// and are put together afterwards, so a slow layout never delays its page.
#[derive(Clone, Copy, Debug, Default)]
pub struct Children;

impl Render for Children {
    fn render(&self, out: &mut HtmlWriter) {
        out.slot();
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Children {
    type Rejection = Infallible;

    async fn from_request_parts(_: &mut Parts, _: &S) -> std::result::Result<Self, Infallible> {
        Ok(Children)
    }
}

/// A server action: a `POST` endpoint made with `#[action]`.
///
/// `#[action] async fn sign(...)` makes `sign` a unit struct implementing this. The router
/// generated from `app/` mounts every action found there at its [`PATH`](Action::PATH).
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not an action",
    label = "expected a function marked `#[action]`",
    note = "mark the function with `#[action]` and put it in `page.rs`, `layout.rs` or \
            `actions.rs` under `app/`"
)]
pub trait Action: Copy + Send + Sync + 'static {
    /// The function's name, like `sign`.
    const NAME: &'static str;
    /// Where it is mounted: `/_cf/action/` and a hash of [`NAME`](Action::NAME).
    const PATH: &'static str;
}

/// The app's stylesheets, linked on every page by `<Head />`. The generated router attaches them
/// to each request; they are the URL of the bundled `styles/` folder, when it has CSS.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct Stylesheets(pub &'static [&'static str]);

/// Compose `layouts` (outermost first) around `page` and answer with the HTML.
///
/// When the page renders a form, its hidden fields are filled in from `form`, the CSRF cookie is
/// set if the browser had none, and the response is marked `Cache-Control: private` so a shared
/// cache never hands one visitor's token to another.
#[must_use]
pub fn respond(layouts: Vec<View>, page: View, form: &FormContext) -> Response {
    respond_with_metadata(layouts, page, form, coldforge_view::Metadata::new())
}

#[doc = "Compose the page and layouts, then fill Head with merged metadata and forms with request fields."]
#[must_use]
pub fn respond_with_metadata(
    layouts: Vec<View>,
    page: View,
    form: &FormContext,
    metadata: coldforge_view::Metadata,
) -> Response {
    let metadata = form
        .stylesheets()
        .iter()
        .fold(coldforge_view::Metadata::new(), |all, href| {
            all.stylesheet(*href)
        })
        .merge(metadata);
    let view = layouts
        .into_iter()
        .rev()
        .fold(page, |child, layout| layout.fill_slot(child))
        .fill_head(metadata);
    if !view.has_form_fields() {
        let mut html = view.into_html();
        dev::inject(&mut html, form.nonce());
        return Html(html).into_response();
    }
    let mut html = view.into_html_with_form_fields(&form.hidden_fields());
    dev::inject(&mut html, form.nonce());
    let mut response = Html(html).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private"));
    if let Some(cookie) = form.set_cookie() {
        headers.append(header::SET_COOKIE, cookie);
    }
    response
}

/// Serve `router` until Ctrl+C or SIGTERM, then finish in-flight requests and return.
///
/// Listens on `HOST:PORT` from the environment, by default `127.0.0.1:3000`.
///
/// Every connection, plain or HTTPS, must send its request headers within 10 seconds and in at
/// most 64 KiB (else `431`), and at most 10,000 are open at once. Behind a proxy, set
/// `COLDFORGE_TRUSTED_PROXIES` to its addresses (see [`ClientIp`]) so the action rate limit sees
/// visitors rather than the proxy.
///
/// With `COLDFORGE_TLS_CERT` and `COLDFORGE_TLS_KEY` (paths to a PEM certificate chain and
/// private key) it serves HTTPS instead, accepting hybrid post-quantum key exchange
/// (X25519MLKEM768), which current browsers choose. That needs the `tls` feature, which adds the `tls` module.
///
/// # Errors
///
/// Fails if the address is invalid or cannot be bound, if only one of the TLS variables is set,
/// if they are set without the `tls` feature, if the certificate or key cannot be loaded, or if
/// `COLDFORGE_TRUSTED_PROXIES` holds something that is not an IP address or CIDR range.
pub async fn serve(router: Router) -> std::io::Result<()> {
    let host = std::env::var("HOST").unwrap_or_else(|_| "127.0.0.1".to_owned());
    let port = std::env::var("PORT").unwrap_or_else(|_| "3000".to_owned());
    let address: SocketAddr = format!("{host}:{port}").parse().map_err(|error| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("invalid HOST/PORT `{host}:{port}`: {error}"),
        )
    })?;
    // A typo in the proxy list would otherwise trust nobody (or the wrong hosts) silently.
    client_ip::trusted_proxies()
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))?;
    let tls = tls_paths()?;
    #[cfg(feature = "tls")]
    let tls = match tls {
        Some((cert, key)) => Some(tls::config(cert.as_ref(), key.as_ref())?),
        None => None,
    };
    let listener = tokio::net::TcpListener::bind(address).await?;
    let address = listener.local_addr()?;
    let scheme = if tls.is_some() { "https" } else { "http" };
    tracing::info!(%address, scheme, "coldforge listening");
    println!("coldforge listening on {scheme}://{address}");
    if std::env::var_os("COLDFORGE_SECRET").is_none() {
        println!(
            "note: COLDFORGE_SECRET is not set, so forms stop working when the server restarts. \
             Set it to 32 or more random characters in production."
        );
    }
    #[cfg(feature = "tls")]
    if let Some(config) = tls {
        return tls::serve(listener, router, config, shutdown_signal()).await;
    }
    conn::serve(
        listener,
        router,
        conn::Accept::Plain,
        conn::Limits::DEFAULT,
        shutdown_signal(),
    )
    .await
}

/// `COLDFORGE_TLS_CERT` and `COLDFORGE_TLS_KEY`: both or neither.
fn tls_paths() -> std::io::Result<Option<(std::ffi::OsString, std::ffi::OsString)>> {
    tls_paths_from(
        std::env::var_os("COLDFORGE_TLS_CERT"),
        std::env::var_os("COLDFORGE_TLS_KEY"),
    )
}

fn tls_paths_from(
    cert: Option<std::ffi::OsString>,
    key: Option<std::ffi::OsString>,
) -> std::io::Result<Option<(std::ffi::OsString, std::ffi::OsString)>> {
    let invalid =
        |message: &str| std::io::Error::new(std::io::ErrorKind::InvalidInput, message.to_owned());
    match (cert, key) {
        (None, None) => Ok(None),
        (Some(_), None) | (None, Some(_)) => Err(invalid(
            "set both COLDFORGE_TLS_CERT and COLDFORGE_TLS_KEY, or neither",
        )),
        #[cfg(feature = "tls")]
        (Some(cert), Some(key)) => Ok(Some((cert, key))),
        #[cfg(not(feature = "tls"))]
        (Some(_), Some(_)) => Err(invalid(
            "COLDFORGE_TLS_CERT is set but this build has no HTTPS: enable the `tls` feature \
             of the `coldforge` crate, or unset it and terminate TLS at a proxy",
        )),
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(%error, "cannot listen for Ctrl+C");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::error!(%error, "cannot listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
    tracing::info!("shutting down");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_variables_come_in_pairs() {
        assert!(tls_paths_from(None, None).unwrap().is_none());
        let half = tls_paths_from(Some("cert.pem".into()), None).unwrap_err();
        assert!(half.to_string().contains("both"), "{half}");
        assert!(tls_paths_from(None, Some("key.pem".into())).is_err());
        let both = tls_paths_from(Some("cert.pem".into()), Some("key.pem".into()));
        #[cfg(feature = "tls")]
        assert!(both.unwrap().is_some());
        #[cfg(not(feature = "tls"))]
        assert!(both.unwrap_err().to_string().contains("`tls` feature"));
    }

    fn layout(tag: &str) -> View {
        let mut out = HtmlWriter::new();
        out.raw(&format!("<{tag}>"));
        Children.render(&mut out);
        out.raw(&format!("</{tag}>"));
        out.finish()
    }

    fn context() -> FormContext {
        let (parts, ()) = axum::http::Request::get("/").body(()).unwrap().into_parts();
        FormContext::from_parts(&parts)
    }

    #[test]
    fn respond_nests_layouts_outermost_first() {
        let response = respond(
            vec![layout("html"), layout("main")],
            View::text("page"),
            &context(),
        );
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok()),
            Some("text/html; charset=utf-8")
        );
        // No form, so no cookie and nothing that stops caching.
        assert!(response.headers().get(header::SET_COOKIE).is_none());
        assert!(response.headers().get(header::CACHE_CONTROL).is_none());
    }

    #[test]
    fn a_page_with_a_form_gets_a_token_and_a_cookie() {
        let mut form = HtmlWriter::new();
        form.raw("<form>");
        form.form_fields();
        form.raw("</form>");
        let response = respond(vec![layout("body")], form.finish(), &context());
        let cookie = response.headers().get(header::SET_COOKIE).unwrap();
        assert!(cookie.to_str().unwrap().starts_with("cf_csrf="));
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).unwrap(),
            "private"
        );
    }

    #[test]
    fn invalid_errors_answer_422_with_the_errors() {
        let error = Error::from(Invalid::field("name", "Missing"));
        assert_eq!(error.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(error.to_string(), "422 Unprocessable Entity: name: Missing");
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert!(response.extensions().get::<Invalid>().is_some());
    }

    #[test]
    fn internal_errors_hide_their_cause() {
        let error = Error::from(std::io::Error::other("database password is hunter2"));
        assert_eq!(error.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn segments_turn_errors_into_responses() {
        let ok: std::result::Result<View, Error> = Ok(View::text("x"));
        assert!(ok.into_segment().is_ok());
        let missing: std::result::Result<View, Error> = Err(Error::not_found());
        let response = missing.into_segment().err().map(|r| r.status());
        assert_eq!(response, Some(StatusCode::NOT_FOUND));
    }
}
