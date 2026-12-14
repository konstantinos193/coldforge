//! `loading.rs`: what a folder shows while its page is still rendering.
//!
//! The generated handler renders the page (and any layouts below the `loading.rs` folder)
//! together with the layouts down to that folder, every `metadata()` and the loading view. Once
//! those are done, [`finish_loading_page`] decides:
//!
//! - The page is done already, or something before it failed: the page is answered as any
//!   other, with its own status, redirects and error pages.
//! - Otherwise the layouts are sent at once with the loading view where the page goes, and the
//!   page follows in the same response as an `<Await>` block. The status is `200` by then, so a
//!   page that fails afterwards shows the nearest `error.rs` or `not_found.rs` in its place,
//!   marked `noindex`, and a redirect is followed in the browser.

use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::task::Poll;

use axum::http::header;
use axum::response::Response;
use coldforge_view::{Await, AwaitProps, HtmlWriter, Metadata, View, escape};

use crate::boundary::{Fallbacks, PageError, boundary_for};
use crate::{FormContext, Invalid, finish_page, respond_with_metadata};

/// The page and the layouts below a `loading.rs` folder. It is polled together with the layouts
/// above, so a page that is ready as soon as they are is sent whole; otherwise the response
/// polls it while it streams, and a visitor who leaves stops it.
#[doc(hidden)]
pub struct Rendering(Pin<Box<dyn Future<Output = Segments> + Send>>);

/// Each segment's view, or the response it failed with, outermost first.
type Segments = Vec<Result<View, Response>>;

impl Rendering {
    /// `segments` renders the inner layouts, outermost first, then the page.
    pub fn new<F>(segments: F) -> Self
    where
        F: Future<Output = Segments> + Send + 'static,
    {
        Self(Box::pin(segments))
    }
}

impl std::fmt::Debug for Rendering {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Rendering")
    }
}

/// What the handler renders before deciding: the layouts down to the `loading.rs` folder, the
/// loading view, and every segment's metadata by position.
#[doc(hidden)]
pub type Shell = (
    Vec<Result<View, Response>>,
    Result<View, Response>,
    Vec<(usize, Result<Metadata, Response>)>,
);

/// Answer a page under a `loading.rs`: the page itself when it is ready, or its layouts with the
/// loading view first and the page after.
///
/// `shell` renders the layouts down to the `loading.rs` folder, the loading view and every
/// metadata; `inner` the rest of the page. The other arguments are [`finish_page`]'s.
#[doc(hidden)]
pub async fn finish_loading_page<S, F, Fut>(
    shell: S,
    inner: Rendering,
    fallbacks: &'static [Fallbacks],
    boundary_layouts: &'static [usize],
    form: &FormContext,
    render_boundary: F,
) -> Response
where
    S: Future<Output = Shell>,
    F: FnOnce(usize, PageError) -> Fut + Send + 'static,
    Fut: Future<Output = Result<(View, Metadata), Response>> + Send + 'static,
{
    let Rendering(mut inner) = inner;
    let mut done = None;
    let mut shell = std::pin::pin!(shell);
    let (outer, loading, metadata) = poll_fn(|cx| {
        if done.is_none()
            && let Poll::Ready(segments) = inner.as_mut().poll(cx)
        {
            done = Some(segments);
        }
        shell.as_mut().poll(cx)
    })
    .await;

    let failed_early =
        outer.iter().any(Result::is_err) || metadata.iter().any(|(_, result)| result.is_err());
    let loading = match (loading, done) {
        (Ok(view), None) if !failed_early && !form.capturing() => view,
        // Ready, or failed before anything was sent: answer as any page. A loading view that
        // fails is no reason to fail the page either. The page cache waits for the page too,
        // to keep it whole.
        (_, done) => {
            let mut segments = outer;
            segments.extend(match done {
                Some(segments) => segments,
                None => inner.await,
            });
            return finish_page(
                segments,
                metadata,
                fallbacks,
                boundary_layouts,
                form,
                render_boundary,
            )
            .await;
        }
    };

    let layouts: Vec<View> = outer.into_iter().flatten().collect();
    let merged = metadata
        .into_iter()
        .filter_map(|(_, result)| result.ok())
        .fold(Metadata::new(), Metadata::merge);
    let sent = layouts.len();
    let nonce = form.nonce().map(str::to_owned);
    let page = async move {
        let segments = inner.await;
        page_or_boundary(
            segments,
            sent,
            fallbacks,
            boundary_layouts,
            render_boundary,
            nonce,
        )
        .await
    };
    let slot = Await(
        AwaitProps::__cf_builder()
            .future(page)
            .children(loading)
            .__cf_build(),
    );
    respond_with_metadata(layouts, slot, form, merged)
}

/// What goes where the page goes, once the page is done: the page inside its inner layouts, or
/// for a failure the nearest boundary, a redirect, or a short message.
async fn page_or_boundary<F, Fut>(
    segments: Vec<Result<View, Response>>,
    sent: usize,
    fallbacks: &[Fallbacks],
    boundary_layouts: &[usize],
    render_boundary: F,
    nonce: Option<String>,
) -> View
where
    F: FnOnce(usize, PageError) -> Fut,
    Fut: Future<Output = Result<(View, Metadata), Response>>,
{
    let mut views = Vec::with_capacity(segments.len());
    let mut failure = None;
    for (position, segment) in segments.into_iter().enumerate() {
        match segment {
            Ok(view) => views.push(view),
            Err(response) => {
                failure = Some((sent + position, response));
                break;
            }
        }
    }
    let Some((position, failed)) = failure else {
        let Some(page) = views.pop() else {
            return View::empty();
        };
        return wrap(views, page);
    };

    let status = failed.status();
    if status.is_redirection()
        && let Some(location) = failed
            .headers()
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok())
    {
        return redirect(location, nonce.as_deref());
    }
    let error = PageError::of(&failed);
    if (status.is_client_error() || status.is_server_error())
        && failed.extensions().get::<Invalid>().is_none()
        && let Some((boundary, layouts)) =
            boundary_for(status, position, fallbacks, boundary_layouts)
    {
        // The boundary renders inside the layouts above it; those already sent stay as they are.
        let inside = layouts.saturating_sub(sent);
        if inside <= views.len() {
            match render_boundary(boundary, error.clone()).await {
                Ok((view, _)) => {
                    views.truncate(inside);
                    return failed_page(wrap(views, view));
                }
                Err(response) => tracing::error!(
                    status = %response.status(),
                    "the error page failed too, after loading.rs was shown"
                ),
            }
        }
    }
    let mut out = HtmlWriter::new();
    out.raw(r#"<p role="alert">"#);
    out.text(error.message());
    out.raw("</p>");
    failed_page(out.finish())
}

/// `page` inside `layouts`, outermost first.
fn wrap(layouts: Vec<View>, page: View) -> View {
    layouts
        .into_iter()
        .rev()
        .fold(page, |child, layout| layout.fill_slot(child))
}

/// A failure shown after the status was sent as `200`: search engines are asked not to index it.
fn failed_page(view: View) -> View {
    let mut out = HtmlWriter::new();
    out.raw(r#"<meta name="robots" content="noindex">"#);
    out.view(view);
    out.finish()
}

/// Go to `location`: at once with the script (it carries the nonce), or by the refresh without
/// JavaScript.
fn redirect(location: &str, nonce: Option<&str>) -> View {
    let mut out = HtmlWriter::new();
    out.raw(&format!(
        r#"<meta http-equiv="refresh" content="0;url={}">"#,
        escape(location)
    ));
    if let Some(nonce) = nonce {
        // A JSON string, with `<` escaped so it cannot close the script.
        let target = serde_json::to_string(location)
            .unwrap_or_else(|_| "\"/\"".to_owned())
            .replace('<', "\\u003c");
        out.raw(&format!(
            r#"<script nonce="{nonce}">location.replace({target})</script>"#
        ));
    }
    out.finish()
}
