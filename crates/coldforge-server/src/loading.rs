//! `loading.rs`: what a folder shows while its page is still rendering.
//!
//! The generated handler renders the page (and any layouts below the `loading.rs` folder)
//! together with the layouts down to that folder, every `metadata()` and the loading view. Once
//! the layouts and metadata are done, [`finish_loading_page`] decides:
//!
//! - The page is done already, or something before it failed: the page is answered as any
//!   other, with its own status, redirects and error pages. A loading view still rendering is
//!   dropped: a slow one never holds up a page that is ready.
//! - Otherwise, once the loading view is done too, the layouts are sent with the loading view
//!   where the page goes, and the page follows in the same response as an `<Await>` block. A
//!   page that finishes before the loading view does is sent as it is. The status is `200` by then, so a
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

/// What the handler renders before deciding: the layouts down to the `loading.rs` folder and
/// every segment's metadata by position.
#[doc(hidden)]
pub type Shell = (
    Vec<Result<View, Response>>,
    Vec<(usize, Result<Metadata, Response>)>,
);

/// Answer a page under a `loading.rs`: the page itself when it is ready, or its layouts with the
/// loading view first and the page after.
///
/// `shell` renders the layouts down to the `loading.rs` folder and every metadata, `loading`
/// the loading view, and `inner` the rest of the page. The other arguments are
/// [`finish_page`]'s.
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub async fn finish_loading_page<S, L, F, Fut>(
    shell: S,
    loading: L,
    inner: Rendering,
    fallbacks: &'static [Fallbacks],
    boundary_layouts: &'static [usize],
    form: &FormContext,
    render_boundary: F,
) -> Response
where
    S: Future<Output = Shell>,
    L: Future<Output = Result<View, Response>>,
    F: FnOnce(usize, PageError) -> Fut + Send + 'static,
    Fut: Future<Output = Result<(View, Metadata), Response>> + Send + 'static,
{
    let Rendering(mut inner) = inner;
    let capturing = form.capturing();
    let mut done = None;
    let mut shell = std::pin::pin!(shell);
    let mut shell_done: Option<Shell> = None;
    // Boxed, so dropping it below stops it there and then.
    let mut loading = Box::pin(loading);
    let mut loading_done = None;
    // All three run together. Once the shell is done, the page goes as soon as it is ready, or
    // with the loading view in its place as soon as that is.
    poll_fn(|cx| {
        if done.is_none()
            && let Poll::Ready(segments) = inner.as_mut().poll(cx)
        {
            done = Some(segments);
        }
        if shell_done.is_none()
            && let Poll::Ready(shell) = shell.as_mut().poll(cx)
        {
            shell_done = Some(shell);
        }
        if loading_done.is_none()
            && let Poll::Ready(view) = loading.as_mut().poll(cx)
        {
            loading_done = Some(view);
        }
        match &shell_done {
            Some((outer, metadata))
                if done.is_some()
                    || capturing
                    || failed(outer, metadata)
                    || loading_done.is_some() =>
            {
                Poll::Ready(())
            }
            _ => Poll::Pending,
        }
    })
    .await;
    // Not needed any more, or done: a loading view still rendering stops here.
    drop(loading);

    let Some((outer, metadata)) = shell_done else {
        unreachable!("the shell is done")
    };
    let failed_early = failed(&outer, &metadata);
    let loading = match (loading_done, done) {
        (Some(Ok(view)), None) if !failed_early && !capturing => view,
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

/// Whether a layout or a metadata failed before anything was sent.
fn failed(
    outer: &[Result<View, Response>],
    metadata: &[(usize, Result<Metadata, Response>)],
) -> bool {
    outer.iter().any(Result::is_err) || metadata.iter().any(|(_, result)| result.is_err())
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use axum::http::{Request, StatusCode};
    use axum::response::IntoResponse;
    use tokio::time::Instant;

    use super::*;

    fn html(markup: &str) -> View {
        let mut out = HtmlWriter::new();
        out.raw(markup);
        out.finish()
    }

    /// Sets its flag when the future holding it is dropped.
    struct Dropped(Arc<AtomicBool>);

    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    /// Answer a page that takes `page_ms`, under a loading view that takes `loading_ms`. Returns
    /// the body, how long the answer took to start, and whether the loading view was stopped
    /// before it finished.
    async fn answer(page_ms: u64, loading_ms: u64) -> (String, Duration, bool) {
        // With a nonce, as a real request has, so the page can stream.
        let (parts, ()) = Request::get("/report")
            .extension(crate::CspNonce::generate().unwrap())
            .body(())
            .unwrap()
            .into_parts();
        let form = FormContext::from_parts(&parts);
        let stopped = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let loading = {
            let guard = Dropped(Arc::clone(&stopped));
            let finished = Arc::clone(&finished);
            async move {
                let _guard = guard;
                tokio::time::sleep(Duration::from_millis(loading_ms)).await;
                finished.store(true, Ordering::SeqCst);
                Ok(html("<p>loading</p>"))
            }
        };
        let inner = Rendering::new(async move {
            if page_ms > 0 {
                tokio::time::sleep(Duration::from_millis(page_ms)).await;
            }
            vec![Ok(html("<p>the page</p>"))]
        });
        let shell = async { (Vec::new(), Vec::new()) };
        let start = Instant::now();
        let response = finish_loading_page(shell, loading, inner, &[], &[], &form, |_, _| async {
            Err(StatusCode::INTERNAL_SERVER_ERROR.into_response())
        })
        .await;
        let took = start.elapsed();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let stopped_early = stopped.load(Ordering::SeqCst) && !finished.load(Ordering::SeqCst);
        (
            String::from_utf8(body.to_vec()).unwrap(),
            took,
            stopped_early,
        )
    }

    #[tokio::test(start_paused = true)]
    async fn a_ready_page_does_not_wait_for_a_slow_loading_view() {
        let (body, took, stopped) = answer(0, 300).await;
        assert!(took < Duration::from_millis(300), "waited {took:?}");
        assert!(stopped, "the unused loading view kept running");
        assert!(body.contains("<p>the page</p>"), "{body}");
        assert!(!body.contains("loading"), "{body}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_done_before_its_loading_view_is_sent_as_it_is() {
        let (body, took, stopped) = answer(50, 300).await;
        assert!(took < Duration::from_millis(300), "waited {took:?}");
        assert!(stopped);
        assert!(body.contains("<p>the page</p>"), "{body}");
        assert!(!body.contains("loading"), "{body}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_page_shows_its_loading_view_first() {
        let (body, took, stopped) = answer(300, 10).await;
        assert!(took < Duration::from_millis(300), "waited {took:?}");
        assert!(!stopped);
        let loading = body.find("<p>loading</p>").expect("no loading view");
        let page = body.find("<p>the page</p>").expect("no page");
        assert!(loading < page, "{body}");
    }
}
