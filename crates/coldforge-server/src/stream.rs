//! Pages with `<Await>` blocks: the page first, then each block as it resolves.
//!
//! The first chunk is the page up to its closing `</body>`, every block written as a placeholder
//! around its fallback, plus the swap function. Each block follows as
//! `<template id="cf-r{id}">...</template><script>__cf_swap(id)</script>`, which moves it into
//! the placeholder. The closing `</body></html>` comes last.
//!
//! The swap script needs the response's CSP nonce. Without one (the system had no randomness),
//! the page is sent whole once every block has resolved.

use std::collections::HashMap;
use std::convert::Infallible;
use std::panic::AssertUnwindSafe;

use axum::body::Body;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use std::task::{Context, Poll, Waker};

use coldforge_view::{Pending, View, ViewFuture, escape};
use futures_util::FutureExt;
use futures_util::future::{AbortHandle, Abortable, BoxFuture};
use futures_util::stream::{FuturesUnordered, StreamExt};
use tokio::time::Instant;

use crate::FormContext;

/// The swap function, defined once per streamed page.
const SWAP: &str = include_str!("swap.js");

/// The islands that a page needs, and whether its `<head>` already loads their script.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Islands {
    /// The islands script, when the app has islands.
    pub(crate) script: Option<&'static str>,
    /// The page's `<head>` loads the script.
    pub(crate) in_head: bool,
    /// The page outside its blocks renders an island.
    pub(crate) in_page: bool,
}

/// Answer with `view`, whose `<Await>` blocks follow as they resolve.
pub(crate) fn respond(view: View, form: &FormContext, islands: Islands) -> Response {
    let dev = cfg!(debug_assertions) && !form.is_production();
    // The page cache keeps the page whole, with a mark where each visitor's form fields go.
    if form.capturing() {
        let fields = crate::cache::FIELDS_MARK.to_owned();
        let nonce = form.nonce().map(str::to_owned);
        let mut response = Body::from_stream(futures_util::stream::once(whole(
            view, fields, islands, dev, nonce,
        )))
        .into_response();
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        );
        return response;
    }
    let fields = if view.has_form_fields() || view.has_awaits() {
        form.hidden_fields()
    } else {
        String::new()
    };
    let body = match form.nonce() {
        Some(nonce) => Body::from_stream(blocks(
            view,
            Streaming {
                fields,
                nonce: nonce.to_owned(),
                islands,
                dev,
                deadline: form.deadline(),
            },
        )),
        None => Body::from_stream(futures_util::stream::once(whole(
            view, fields, islands, dev, None,
        ))),
    };
    let mut response = body.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    // A block may hold a form, whose CSRF token must never reach a shared cache. Not compressing
    // (`private` turns it off) keeps each block from waiting in the encoder's buffer.
    headers.insert(header::CACHE_CONTROL, crate::http::PRIVATE_NO_STORE);
    // nginx buffers proxied responses unless told not to.
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    if let Some(cookie) = form.set_cookie() {
        headers.append(header::SET_COOKIE, cookie);
    }
    response
}

/// The page with every block in place, for a response that cannot stream.
async fn whole(
    view: View,
    fields: String,
    islands: Islands,
    dev: bool,
    nonce: Option<String>,
) -> Result<String, Infallible> {
    let view = view.resolve().await;
    let needs_script = view.has_islands() && !islands.in_head;
    let mut html = view.into_html_with_form_fields(&fields);
    let tail = split_tail(&mut html);
    if needs_script && let Some(src) = islands.script {
        html.push_str(&module_script(src));
    }
    html.push_str(&tail);
    if dev {
        crate::dev::inject(&mut html, nonce.as_deref());
    }
    Ok(html)
}

struct Streaming {
    fields: String,
    nonce: String,
    islands: Islands,
    dev: bool,
    deadline: Option<Instant>,
}

/// A running block: its id and view (`None` if it panicked), or `None` once it was cancelled.
type Block = BoxFuture<'static, Option<(u32, Option<View>)>>;

enum Step {
    Shell(String),
    Blocks,
    Tail(String),
    Done,
}

struct State {
    step: Step,
    running: FuturesUnordered<Block>,
    /// Each running block's handle, and the block whose fallback holds it.
    handles: HashMap<u32, (AbortHandle, Option<u32>)>,
    next_id: u32,
    needs_script: bool,
    /// The closing `</body></html>`, sent last.
    tail: String,
    page: Streaming,
}

fn blocks(
    view: View,
    page: Streaming,
) -> impl futures_util::Stream<Item = Result<String, Infallible>> + Send + 'static {
    let mut pending = Vec::new();
    let mut next_id = 0;
    let mut islands_ready = false;
    let mut shell =
        view.into_streaming_html_with(&page.fields, &mut next_id, &mut pending, &mut |future| {
            ready_now(future, &mut islands_ready)
        });
    if page.dev {
        crate::dev::inject(&mut shell, Some(&page.nonce));
    }
    let tail = split_tail(&mut shell);
    shell.push_str(&script(&page.nonce, SWAP.trim_end()));
    let mut state = State {
        step: Step::Shell(shell),
        running: FuturesUnordered::new(),
        handles: HashMap::new(),
        next_id,
        needs_script: (page.islands.in_page || islands_ready) && !page.islands.in_head,
        tail,
        page,
    };
    state.start(pending);
    futures_util::stream::unfold(state, |mut state| async move {
        loop {
            match std::mem::replace(&mut state.step, Step::Done) {
                Step::Shell(shell) => {
                    state.step = Step::Blocks;
                    return Some((Ok(shell), state));
                }
                Step::Blocks => {
                    let next = match state.page.deadline {
                        Some(deadline) => {
                            tokio::time::timeout_at(deadline, state.running.next()).await
                        }
                        None => Ok(state.running.next().await),
                    };
                    match next {
                        Ok(Some(Some((id, view)))) => {
                            state.step = Step::Blocks;
                            let chunk = state.block(id, view);
                            return Some((Ok(chunk), state));
                        }
                        // A block in a fallback that was replaced: nothing to send.
                        Ok(Some(None)) => {
                            state.step = Step::Blocks;
                            continue;
                        }
                        Ok(None) => {}
                        Err(_) => {
                            tracing::warn!(
                                blocks = state.running.len(),
                                "the request deadline passed before every <Await> block resolved; \
                                 their fallbacks stay"
                            );
                            state.running.clear();
                        }
                    }
                    state.step = Step::Tail(std::mem::take(&mut state.tail));
                }
                Step::Tail(end) => {
                    let mut chunk = String::new();
                    if state.needs_script
                        && let Some(src) = state.page.islands.script
                    {
                        chunk.push_str(&module_script(src));
                    }
                    chunk.push_str(&end);
                    state.step = Step::Done;
                    return Some((Ok(chunk), state));
                }
                Step::Done => return None,
            }
        }
    })
}

impl State {
    /// Run `pending` blocks, each cancellable.
    fn start(&mut self, pending: Vec<Pending>) {
        for Pending { id, future, inside } in pending {
            let (handle, registration) = AbortHandle::new_pair();
            self.handles.insert(id, (handle, inside));
            self.running.push(Box::pin(
                Abortable::new(run(id, future), registration).map(Result::ok),
            ));
        }
    }

    /// Block `id` replaced its fallback: the blocks inside that fallback, and inside theirs, are
    /// gone from the page, so stop them rather than wait for them.
    fn replaced(&mut self, id: u32) {
        self.handles.remove(&id);
        let mut gone = vec![id];
        while let Some(parent) = gone.pop() {
            let inside: Vec<u32> = self
                .handles
                .iter()
                .filter(|(_, (_, inside))| *inside == Some(parent))
                .map(|(&child, _)| child)
                .collect();
            for child in inside {
                if let Some((handle, _)) = self.handles.remove(&child) {
                    handle.abort();
                }
                gone.push(child);
            }
        }
    }

    /// The chunk for block `id`: its HTML in a `<template>` and the call that swaps it in. A
    /// block that panicked is swapped for nothing.
    fn block(&mut self, id: u32, view: Option<View>) -> String {
        self.replaced(id);
        let mut html = String::new();
        if let Some(view) = view {
            let mut islands = view.has_islands();
            let mut pending = Vec::new();
            html = view.into_streaming_html_with(
                &self.page.fields,
                &mut self.next_id,
                &mut pending,
                &mut |future| ready_now(future, &mut islands),
            );
            if islands && !self.page.islands.in_head {
                self.needs_script = true;
            }
            self.start(pending);
        }
        format!(
            r#"<template id="cf-r{id}">{html}</template>{}"#,
            script(&self.page.nonce, &format!("__cf_swap({id})"))
        )
    }
}

/// A block whose future is already done (its data was cached, say) is written in place, so the
/// visitor never sees its fallback. A future that panics on this first try renders nothing.
/// `islands` is set when the view written in place renders an island, which needs the script.
fn ready_now(future: &mut ViewFuture, islands: &mut bool) -> Option<View> {
    let mut cx = Context::from_waker(Waker::noop());
    match std::panic::catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(&mut cx))) {
        Ok(Poll::Ready(view)) => {
            *islands |= view.has_islands();
            Some(view)
        }
        Ok(Poll::Pending) => None,
        Err(_) => {
            tracing::error!("an <Await> block panicked; it renders nothing");
            Some(View::empty())
        }
    }
}

/// Run a block, catching a panic so the rest of the page still arrives.
async fn run(id: u32, future: ViewFuture) -> (u32, Option<View>) {
    match AssertUnwindSafe(future).catch_unwind().await {
        Ok(view) => (id, Some(view)),
        Err(_) => {
            tracing::error!(block = id, "an <Await> block panicked; it renders nothing");
            (id, None)
        }
    }
}

/// Take the closing `</body>` (and whatever follows it) off `html`, to send last.
fn split_tail(html: &mut String) -> String {
    match html.to_ascii_lowercase().rfind("</body") {
        Some(index) => html.split_off(index),
        None => String::new(),
    }
}

fn script(nonce: &str, code: &str) -> String {
    // The nonce is base64url, so it needs no escaping inside the attribute.
    format!(r#"<script nonce="{nonce}">{code}</script>"#)
}

fn module_script(src: &str) -> String {
    format!(r#"<script type="module" src="{}"></script>"#, escape(src))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use axum::http::Request;
    use coldforge_view::{AwaitProps, HtmlWriter};

    use super::*;
    use crate::{CspNonce, IslandsScript};

    fn html(markup: &str) -> View {
        let mut out = HtmlWriter::new();
        out.raw(markup);
        out.finish()
    }

    fn awaiting(future: impl Future<Output = View> + Send + 'static, fallback: &str) -> View {
        coldforge_view::Await(
            AwaitProps::__cf_builder()
                .future(future)
                .children(html(fallback))
                .__cf_build(),
        )
    }

    async fn after(ms: u64, view: View) -> View {
        tokio::time::sleep(Duration::from_millis(ms)).await;
        view
    }

    fn document(blocks: Vec<View>) -> View {
        let mut out = HtmlWriter::new();
        out.raw("<html><body><main>");
        for block in blocks {
            out.view(block);
        }
        out.raw("</main></body></html>");
        out.finish()
    }

    struct Request_ {
        nonce: Option<CspNonce>,
        deadline: Option<Instant>,
        islands: bool,
    }

    fn context(request: Request_) -> (FormContext, Option<String>) {
        let mut builder = Request::get("/rooms");
        let nonce = request.nonce.clone();
        if let Some(nonce) = request.nonce {
            builder = builder.extension(nonce);
        }
        if let Some(deadline) = request.deadline {
            builder = builder.extension(crate::http::Deadline(deadline));
        }
        if request.islands {
            builder = builder.extension(IslandsScript("/_cf/islands.js"));
        }
        let (parts, ()) = builder.body(()).unwrap().into_parts();
        (
            FormContext::from_parts(&parts),
            nonce.map(|n| n.as_str().to_owned()),
        )
    }

    fn streaming() -> (FormContext, String) {
        let (form, nonce) = context(Request_ {
            nonce: CspNonce::generate(),
            deadline: None,
            islands: false,
        });
        (form, nonce.unwrap())
    }

    const NO_ISLANDS: Islands = Islands {
        script: None,
        in_head: false,
        in_page: false,
    };

    async fn chunks(response: Response) -> Vec<String> {
        let mut stream = response.into_body().into_data_stream();
        let mut chunks = Vec::new();
        while let Some(chunk) = stream.next().await {
            chunks.push(String::from_utf8(chunk.unwrap().to_vec()).unwrap());
        }
        chunks
    }

    #[tokio::test(start_paused = true)]
    async fn blocks_arrive_in_the_order_they_resolve() {
        let (form, nonce) = streaming();
        let view = document(vec![
            awaiting(after(200, html("<p>slow</p>")), "<i>a</i>"),
            awaiting(after(100, html("<p>fast</p>")), "<i>b</i>"),
        ]);
        let response = respond(view, &form, NO_ISLANDS);
        let headers = response.headers();
        assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
        assert_eq!(headers["x-accel-buffering"], "no");
        assert_eq!(headers[header::CONTENT_TYPE], "text/html; charset=utf-8");
        let chunks = chunks(response).await;
        assert_eq!(chunks.len(), 4, "{chunks:#?}");
        assert!(chunks[0].starts_with(
            r#"<html><body><main><template id="cf-a0"></template><i>a</i><!--/cf-a0--><template id="cf-a1"></template><i>b</i><!--/cf-a1--></main>"#
        ));
        assert!(chunks[0].contains(&format!(r#"<script nonce="{nonce}">function __cf_swap"#)));
        assert!(!chunks[0].contains("</body>"));
        assert_eq!(
            chunks[1],
            format!(
                r#"<template id="cf-r1"><p>fast</p></template><script nonce="{nonce}">__cf_swap(1)</script>"#
            )
        );
        assert!(chunks[2].starts_with(r#"<template id="cf-r0"><p>slow</p></template>"#));
        assert_eq!(chunks[3], "</body></html>");
    }

    #[tokio::test(start_paused = true)]
    async fn a_block_inside_a_block_streams_too() {
        let (form, _) = streaming();
        let inner = awaiting(after(50, html("inner")), "wait inner");
        let outer = awaiting(after(10, document(vec![inner])), "wait outer");
        let chunks = chunks(respond(document(vec![outer]), &form, NO_ISLANDS)).await;
        assert_eq!(chunks.len(), 4, "{chunks:#?}");
        assert!(chunks[1].starts_with(r#"<template id="cf-r0"><html><body><main><template id="cf-a1"></template>wait inner<!--/cf-a1-->"#));
        assert!(chunks[2].starts_with(r#"<template id="cf-r1">inner</template>"#));
    }

    #[tokio::test]
    async fn a_block_already_done_is_written_in_place() {
        let (form, _) = streaming();
        let view = document(vec![
            awaiting(async { html("<p>cached</p>") }, "wait"),
            awaiting(
                async {
                    if true {
                        panic!("boom");
                    }
                    html("never")
                },
                "wait",
            ),
        ]);
        let chunks = chunks(respond(view, &form, NO_ISLANDS)).await;
        assert!(
            chunks[0].starts_with("<html><body><main><p>cached</p></main>"),
            "{}",
            chunks[0]
        );
        assert_eq!(chunks[1], "</body></html>");
    }

    #[tokio::test]
    async fn a_panicking_block_is_swapped_for_nothing() {
        let (form, _) = streaming();
        let view = document(vec![awaiting(
            async {
                tokio::task::yield_now().await;
                if true {
                    panic!("boom");
                }
                html("never")
            },
            "wait",
        )]);
        let chunks = chunks(respond(view, &form, NO_ISLANDS)).await;
        assert!(chunks[1].starts_with(r#"<template id="cf-r0"></template>"#));
        assert_eq!(chunks.last().unwrap(), "</body></html>");
    }

    #[tokio::test(start_paused = true)]
    async fn the_deadline_ends_the_page_with_fallbacks_left() {
        let (form, _) = context(Request_ {
            nonce: CspNonce::generate(),
            deadline: Some(Instant::now() + Duration::from_secs(1)),
            islands: false,
        });
        let view = document(vec![
            awaiting(after(10, html("quick")), "q"),
            awaiting(after(60_000, html("never")), "still waiting"),
        ]);
        let chunks = chunks(respond(view, &form, NO_ISLANDS)).await;
        assert_eq!(chunks.len(), 3, "{chunks:#?}");
        assert!(chunks[0].contains("still waiting"));
        assert!(chunks[1].contains("quick"));
        assert_eq!(chunks[2], "</body></html>");
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_nonce_the_page_is_sent_whole() {
        let (form, _) = context(Request_ {
            nonce: None,
            deadline: None,
            islands: false,
        });
        let view = document(vec![
            awaiting(after(200, html("<p>a</p>")), "1"),
            awaiting(after(100, html("<p>b</p>")), "2"),
        ]);
        let chunks = chunks(respond(view, &form, NO_ISLANDS)).await;
        assert_eq!(
            chunks,
            ["<html><body><main><p>a</p><p>b</p></main></body></html>"]
        );
    }

    #[tokio::test]
    async fn a_form_in_a_block_gets_its_fields_and_a_first_visit_its_cookie() {
        let (form, _) = streaming();
        let block = {
            let mut out = HtmlWriter::new();
            out.raw("<form>");
            out.form_fields();
            out.raw("</form>");
            out.finish()
        };
        let response = respond(
            document(vec![awaiting(after(0, block), "wait")]),
            &form,
            NO_ISLANDS,
        );
        assert!(response.headers().contains_key(header::SET_COOKIE));
        let chunks = chunks(response).await;
        assert!(
            chunks[1].contains(r#"<input type="hidden" name="_cf_csrf""#),
            "{}",
            chunks[1]
        );
        assert!(chunks[1].contains(r#"value="/rooms""#));
    }

    #[tokio::test]
    async fn an_island_in_a_block_loads_the_islands_script_at_the_end() {
        let (form, _) = context(Request_ {
            nonce: CspNonce::generate(),
            deadline: None,
            islands: true,
        });
        let island = {
            let mut out = HtmlWriter::new();
            out.islands();
            out.raw("<cf-island></cf-island>");
            out.finish()
        };
        let islands = Islands {
            script: form.islands_script(),
            in_head: false,
            in_page: false,
        };
        let sent = chunks(respond(
            document(vec![awaiting(after(1, island), "wait")]),
            &form,
            islands,
        ))
        .await;
        assert_eq!(
            sent.last().unwrap(),
            r#"<script type="module" src="/_cf/islands.js"></script></body></html>"#
        );

        // Loaded by the head already: not again.
        let (form, _) = streaming();
        let loaded = Islands {
            script: Some("/_cf/islands.js"),
            in_head: true,
            in_page: true,
        };
        let island = {
            let mut out = HtmlWriter::new();
            out.islands();
            out.finish()
        };
        let chunks = chunks(respond(
            document(vec![awaiting(after(1, island), "wait")]),
            &form,
            loaded,
        ))
        .await;
        assert_eq!(chunks.last().unwrap(), "</body></html>");
    }

    fn island_view() -> View {
        let mut out = HtmlWriter::new();
        out.islands();
        out.raw("<cf-island></cf-island>");
        out.finish()
    }

    #[tokio::test]
    async fn an_island_in_a_block_loads_the_script_whether_or_not_the_block_waited() {
        let islands = Islands {
            script: Some("/_cf/islands.js"),
            in_head: false,
            in_page: false,
        };
        // Ready on the first poll (its data was cached), or after a wait: the same page.
        for waits in [false, true] {
            let (form, _) = streaming();
            let block = if waits {
                awaiting(after(0, island_view()), "wait")
            } else {
                awaiting(async { island_view() }, "wait")
            };
            let sent = chunks(respond(document(vec![block]), &form, islands)).await;
            assert!(
                sent.concat().contains("<cf-island></cf-island>"),
                "waits: {waits}: {sent:#?}"
            );
            assert_eq!(
                sent.last().unwrap(),
                r#"<script type="module" src="/_cf/islands.js"></script></body></html>"#,
                "waits: {waits}"
            );
        }
        // A ready block inside a block that waited counts too.
        let (form, _) = streaming();
        let inner = awaiting(async { island_view() }, "inner");
        let outer = awaiting(after(0, document(vec![inner])), "outer");
        let sent = chunks(respond(document(vec![outer]), &form, islands)).await;
        assert!(sent.last().unwrap().starts_with("<script type=\"module\""));
    }

    #[tokio::test(start_paused = true)]
    async fn a_block_in_a_replaced_fallback_is_stopped() {
        let (form, nonce) = streaming();
        // The outer block's fallback is a spinner with a block of its own that never ends; the
        // outer block's own result holds a block that does.
        let spinner = awaiting(std::future::pending::<View>(), "<i>spinner</i>");
        let real = awaiting(after(20, html("<p>details</p>")), "<i>details soon</i>");
        let outer = coldforge_view::Await(
            AwaitProps::__cf_builder()
                .future(after(10, document(vec![real])))
                .children(spinner)
                .__cf_build(),
        );
        let sent = tokio::time::timeout(
            Duration::from_secs(5),
            chunks(respond(document(vec![outer]), &form, NO_ISLANDS)),
        )
        .await
        .expect("the response waited for a block whose placeholder is gone");
        assert_eq!(sent.len(), 4, "{sent:#?}");
        assert!(sent[0].contains("<i>spinner</i>"));
        assert!(
            sent[1].starts_with(r#"<template id="cf-r0">"#),
            "{}",
            sent[1]
        );
        assert!(
            sent[2].starts_with(r#"<template id="cf-r2"><p>details</p></template>"#),
            "{}",
            sent[2]
        );
        assert!(!sent.concat().contains(&format!("{nonce}\">__cf_swap(1)")));
        assert_eq!(sent[3], "</body></html>");
    }

    fn panicking_page() -> View {
        document(vec![
            html("<h1>page</h1>"),
            awaiting(
                async {
                    tokio::task::yield_now().await;
                    if true {
                        panic!("a block failed on purpose");
                    }
                    html("never")
                },
                "1",
            ),
            awaiting(after(1, html("<p>sibling</p>")), "2"),
        ])
    }

    #[tokio::test]
    async fn a_panicking_block_renders_nothing_when_the_page_is_sent_whole() {
        // Without a nonce, and for the page cache: both render the page whole.
        let (no_nonce, _) = context(Request_ {
            nonce: None,
            deadline: None,
            islands: false,
        });
        let sent = chunks(respond(panicking_page(), &no_nonce, NO_ISLANDS)).await;
        assert_eq!(
            sent,
            ["<html><body><main><h1>page</h1><p>sibling</p></main></body></html>"]
        );

        let mut builder = Request::get("/rooms");
        builder = builder.extension(crate::cache::Capture);
        let (parts, ()) = builder.body(()).unwrap().into_parts();
        let capturing = FormContext::from_parts(&parts);
        let response = respond(panicking_page(), &capturing, NO_ISLANDS);
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let sent = chunks(response).await;
        assert_eq!(
            sent,
            ["<html><body><main><h1>page</h1><p>sibling</p></main></body></html>"]
        );
    }
}
