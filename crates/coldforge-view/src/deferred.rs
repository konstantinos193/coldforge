//! `<Await>`: part of a view that renders when a future resolves.
//!
//! A page's layouts, the page itself and its `metadata()` all finish before anything is sent, so
//! the status, the headers and `<Head />` are known when the first byte goes out. An `<Await>`
//! block is the one thing that does not hold the page up: the server sends the page with the
//! block's fallback in its place, then sends the block when its future resolves, and a small
//! script puts it where the fallback was. Blocks arrive in the order they resolve, not the order
//! they appear in.

use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::Poll;

use crate::{HtmlWriter, IslandKind, Render, Segment, View};

/// A future that renders a view, boxed so a [`View`] can hold it.
pub type ViewFuture = Pin<Box<dyn Future<Output = View> + Send + 'static>>;

/// An `<Await>` block inside a view: the future, until someone takes it, and the fallback.
///
/// Clones share the future, so a view rendered twice (as `{children}` is) still runs it once: the
/// first renderer to take it streams it, any other shows the fallback.
#[derive(Clone)]
pub(crate) struct Deferred {
    future: Arc<Mutex<Option<ViewFuture>>>,
    pub(crate) fallback: View,
}

impl Deferred {
    pub(crate) fn new(future: ViewFuture, fallback: View) -> Self {
        Self {
            future: Arc::new(Mutex::new(Some(future))),
            fallback,
        }
    }

    /// The future, if nobody has taken it yet.
    pub(crate) fn take(&self) -> Option<ViewFuture> {
        self.future
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

impl PartialEq for Deferred {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.future, &other.future)
    }
}

impl Eq for Deferred {}

/// Which kinds of island some markup holds, so the page can load the scripts that start them.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IslandKinds {
    /// Rust islands (`#[island]`).
    pub wasm: bool,
    /// npm components (`<JsIsland>`).
    pub js: bool,
    /// `<Live>` blocks.
    pub live: bool,
}

impl IslandKinds {
    fn add(&mut self, kind: IslandKind) {
        match kind {
            IslandKind::Wasm => self.wasm = true,
            IslandKind::Js => self.js = true,
            IslandKind::Live => self.live = true,
        }
    }
}

/// A block the server still has to send: the id its placeholder was written with, and the
/// future that renders it.
#[doc(hidden)]
pub struct Pending {
    /// The placeholder is `<template id="cf-a{id}">`; the block is sent as `cf-r{id}`.
    pub id: u32,
    /// Renders the block.
    pub future: ViewFuture,
    /// The block whose fallback holds this one's placeholder, if any. When that block is
    /// swapped in, the fallback is gone and this block is no longer wanted.
    pub inside: Option<u32>,
    /// The islands in this block's fallback, which need their script if the fallback stays.
    /// Those in the fallbacks of blocks inside it are in those blocks' own records.
    pub islands: IslandKinds,
}

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pending")
            .field("id", &self.id)
            .field("inside", &self.inside)
            .finish_non_exhaustive()
    }
}

impl View {
    /// Whether this view holds an `<Await>` block.
    #[doc(hidden)]
    #[must_use]
    pub fn has_awaits(&self) -> bool {
        self.segments.iter().any(|s| matches!(s, Segment::Await(_)))
    }

    /// The islands this view shows when no `<Await>` block of it resolves: its own, and those in
    /// the blocks' fallbacks.
    #[doc(hidden)]
    #[must_use]
    pub fn islands_with_fallbacks(&self) -> IslandKinds {
        let mut found = IslandKinds::default();
        self.note_islands(&mut found);
        found
    }

    fn note_islands(&self, found: &mut IslandKinds) {
        for segment in &self.segments {
            match segment {
                Segment::Islands(kind) => found.add(*kind),
                Segment::Await(deferred) => deferred.fallback.note_islands(found),
                Segment::Html(_) | Segment::Slot | Segment::FormFields | Segment::Head => {}
            }
        }
    }

    /// The HTML to send first, with `fields` wherever a form asked for its hidden fields, and
    /// each `<Await>` block written as a placeholder around its fallback:
    /// `<template id="cf-a{id}"></template>fallback<!--/cf-a{id}-->`.
    ///
    /// Ids are taken from `next_id`, and every block is added to `pending`. Slots, heads and
    /// island records render nothing, as in [`View::into_html`].
    #[doc(hidden)]
    pub fn into_streaming_html(
        self,
        fields: &str,
        next_id: &mut u32,
        pending: &mut Vec<Pending>,
    ) -> String {
        let mut islands = IslandKinds::default();
        self.into_streaming_html_with(fields, next_id, pending, &mut islands, &mut |_| None)
    }

    /// Like [`into_streaming_html`](Self::into_streaming_html), but each block is first offered
    /// to `ready`: when it returns a view (the future was already done), that view is written in
    /// place of the block, with no placeholder and no fallback.
    ///
    /// `islands` notes the kinds of island in the markup that stays; those in a block's fallback
    /// are in its [`Pending`] record, as the block usually replaces them.
    #[doc(hidden)]
    pub fn into_streaming_html_with(
        self,
        fields: &str,
        next_id: &mut u32,
        pending: &mut Vec<Pending>,
        islands: &mut IslandKinds,
        ready: &mut dyn FnMut(&mut ViewFuture) -> Option<View>,
    ) -> String {
        let mut html = String::new();
        self.write_streaming(&mut Streaming {
            html: &mut html,
            fields,
            next_id,
            pending,
            islands,
            ready,
            fallback_of: None,
        });
        html
    }

    fn write_streaming(self, out: &mut Streaming<'_>) {
        for segment in self.segments {
            match segment {
                Segment::Html(part) => out.html.push_str(&part),
                Segment::FormFields => out.html.push_str(out.fields),
                Segment::Slot | Segment::Head => {}
                Segment::Islands(kind) => out.islands.add(kind),
                Segment::Await(deferred) => match deferred.take() {
                    Some(mut future) => {
                        if let Some(view) = (out.ready)(&mut future) {
                            view.write_streaming(out);
                            continue;
                        }
                        let id = *out.next_id;
                        *out.next_id += 1;
                        out.html
                            .push_str(&format!(r#"<template id="cf-a{id}"></template>"#));
                        let inside = out.fallback_of.replace(id);
                        let around = std::mem::take(out.islands);
                        deferred.fallback.write_streaming(out);
                        let islands = std::mem::replace(out.islands, around);
                        out.fallback_of = inside;
                        out.html.push_str(&format!("<!--/cf-a{id}-->"));
                        out.pending.push(Pending {
                            id,
                            future,
                            inside,
                            islands,
                        });
                    }
                    None => deferred.fallback.write_streaming(out),
                },
            }
        }
    }

    /// The view in document order for in-order streaming: HTML (with `fields` where a form asked
    /// for them), and each `<Await>` block as its future and fallback. Blocks inside blocks stay
    /// inside their block's view. `islands` notes the kinds of island in the HTML parts.
    #[doc(hidden)]
    pub fn into_in_order_parts(self, fields: &str, islands: &mut IslandKinds) -> Vec<InOrderPart> {
        let mut parts = Vec::new();
        let mut html = String::new();
        for segment in self.segments {
            match segment {
                Segment::Html(part) => html.push_str(&part),
                Segment::FormFields => html.push_str(fields),
                Segment::Slot | Segment::Head => {}
                Segment::Islands(kind) => islands.add(kind),
                Segment::Await(deferred) => match deferred.take() {
                    Some(future) => {
                        parts.push(InOrderPart::Html(std::mem::take(&mut html)));
                        parts.push(InOrderPart::Block {
                            future,
                            fallback: deferred.fallback,
                        });
                    }
                    None => {
                        deferred.fallback.note_islands(islands);
                        html.push_str(&deferred.fallback.into_html_with_form_fields(fields));
                    }
                },
            }
        }
        parts.push(InOrderPart::Html(html));
        parts.retain(|part| !matches!(part, InOrderPart::Html(html) if html.is_empty()));
        parts
    }

    /// This view with every `<Await>` block rendered in place: all their futures run
    /// concurrently, and blocks inside blocks are waited for too. For responses that cannot
    /// stream. A block whose future panics renders nothing, as when streaming; the panic is
    /// reported by the panic hook.
    pub async fn resolve(self) -> View {
        let mut view = self;
        while view.has_awaits() {
            let mut futures = Vec::new();
            let mut parts = Vec::with_capacity(view.segments.len());
            for segment in view.segments {
                match segment {
                    Segment::Await(deferred) => match deferred.take() {
                        Some(future) => {
                            parts.push(Part::Result(futures.len()));
                            futures.push(future);
                        }
                        None => parts.push(Part::View(deferred.fallback)),
                    },
                    other => parts.push(Part::Segment(other)),
                }
            }
            let mut results = join_all(futures)
                .await
                .into_iter()
                .map(Some)
                .collect::<Vec<_>>();
            let mut out = HtmlWriter::new();
            for part in parts {
                match part {
                    Part::Segment(segment) => out.segment(segment),
                    Part::View(fallback) => out.view(fallback),
                    Part::Result(i) => {
                        if let Some(result) = results.get_mut(i).and_then(Option::take) {
                            out.view(result);
                        }
                    }
                }
            }
            view = out.finish();
        }
        view
    }
}

/// One part of a view streamed in order (see [`View::into_in_order_parts`]).
#[doc(hidden)]
pub enum InOrderPart {
    /// Markup to send as it is.
    Html(String),
    /// An `<Await>` block: send its view where it stands, once the future resolves.
    Block {
        /// Renders the block.
        future: ViewFuture,
        /// What stands there if the block cannot be waited for.
        fallback: View,
    },
}

impl std::fmt::Debug for InOrderPart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Html(html) => f.debug_tuple("Html").field(html).finish(),
            Self::Block { .. } => f.write_str("Block"),
        }
    }
}

struct Streaming<'a> {
    html: &'a mut String,
    fields: &'a str,
    next_id: &'a mut u32,
    pending: &'a mut Vec<Pending>,
    /// The islands in the markup being written: the page's, or a fallback's.
    islands: &'a mut IslandKinds,
    ready: &'a mut dyn FnMut(&mut ViewFuture) -> Option<View>,
    /// The block whose fallback is being written.
    fallback_of: Option<u32>,
}

enum Part {
    Segment(Segment),
    View(View),
    Result(usize),
}

/// Run `futures` concurrently and collect their outputs in order. A future that panics gives
/// an empty view, and the others go on.
async fn join_all(futures: Vec<ViewFuture>) -> Vec<View> {
    let mut futures: Vec<Option<ViewFuture>> = futures.into_iter().map(Some).collect();
    let mut outputs: Vec<Option<View>> = futures.iter().map(|_| None).collect();
    poll_fn(|cx| {
        let mut done = true;
        for (future, output) in futures.iter_mut().zip(outputs.iter_mut()) {
            let Some(running) = future else { continue };
            let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                running.as_mut().poll(cx)
            }));
            match polled {
                Ok(Poll::Ready(view)) => {
                    *output = Some(view);
                    *future = None;
                }
                Ok(Poll::Pending) => done = false,
                Err(_) => {
                    *output = Some(View::empty());
                    *future = None;
                }
            }
        }
        if done { Poll::Ready(()) } else { Poll::Pending }
    })
    .await;
    outputs.into_iter().map(Option::unwrap_or_default).collect()
}

/// Render `future`'s output where this tag is, once it resolves, and `children` until then.
///
/// ```ignore
/// #[page]
/// async fn page(Path(id): Path<u32>, State(db): State<Db>) -> Result<View> {
///     let room = db.room(id).await?;
///     Ok(view! {
///         <h1>{room.name}</h1>
///         <Await future={availability(db.clone(), id)}>
///             <p>"Checking availability..."</p>
///         </Await>
///     })
/// }
///
/// async fn availability(db: Db, id: u32) -> View {
///     match db.free_nights(id).await {
///         Ok(nights) => view! { <p>{nights.len()} " nights free this month"</p> },
///         Err(_) => view! { <p>"Availability is unavailable right now."</p> },
///     }
/// }
/// ```
///
/// The page is sent as soon as its layouts, the page function and `metadata()` finish, with the
/// children (the fallback) in the block's place. The block follows in the same response when its
/// future resolves, and a small inline script, carrying the page's CSP nonce, swaps it in.
/// Blocks are sent in the order they resolve, and an `<Await>` inside a block works too.
///
/// - The future runs after the page function returns, so it must own what it uses
///   (`async move`, or an `async fn` taking owned values) and be `Send`. Its output is anything
///   that renders, usually a [`View`].
/// - Handle errors inside the future and render something for them: by the time it runs, the
///   status is sent and error pages can no longer take over. A future that panics leaves its
///   block empty, and the panic is logged.
/// - The status, headers and `<Head />` come from the page and its layouts: a block cannot
///   redirect, set cookies or change the title.
/// - A page holding a block is sent `Cache-Control: private, no-store`, uncompressed so each
///   block reaches the browser as soon as it is ready.
/// - The swap needs JavaScript. Without it, readers see the fallback. When a page has no CSP
///   nonce to give the script (randomness failed), the server waits for every block and sends
///   the complete page instead.
#[allow(non_snake_case)]
#[must_use]
pub fn Await(props: AwaitProps) -> View {
    let AwaitProps { future, children } = props;
    let mut out = HtmlWriter::new();
    out.segment(Segment::Await(Deferred::new(future, children)));
    out.finish()
}

/// Props for [`Await`].
#[non_exhaustive]
pub struct AwaitProps {
    /// Renders the block.
    pub future: ViewFuture,
    /// Shown until the block is ready.
    pub children: View,
}

impl std::fmt::Debug for AwaitProps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AwaitProps")
            .field("children", &self.children)
            .finish_non_exhaustive()
    }
}

/// A future `<Await>` can render: `Send`, `'static`, with an output that renders.
#[diagnostic::on_unimplemented(
    message = "`<Await>` needs `future={{...}}`: a `Send + 'static` future whose output renders",
    label = "this is not a `Send + 'static` future with a `Render` output",
    note = "pass an `async move {{ ... }}` block, or call an `async fn` that takes owned values"
)]
pub trait Awaitable {
    /// Box the future, rendering its output to a view.
    fn into_view_future(self) -> ViewFuture;
}

impl<F> Awaitable for F
where
    F: Future + Send + 'static,
    F::Output: Render,
{
    fn into_view_future(self) -> ViewFuture {
        Box::pin(async move {
            let value = self.await;
            let mut out = HtmlWriter::new();
            value.render(&mut out);
            out.finish()
        })
    }
}

#[doc(hidden)]
#[must_use]
pub struct AwaitPropsBuilder<F> {
    future: F,
    children: View,
}

impl AwaitProps {
    #[doc(hidden)]
    pub fn __cf_builder() -> AwaitPropsBuilder<()> {
        AwaitPropsBuilder {
            future: (),
            children: View::empty(),
        }
    }
}

impl<F> AwaitPropsBuilder<F> {
    /// The future whose output replaces the fallback.
    pub fn future<G>(self, future: G) -> AwaitPropsBuilder<G> {
        AwaitPropsBuilder {
            future,
            children: self.children,
        }
    }

    /// The fallback, shown until the future resolves.
    pub fn children(mut self, children: View) -> Self {
        self.children = children;
        self
    }

    #[doc(hidden)]
    pub fn __cf_build(self) -> AwaitProps
    where
        F: Awaitable,
    {
        AwaitProps {
            future: self.future.into_view_future(),
            children: self.children,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::{Context, Waker};

    use super::*;

    fn block_on<F: Future>(future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
                return value;
            }
        }
    }

    fn text(html: &str) -> View {
        let mut out = HtmlWriter::new();
        out.raw(html);
        out.finish()
    }

    fn awaiting(future: impl Future<Output = View> + Send + 'static, fallback: &str) -> View {
        Await(
            AwaitProps::__cf_builder()
                .future(future)
                .children(text(fallback))
                .__cf_build(),
        )
    }

    fn page(blocks: Vec<View>) -> View {
        let mut out = HtmlWriter::new();
        out.raw("<main>");
        for block in blocks {
            out.view(block);
        }
        out.raw("</main>");
        out.finish()
    }

    #[test]
    fn streaming_writes_a_placeholder_around_each_fallback() {
        let view = page(vec![
            awaiting(async { text("<p>a</p>") }, "<i>loading a</i>"),
            awaiting(async { text("<p>b</p>") }, "<i>loading b</i>"),
        ]);
        assert!(view.has_awaits());
        let mut next = 0;
        let mut pending = Vec::new();
        let html = view.into_streaming_html("", &mut next, &mut pending);
        assert_eq!(
            html,
            r#"<main><template id="cf-a0"></template><i>loading a</i><!--/cf-a0--><template id="cf-a1"></template><i>loading b</i><!--/cf-a1--></main>"#
        );
        assert_eq!(next, 2);
        let ids: Vec<_> = pending.iter().map(|p| p.id).collect();
        assert_eq!(ids, [0, 1]);
        let first = pending.remove(0);
        assert_eq!(block_on(first.future).into_html(), "<p>a</p>");
    }

    #[test]
    fn a_block_runs_once_even_when_its_view_is_cloned() {
        let view = awaiting(async { text("done") }, "wait");
        let copy = view.clone();
        assert_eq!(view, copy);
        let mut next = 0;
        let mut pending = Vec::new();
        let _ = view.into_streaming_html("", &mut next, &mut pending);
        assert_eq!(pending.len(), 1);
        // The future is taken: the copy shows its fallback, with no placeholder.
        let html = copy.into_streaming_html("", &mut next, &mut pending);
        assert_eq!(html, "wait");
        assert_eq!(pending.len(), 1);
    }

    #[test]
    fn a_block_that_is_ready_is_written_in_place() {
        let view = page(vec![
            awaiting(async { text("<p>cached</p>") }, "wait"),
            awaiting(std::future::pending(), "<i>slow</i>"),
        ]);
        let mut next = 0;
        let mut pending = Vec::new();
        let mut cx = Context::from_waker(Waker::noop());
        let html = view.into_streaming_html_with(
            "",
            &mut next,
            &mut pending,
            &mut IslandKinds::default(),
            &mut |future| match future.as_mut().poll(&mut cx) {
                Poll::Ready(view) => Some(view),
                Poll::Pending => None,
            },
        );
        assert_eq!(
            html,
            r#"<main><p>cached</p><template id="cf-a0"></template><i>slow</i><!--/cf-a0--></main>"#
        );
        assert_eq!(pending.len(), 1);
    }

    #[test]
    fn plain_html_shows_the_fallback() {
        let view = page(vec![awaiting(async { text("done") }, "wait")]);
        assert_eq!(view.into_html(), "<main>wait</main>");
    }

    #[test]
    fn resolve_runs_blocks_concurrently_and_in_place() {
        // The first block waits for the second: waiting for them one after the other would
        // never finish.
        let flag = Arc::new(AtomicBool::new(false));
        let waits = Arc::clone(&flag);
        let first = async move {
            poll_fn(|_| {
                if waits.load(Ordering::SeqCst) {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            })
            .await;
            text("first")
        };
        let second = async move {
            flag.store(true, Ordering::SeqCst);
            text("second")
        };
        let view = page(vec![awaiting(first, "1"), awaiting(second, "2")]);
        let view = block_on(view.resolve());
        assert!(!view.has_awaits());
        assert_eq!(view.into_html(), "<main>firstsecond</main>");
    }

    #[test]
    fn resolve_waits_for_blocks_inside_blocks() {
        let inner = awaiting(async { text("inner") }, "...");
        let outer = awaiting(async move { page(vec![inner]) }, "...");
        let view = block_on(page(vec![outer]).resolve());
        assert_eq!(view.into_html(), "<main><main>inner</main></main>");
    }

    #[test]
    fn resolve_renders_a_panicking_block_as_nothing() {
        let view = page(vec![
            awaiting(async { text("<p>a</p>") }, "1"),
            awaiting(
                async {
                    if true {
                        panic!("a block failed on purpose");
                    }
                    text("never")
                },
                "2",
            ),
            awaiting(async { text("<p>c</p>") }, "3"),
        ]);
        let view = block_on(view.resolve());
        assert_eq!(view.into_html(), "<main><p>a</p><p>c</p></main>");
    }

    #[test]
    fn a_block_in_a_fallback_records_whose_fallback_it_is_in() {
        let spinner = awaiting(std::future::pending(), "<i>spinner</i>");
        let outer = awaiting(std::future::pending(), "");
        let outer = {
            // The outer block's fallback holds the spinner's block.
            let Segment::Await(deferred) = &outer.segments[0] else {
                unreachable!()
            };
            Await(
                AwaitProps::__cf_builder()
                    .future(deferred.take().unwrap())
                    .children(spinner)
                    .__cf_build(),
            )
        };
        let sibling = awaiting(std::future::pending(), "<i>sibling</i>");
        let mut next = 0;
        let mut pending = Vec::new();
        let _ = page(vec![outer, sibling]).into_streaming_html("", &mut next, &mut pending);
        let found: Vec<_> = pending.iter().map(|p| (p.id, p.inside)).collect();
        assert_eq!(found, [(1, Some(0)), (0, None), (2, None)]);
    }

    #[test]
    fn form_fields_inside_a_block_are_kept() {
        let form = {
            let mut out = HtmlWriter::new();
            out.raw("<form>");
            out.form_fields();
            out.raw("</form>");
            out.finish()
        };
        let view = page(vec![awaiting(async move { form }, "wait")]);
        let mut next = 0;
        let mut pending = Vec::new();
        let _ = view.into_streaming_html("<input>", &mut next, &mut pending);
        let block = block_on(pending.remove(0).future);
        assert!(block.has_form_fields());
        assert_eq!(
            block.into_streaming_html("<input>", &mut next, &mut pending),
            "<form><input></form>"
        );
    }
}
