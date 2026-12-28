//! Axum integration and request pipeline for Coldforge.
//!
//! Internal to Coldforge: apps depend on the `coldforge` crate, and only that crate's API is
//! covered by its stability promise.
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

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use coldforge_view::{HtmlWriter, Render, View};

#[cfg(feature = "accounts")]
pub mod accounts;
mod body;
mod boundary;
pub mod cache;
mod client_ip;
mod config;
mod conn;
mod csrf;
pub mod dev;
mod form;
mod headers;
mod http;
mod invalid;
#[cfg(any(feature = "sqlite", feature = "postgres"))]
pub mod jobs;
mod js_island;
mod links;
pub mod live;
mod loading;
#[cfg(feature = "mail")]
pub mod mail;
mod metadata;
pub mod multipart;
pub use metadata::{IntoMetadata, extract_metadata};

pub use http::{StaticAsset, http_layers, static_response, trace_routes};
#[doc(hidden)]
pub use rate_limit::handler_layer as limit_handler;
#[doc(hidden)]
pub use tower;
pub mod path;
mod rate_limit;
mod redirect;
mod serve;
mod session;
#[cfg(feature = "redis")]
mod shared;
mod stream;
mod submit;
#[cfg(feature = "tls")]
pub mod tls;
mod upload;
mod validate;

pub use body::{ActionInput, Form, same_name};
pub use boundary::{Fallbacks, PageError, UrlPattern, fallback_response, finish_page};
pub use cache::{
    PageCache, PageCacheLayer, ParamsFn, ParamsFuture, answer_prerender, cached, export_static,
    revalidate_tag, static_params, try_cached,
};
pub use client_ip::ClientIp;
pub use config::ServerConfig;
pub use form::{ActionForm, ActionFormProps};
pub use headers::CspNonce;
pub use invalid::{FormState, Invalid};
pub use js_island::{JsIsland, JsIslandProps, JsIslandPropsBuilder};
pub use live::{Live, LiveProps, LivePropsBuilder};
pub use loading::{Rendering, Shell, finish_loading_page};
pub use multipart::Multipart;
pub use redirect::{AppRoute, Redirect};
pub use serve::serve;
pub use session::{MemoryStore, Session, SessionStore, Sessions, StoreFuture};
#[cfg(feature = "redis")]
pub use shared::RedisStore;
pub use submit::{FormContext, run_action};
#[doc(hidden)]
pub use submit::{no_guard, run_guarded};
pub use validate::{FormMessages, Probe, Problem, WithRules, WithoutRules};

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

/// What a `#[guard]` function may return: `()`, or a `Result` whose error is the response sent
/// instead of the page.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not what a guard returns",
    label = "return `()` or `Result<(), E>`, where `E` turns into a response, like `Error` or `Redirect`"
)]
pub trait IntoGuard {
    /// Let the request through, or answer it.
    #[allow(clippy::result_large_err)] // The error is the response itself, once per request.
    fn into_guard(self) -> std::result::Result<(), Response>;
}

impl IntoGuard for () {
    fn into_guard(self) -> std::result::Result<(), Response> {
        Ok(())
    }
}

impl<E: IntoResponse> IntoGuard for std::result::Result<(), E> {
    fn into_guard(self) -> std::result::Result<(), Response> {
        self.map_err(IntoResponse::into_response)
    }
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
    /// The largest upload it takes, from `#[action(upload = "..")]`. `None` is the app's limit.
    #[doc(hidden)]
    const UPLOAD_LIMIT: Option<usize> = None;
    /// The rules of the form it reads, from `#[derive(Validate)]`.
    #[doc(hidden)]
    fn rules() -> &'static [coldforge_view::FieldRules] {
        &[]
    }
}

/// Marks an [`Action`] as mounted by the router generated from `app/`.
///
/// The generated router implements it for every action it finds in `app/`. `#[action]` asserts
/// it, so an action written anywhere else fails to build instead of answering `404` when its form
/// is posted.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is an `#[action]` outside `app/`, so no route is mounted for it",
    label = "this action would answer 404",
    note = "move the function into `page.rs`, `layout.rs`, `route.rs` or `actions.rs` under `app/`, because the router only mounts actions it finds there"
)]
pub trait Mounted: Action {}

/// Fails to compile unless `A` is [`Mounted`]. `#[action]` calls it for every action.
#[doc(hidden)]
pub const fn assert_mounted<A: Mounted>() {}

/// The app's stylesheets, linked on every page by `<Head />`. The generated router attaches them
/// to each request; they are the URL of the bundled `styles/` folder, when it has CSS.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct Stylesheets(pub &'static [&'static str]);

/// The URL of the app's islands script, loaded by every page that renders an island. The
/// generated router attaches it to each request when the app has an `islands/` crate.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct IslandsScript(pub &'static str);

/// The URL of the app's npm components loader, loaded by every page that renders a
/// [`JsIsland`]. The generated router attaches it to each request when the app uses one.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct JsIslandsScript(pub &'static str);

/// Compose `layouts` (outermost first) around `page` and answer with the HTML.
///
/// When the page renders a form, its hidden fields are filled in from `form`, the CSRF cookie is
/// set if the browser had none, and the response is marked `Cache-Control: private, no-store`.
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
    let metadata = if form.transitions() {
        metadata.stylesheet(links::TRANSITIONS)
    } else {
        metadata
    };
    let view = layouts
        .into_iter()
        .rev()
        .fold(page, |child, layout| layout.fill_slot(child));
    // Only pages that render an island load the islands script, and only pages that render an
    // npm component load its loader.
    let wasm = form.islands_script().filter(|_| view.has_islands());
    let js = form.js_islands_script().filter(|_| view.has_js_islands());
    let live = view.has_live().then_some(live::SCRIPT);
    let has_head = view.has_head();
    let mut metadata = metadata;
    let mut scripts_without_head = Vec::new();
    for src in [wasm, js, live].into_iter().flatten() {
        if has_head {
            metadata = metadata.module_script(src);
        } else {
            scripts_without_head.push(src);
        }
    }
    let view = view.fill_head(metadata);
    if view.has_awaits() {
        let kind =
            |script: Option<&'static str>, used: Option<&'static str>, kind| stream::Islands {
                script,
                in_head: used.is_some() && has_head,
                in_page: used.is_some(),
                kind,
            };
        let islands = [
            kind(form.islands_script(), wasm, stream::Kind::Wasm),
            kind(form.js_islands_script(), js, stream::Kind::Js),
            kind(Some(live::SCRIPT), live, stream::Kind::Live),
        ];
        return stream::respond(view, form, islands);
    }
    let has_form = view.has_form_fields();
    // The page cache keeps a page with a mark where its form fields go, and fills them in for
    // each visitor.
    let capturing = form.capturing();
    let mut html = if has_form && capturing {
        view.into_html_with_form_fields(cache::FIELDS_MARK)
    } else if has_form {
        view.into_html_with_form_fields(&form.hidden_fields())
    } else {
        view.into_html()
    };
    // A layout without `<Head />` still gets its islands hydrated.
    for src in scripts_without_head {
        html.push_str(&format!(
            r#"<script type="module" src="{}"></script>"#,
            coldforge_view::escape(src)
        ));
    }
    if cfg!(debug_assertions) && !form.is_production() {
        dev::inject(&mut html, form.nonce());
    }
    let mut response = Html(html).into_response();
    if has_form && !capturing {
        let headers = response.headers_mut();
        headers.insert(header::CACHE_CONTROL, http::PRIVATE_NO_STORE);
        if let Some(cookie) = form.set_cookie() {
            headers.append(header::SET_COOKIE, cookie);
        }
    }
    response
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
            "private, no-store"
        );
    }

    fn with_scripts() -> FormContext {
        let (parts, ()) = axum::http::Request::get("/")
            .extension(IslandsScript("/_cf/islands.js"))
            .extension(JsIslandsScript("/_cf/js/stdin.ABC.js"))
            .body(())
            .unwrap()
            .into_parts();
        FormContext::from_parts(&parts)
    }

    async fn body(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    fn page(js: bool, wasm: bool) -> View {
        let mut out = HtmlWriter::new();
        if js {
            out.js_islands();
            out.raw("<cf-js-island></cf-js-island>");
        }
        if wasm {
            out.islands();
            out.raw("<cf-island></cf-island>");
        }
        out.finish()
    }

    fn layout_with_head() -> View {
        let mut out = HtmlWriter::new();
        out.raw("<html><head>");
        out.head();
        out.raw("</head><body>");
        Children.render(&mut out);
        out.raw("</body></html>");
        out.finish()
    }

    #[tokio::test]
    async fn only_pages_with_npm_components_load_their_loader() {
        let js = r#"<script type="module" src="/_cf/js/stdin.ABC.js"></script>"#;
        let wasm = r#"<script type="module" src="/_cf/islands.js"></script>"#;

        let html = body(respond(
            vec![layout_with_head()],
            page(true, false),
            &with_scripts(),
        ))
        .await;
        assert!(html.contains(js), "{html}");
        assert!(!html.contains(wasm), "{html}");
        assert!(html.find(js) < html.find("</head>"), "{html}");

        let html = body(respond(
            vec![layout_with_head()],
            page(false, true),
            &with_scripts(),
        ))
        .await;
        assert!(!html.contains(js), "{html}");
        assert!(html.contains(wasm), "{html}");

        let html = body(respond(
            vec![layout_with_head()],
            page(true, true),
            &with_scripts(),
        ))
        .await;
        assert!(html.contains(js) && html.contains(wasm), "{html}");

        let html = body(respond(
            vec![layout_with_head()],
            page(false, false),
            &with_scripts(),
        ))
        .await;
        assert!(!html.contains("<script"), "{html}");

        // A layout without `<Head />`: at the end of the page.
        let html = body(respond(
            vec![layout("body")],
            page(true, false),
            &with_scripts(),
        ))
        .await;
        assert!(html.ends_with(js), "{html}");

        // An app without npm components has no loader to load.
        let html = body(respond(vec![layout("body")], page(true, false), &context())).await;
        assert!(!html.contains("<script"), "{html}");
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
