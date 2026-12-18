//! `not_found.rs` and `error.rs`: what a page shows instead when one of its segments fails, or
//! when no route matches the URL.
//!
//! The generated page handler runs every layout and the page to completion, then calls
//! [`finish_page`]. When a segment failed, the outermost failure decides: a `404` goes to the
//! nearest `not_found.rs`, any other `4xx` or `5xx` to the nearest `error.rs`. That file renders
//! inside the layouts above it, which have already rendered, and the response keeps the
//! failure's status. A segment's nearest boundary is in its own folder or above for a page, and
//! strictly above for a layout, since the boundary renders inside the layout of its own folder.

use std::future::Future;

use axum::Router;
use axum::extract::{FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use coldforge_view::{Metadata, View};
use tower::ServiceExt;

use crate::http::{StaticAsset, is_asset_request, static_response};
use crate::{FormContext, Invalid, respond_with_metadata};

/// The error a `not_found.rs` or `error.rs` page is showing: take it as an argument.
///
/// ```ignore
/// #[page]
/// async fn page(error: PageError) -> View {
///     view! { <h1>{error.status().as_u16()}</h1><p>{error.message()}</p> }
/// }
/// ```
///
/// The message is the one given to [`Error::new`](crate::Error::new) for a `4xx`. A `5xx` never
/// carries its cause to the page: its message is the status's reason, like "Internal Server
/// Error".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageError {
    status: StatusCode,
    message: Option<String>,
    url: String,
}

/// The URL a request for a missing page asked for, kept while `not_found.rs` renders on its
/// folder's URL.
#[derive(Clone, Debug)]
struct RequestedUrl(String);

impl PageError {
    pub(crate) fn new(status: StatusCode, message: Option<String>) -> Self {
        let message = message.filter(|_| !status.is_server_error());
        Self {
            status,
            message,
            url: String::new(),
        }
    }

    /// The `404` shown for a URL that matches no page.
    #[must_use]
    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, None)
    }

    /// The HTTP status the response is sent with.
    #[must_use]
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// The text to show: the error's message for a `4xx` that has one, otherwise the status's
    /// reason, like "Not Found".
    #[must_use]
    pub fn message(&self) -> &str {
        self.message
            .as_deref()
            .or_else(|| self.status.canonical_reason())
            .unwrap_or("Error")
    }

    /// The URL that was asked for, path and query: for `not_found.rs`, the address that matched
    /// no page (not its folder's), and for `error.rs`, the page that failed.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    pub(crate) fn of(response: &Response) -> Self {
        response
            .extensions()
            .get::<PageError>()
            .cloned()
            .unwrap_or_else(|| Self::new(response.status(), None))
    }
}

impl<S: Send + Sync> FromRequestParts<S> for PageError {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Response> {
        let mut error = parts.extensions.get::<PageError>().cloned().ok_or_else(|| {
            tracing::error!(
                "PageError is only available in not_found.rs and error.rs, while they show an error"
            );
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        })?;
        error.url = match parts.extensions.get::<RequestedUrl>() {
            Some(requested) => requested.0.clone(),
            None => parts
                .uri
                .path_and_query()
                .map_or_else(|| parts.uri.path().to_owned(), ToString::to_string),
        };
        Ok(error)
    }
}

/// The boundaries a failing segment falls back to, as indices into the app's boundary table.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Fallbacks {
    pub not_found: Option<usize>,
    pub error: Option<usize>,
}

/// Compose a page from its segments' results, or show the nearest boundary for the outermost
/// failure.
///
/// `segments` are the layouts (outermost first) and then the page. `metadata` pairs each
/// metadata result with the position of the segment it belongs to; a failed metadata function
/// counts as a failure of that segment. `fallbacks` has one entry per segment, and
/// `boundary_layouts[b]` is how many of the outer layouts boundary `b` renders inside.
/// `render_boundary` renders boundary `b` with the error in its request.
#[doc(hidden)]
pub async fn finish_page<F, Fut>(
    segments: Vec<Result<View, Response>>,
    metadata: Vec<(usize, Result<Metadata, Response>)>,
    fallbacks: &[Fallbacks],
    boundary_layouts: &[usize],
    form: &FormContext,
    render_boundary: F,
) -> Response
where
    F: FnOnce(usize, PageError) -> Fut,
    Fut: Future<Output = Result<(View, Metadata), Response>>,
{
    let mut views = Vec::with_capacity(segments.len());
    let mut failure: Option<(usize, Response)> = None;
    for (position, segment) in segments.into_iter().enumerate() {
        match segment {
            Ok(view) => views.push(view),
            Err(response) => {
                failure = Some((position, response));
                break;
            }
        }
    }
    let mut merged = Vec::with_capacity(metadata.len());
    for (position, result) in metadata {
        match result {
            Ok(value) => merged.push((position, value)),
            Err(response) => {
                if failure
                    .as_ref()
                    .is_none_or(|(failed, _)| position < *failed)
                {
                    failure = Some((position, response));
                }
            }
        }
    }
    let merge = |below: usize| {
        merged
            .into_iter()
            .filter(|(position, _)| *position < below)
            .fold(Metadata::new(), |all, (_, value)| all.merge(value))
    };

    let Some((position, failed)) = failure else {
        let Some(page) = views.pop() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        return respond_with_metadata(views, page, form, merge(usize::MAX));
    };
    // Redirects and form errors are answers, not failures.
    let status = failed.status();
    if !(status.is_client_error() || status.is_server_error())
        || failed.extensions().get::<Invalid>().is_some()
    {
        return failed;
    }
    let Some((boundary, layouts)) = boundary_for(status, position, fallbacks, boundary_layouts)
    else {
        return failed;
    };
    if layouts > views.len() {
        return failed;
    }
    views.truncate(layouts);
    match render_boundary(boundary, PageError::of(&failed)).await {
        Ok((view, boundary_metadata)) => {
            let metadata = merge(layouts).merge(boundary_metadata);
            let response = respond_with_metadata(views, view, form, metadata);
            with_failure_status(response, &failed)
        }
        Err(response) => {
            tracing::error!(
                status = %response.status(),
                "the error page failed too; sending the original error"
            );
            failed
        }
    }
}

/// The boundary a failure with `status` at segment `position` shows, and how many layouts it
/// renders inside: the nearest `not_found.rs` for a `404` (else `error.rs`), `error.rs` otherwise.
pub(crate) fn boundary_for(
    status: StatusCode,
    position: usize,
    fallbacks: &[Fallbacks],
    boundary_layouts: &[usize],
) -> Option<(usize, usize)> {
    let fallback = fallbacks.get(position).copied().unwrap_or_default();
    let boundary = if status == StatusCode::NOT_FOUND {
        fallback.not_found.or(fallback.error)
    } else {
        fallback.error
    }?;
    Some((boundary, *boundary_layouts.get(boundary)?))
}

/// `response`, sent with `failed`'s status and the headers it set (like `WWW-Authenticate`).
fn with_failure_status(mut response: Response, failed: &Response) -> Response {
    *response.status_mut() = failed.status();
    let headers = response.headers_mut();
    for (name, value) in failed.headers() {
        if name == header::CONTENT_TYPE || name == header::CONTENT_LENGTH {
            continue;
        }
        if name == header::SET_COOKIE {
            headers.append(name, value.clone());
        } else if !headers.contains_key(name) {
            headers.insert(name, value.clone());
        }
    }
    response
}

/// One folder of a `not_found.rs`, as matched against a URL that no route took.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrlPattern {
    Static(&'static str),
    Param,
    CatchAll,
    OptionalCatchAll,
}

/// The `not_found.rs` for `path` and the part of `path` its folder matches.
///
/// The folder matching the most segments wins, then the one with more static segments, then the
/// first listed, which is the outermost (folders are listed parents first).
fn not_found_for(path: &str, boundaries: &[(usize, &[UrlPattern])]) -> Option<(usize, String)> {
    let segments: Vec<&str> = match path.strip_prefix('/') {
        Some("") | None => Vec::new(),
        Some(rest) => rest.split('/').collect(),
    };
    let mut best: Option<((usize, usize), usize)> = None;
    for &(boundary, patterns) in boundaries {
        let Some(score) = prefix_match(&segments, patterns) else {
            continue;
        };
        if best.is_none_or(|(top, _)| score > top) {
            best = Some((score, boundary));
        }
    }
    best.map(|((consumed, _), boundary)| (boundary, format!("/{}", segments[..consumed].join("/"))))
}

/// `(segments consumed, static segments)` when `patterns` match the start of `segments`.
fn prefix_match(segments: &[&str], patterns: &[UrlPattern]) -> Option<(usize, usize)> {
    let mut consumed = 0;
    let mut statics = 0;
    for pattern in patterns {
        match pattern {
            UrlPattern::Static(name) => {
                if segments.get(consumed)? != name {
                    return None;
                }
                statics += 1;
                consumed += 1;
            }
            UrlPattern::Param => {
                if segments.get(consumed)?.is_empty() {
                    return None;
                }
                consumed += 1;
            }
            UrlPattern::CatchAll => {
                if segments.get(consumed)?.is_empty() {
                    return None;
                }
                consumed = segments.len();
            }
            UrlPattern::OptionalCatchAll => consumed = segments.len(),
        }
    }
    Some((consumed, statics))
}

/// Answer a request no route matched: a file from `public/`, or the nearest `not_found.rs`
/// with status `404`, or a plain `404`.
///
/// `not_found` lists the boundaries a URL can fall back to with their folders. `router(b)` is a
/// router mounting boundary `b` on its folder's URL: the request is sent there with its path
/// cut to the part that folder matches, so the layouts' `Path` extractors see the parameters
/// they would see on a page in that folder.
#[doc(hidden)]
pub async fn fallback_response<F>(
    request: Request,
    assets: &'static [StaticAsset],
    not_found: &[(usize, &[UrlPattern])],
    router: F,
) -> Response
where
    F: FnOnce(usize) -> Router,
{
    let method = request.method();
    if (method != Method::GET && method != Method::HEAD) || is_asset_request(&request, assets) {
        return static_response(request, assets);
    }
    let Some((boundary, path)) = not_found_for(request.uri().path(), not_found) else {
        return static_response(request, assets);
    };
    let (mut parts, body) = request.into_parts();
    let requested = parts
        .uri
        .path_and_query()
        .map_or_else(|| parts.uri.path().to_owned(), ToString::to_string);
    parts.extensions.insert(RequestedUrl(requested));
    let target = match parts.uri.query() {
        Some(query) => format!("{path}?{query}"),
        None => path,
    };
    let Ok(uri) = target.parse::<Uri>() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    parts.uri = uri;
    parts.extensions.insert(PageError::not_found());
    let mut response = match router(boundary)
        .oneshot(Request::from_parts(parts, body))
        .await
    {
        Ok(response) => response,
        Err(never) => match never {},
    };
    if response.status().is_success() {
        *response.status_mut() = StatusCode::NOT_FOUND;
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use UrlPattern::{CatchAll, OptionalCatchAll, Param, Static};

    const TABLE: &[(usize, &[UrlPattern])] = &[
        (0, &[]),
        (1, &[Static("rooms")]),
        (2, &[Static("rooms"), Param]),
        (3, &[Param]),
        (4, &[Static("docs"), CatchAll]),
        (5, &[Static("files"), OptionalCatchAll]),
    ];

    fn found(path: &str) -> Option<(usize, String)> {
        not_found_for(path, TABLE)
    }

    #[test]
    fn the_deepest_matching_folder_wins() {
        assert_eq!(found("/"), Some((0, "/".to_owned())));
        assert_eq!(found("/rooms/5/beds"), Some((2, "/rooms/5".to_owned())));
        assert_eq!(found("/rooms"), Some((1, "/rooms".to_owned())));
        assert_eq!(found("/rooms/"), Some((1, "/rooms".to_owned())));
        assert_eq!(found("/elsewhere/x"), Some((3, "/elsewhere".to_owned())));
        assert_eq!(found("/docs/a/b"), Some((4, "/docs/a/b".to_owned())));
        assert_eq!(found("/files"), Some((5, "/files".to_owned())));
    }

    #[test]
    fn static_folders_beat_parameters_and_ties_go_to_the_outermost() {
        // `/rooms` matches both `[id]` and `rooms`; the static one is more specific.
        assert_eq!(found("/rooms"), Some((1, "/rooms".to_owned())));
        let groups: &[(usize, &[UrlPattern])] = &[(7, &[]), (8, &[])];
        assert_eq!(not_found_for("/x", groups), Some((7, "/".to_owned())));
    }

    #[test]
    fn empty_segments_never_fill_a_parameter() {
        assert_eq!(found("//"), Some((0, "/".to_owned())));
        assert_eq!(not_found_for("/x", &[(1, &[Static("rooms")])]), None);
    }

    fn layout(tag: &str) -> View {
        let mut out = coldforge_view::HtmlWriter::new();
        out.raw(&format!("<{tag}>"));
        out.slot();
        out.raw(&format!("</{tag}>"));
        out.finish()
    }

    fn context() -> FormContext {
        let (parts, ()) = axum::http::Request::get("/").body(()).unwrap().into_parts();
        FormContext::from_parts(&parts)
    }

    async fn body(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 16)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    /// Layouts `html`, `main` and a page, where boundary 0 sits above `html` (no layouts),
    /// boundary 1 between `html` and `main` (one layout) and boundary 2 in the page's folder.
    const FALLBACKS: &[Fallbacks] = &[
        Fallbacks {
            not_found: None,
            error: None,
        },
        Fallbacks {
            not_found: Some(0),
            error: Some(1),
        },
        Fallbacks {
            not_found: Some(2),
            error: Some(1),
        },
    ];
    const LAYOUTS: &[usize] = &[0, 1, 2];

    async fn finish(segments: Vec<Result<View, Response>>) -> Response {
        finish_page(
            segments,
            Vec::new(),
            FALLBACKS,
            LAYOUTS,
            &context(),
            |b, error| async move {
                Ok((
                    View::text(&format!("boundary {b}: {}", error.message())),
                    Metadata::new(),
                ))
            },
        )
        .await
    }

    #[tokio::test]
    async fn the_outermost_failure_picks_the_boundary() {
        let response = finish(vec![
            Ok(layout("html")),
            Err(crate::Error::internal("db down").into_response()),
            Err(StatusCode::NOT_FOUND.into_response()),
        ])
        .await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        // The failing `main` layout is not used: boundary 1 renders inside `html` only.
        assert_eq!(
            body(response).await,
            "<html>boundary 1: Internal Server Error</html>"
        );
    }

    #[tokio::test]
    async fn a_page_404_uses_the_not_found_in_its_own_folder() {
        let response = finish(vec![
            Ok(layout("html")),
            Ok(layout("main")),
            Err(crate::Error::new(StatusCode::NOT_FOUND, "No room 9").into_response()),
        ])
        .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            body(response).await,
            "<html><main>boundary 2: No room 9</main></html>"
        );
    }

    #[tokio::test]
    async fn redirects_form_errors_and_uncovered_failures_pass_through() {
        let redirect = (StatusCode::SEE_OTHER, [(header::LOCATION, "/x")]).into_response();
        let response = finish(vec![Ok(layout("html")), Ok(layout("main")), Err(redirect)]).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);

        let invalid = crate::Error::from(Invalid::field("name", "Missing")).into_response();
        let response = finish(vec![Ok(layout("html")), Ok(layout("main")), Err(invalid)]).await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert!(response.extensions().get::<Invalid>().is_some());

        // The outermost layout has no boundary above it.
        let failed = StatusCode::BAD_GATEWAY.into_response();
        let response = finish(vec![Err(failed), Ok(layout("main")), Ok(View::text("p"))]).await;
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        assert_eq!(body(response).await, "");
    }

    #[tokio::test]
    async fn a_failing_metadata_function_counts_as_its_segment() {
        let response = finish_page(
            vec![
                Ok(layout("html")),
                Ok(layout("main")),
                Ok(View::text("page")),
            ],
            vec![(1, Err(StatusCode::FORBIDDEN.into_response()))],
            FALLBACKS,
            LAYOUTS,
            &context(),
            |b, _| async move { Ok((View::text(&format!("boundary {b}")), Metadata::new())) },
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(body(response).await, "<html>boundary 1</html>");
    }

    #[tokio::test]
    async fn a_failing_boundary_sends_the_original_error_and_headers_are_kept() {
        let failed = (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Basic")],
            "who are you",
        )
            .into_response();
        let response = finish_page(
            vec![Ok(layout("html")), Ok(layout("main")), Err(failed)],
            Vec::new(),
            FALLBACKS,
            LAYOUTS,
            &context(),
            |_, _| async { Err(StatusCode::INTERNAL_SERVER_ERROR.into_response()) },
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(body(response).await, "who are you");

        let failed = (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Basic")],
        )
            .into_response();
        let response = finish(vec![Ok(layout("html")), Ok(layout("main")), Err(failed)]).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()[header::WWW_AUTHENTICATE], "Basic");
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/html; charset=utf-8"
        );
    }

    #[test]
    fn page_errors_hide_server_messages() {
        let shown = PageError::new(StatusCode::FORBIDDEN, Some("Members only".to_owned()));
        assert_eq!(shown.message(), "Members only");
        let hidden = PageError::new(StatusCode::BAD_GATEWAY, Some("db at 10.0.0.3".to_owned()));
        assert_eq!(hidden.message(), "Bad Gateway");
        assert_eq!(PageError::not_found().message(), "Not Found");
    }
}
