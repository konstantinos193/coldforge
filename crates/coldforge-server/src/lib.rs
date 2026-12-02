//! Axum integration and request pipeline for Coldforge.
//!
//! The router that `coldforge-router` generates calls into this crate: every layout and the page
//! of a route run concurrently as segments ([`IntoSegment`]), then [`respond`] composes them from
//! the inside out and sends the HTML.

use std::borrow::Cow;
use std::convert::Infallible;
use std::fmt;
use std::net::SocketAddr;

use axum::Router;
use axum::extract::FromRequestParts;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{Html, IntoResponse, Response};
use coldforge_view::{HtmlWriter, Render, View};

mod form;
pub mod path;
mod redirect;

pub use form::{ActionForm, ActionFormProps};
pub use redirect::{AppRoute, Redirect};

/// `Result` with [`Error`] as the default error, for pages, layouts and handlers.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// An error a page can return: a status code, plus the cause for the logs.
///
/// Any `std::error::Error` converts into it with `?` and becomes a 500. The cause is logged and
/// never sent to the browser. Use [`Error::not_found`] or [`Error::new`] for other statuses.
pub struct Error {
    status: StatusCode,
    message: Option<Cow<'static, str>>,
    source: Option<Box<dyn std::error::Error + Send + Sync + 'static>>,
}

impl Error {
    /// An error with `status`, showing `message` to the user.
    #[must_use]
    pub fn new(status: StatusCode, message: impl Into<Cow<'static, str>>) -> Self {
        Self {
            status,
            message: Some(message.into()),
            source: None,
        }
    }

    /// 404 Not Found.
    #[must_use]
    pub fn not_found() -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: None,
            source: None,
        }
    }

    /// A 500 whose `message` goes to the logs only.
    #[must_use]
    pub fn internal(message: impl Into<Cow<'static, str>>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: Some(message.into()),
            source: None,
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
        }
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Error")
            .field("status", &self.status)
            .field("message", &self.message)
            .field("source", &self.source)
            .finish()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.message, &self.source) {
            (Some(message), _) => write!(f, "{}: {message}", self.status),
            (None, Some(source)) => write!(f, "{}: {source}", self.status),
            (None, None) => write!(f, "{}", self.status),
        }
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let reason = self.status.canonical_reason().unwrap_or("Error");
        if self.status.is_server_error() {
            tracing::error!(status = %self.status, error = %self, "request failed");
            return (self.status, reason).into_response();
        }
        match self.message {
            Some(message) => (self.status, message.into_owned()).into_response(),
            None => (self.status, reason).into_response(),
        }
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

/// Compose `layouts` (outermost first) around `page` and answer with the HTML.
#[must_use]
pub fn respond(layouts: Vec<View>, page: View) -> Response {
    let view = layouts
        .into_iter()
        .rev()
        .fold(page, |child, layout| layout.fill_slot(child));
    Html(view.into_html()).into_response()
}

/// Serve `router` until Ctrl+C or SIGTERM, then finish in-flight requests and return.
///
/// Listens on `HOST:PORT` from the environment, by default `127.0.0.1:3000`.
///
/// # Errors
///
/// Fails if the address is invalid or cannot be bound.
pub async fn serve(router: Router) -> std::io::Result<()> {
    let host = std::env::var("HOST").unwrap_or_else(|_| "127.0.0.1".to_owned());
    let port = std::env::var("PORT").unwrap_or_else(|_| "3000".to_owned());
    let address: SocketAddr = format!("{host}:{port}").parse().map_err(|error| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("invalid HOST/PORT `{host}:{port}`: {error}"),
        )
    })?;
    let listener = tokio::net::TcpListener::bind(address).await?;
    let address = listener.local_addr()?;
    tracing::info!(%address, "coldforge listening");
    println!("coldforge listening on http://{address}");
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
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

    fn layout(tag: &str) -> View {
        let mut out = HtmlWriter::new();
        out.raw(&format!("<{tag}>"));
        Children.render(&mut out);
        out.raw(&format!("</{tag}>"));
        out.finish()
    }

    #[test]
    fn respond_nests_layouts_outermost_first() {
        let response = respond(vec![layout("html"), layout("main")], View::text("page"));
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok()),
            Some("text/html; charset=utf-8")
        );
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
