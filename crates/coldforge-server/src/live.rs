//! Live pages: [`Live`] blocks that follow [`revalidate_tag`](crate::revalidate_tag), and typed
//! event streams ([`Topic`]).
//!
//! A page with a `<Live>` block loads `/_cf/live.js`, which opens one stream (`GET /_cf/live`)
//! for the tags of its blocks. The stream says only *that* a tag changed. The browser then asks
//! for its own page again, with the cookies it has now, and puts the new blocks in place: the
//! guard, the middleware and the session run as for any visit, so a block can never show what
//! the page would not, and someone who signed out gets nothing more.
//!
//! Nothing is missed between rendering and subscribing: a block carries the time its page
//! started rendering, and the stream answers at once if a tag was revalidated since.

use std::collections::HashMap;
use std::convert::Infallible;
use std::fmt;
use std::marker::PhantomData;
use std::net::IpAddr;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use coldforge_view::{Attributes, HtmlWriter, SpreadAttributes, View};
use futures_util::Stream;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::{broadcast, watch};
use tokio::time::Instant;

use crate::ClientIp;

/// The script that keeps `<Live>` blocks up to date, loaded by pages that have one.
pub(crate) const SCRIPT: &str = "/_cf/live.js";
/// The stream it listens to.
pub(crate) const ENDPOINT: &str = "/_cf/live";
/// The header it asks for its page again with.
const REFRESH_HEADER: &str = "x-coldforge-live";

const SCRIPT_JS: &str = include_str!("live.js");

/// Streams open at once, live pages and [`Topic`]s together.
const MAX_STREAMS: usize = 2_000;
/// Streams open at once for one client. A browser opens one for each visible page with a block;
/// an office behind one address has many.
const MAX_PER_CLIENT: usize = 64;
/// The most tags one page may follow.
const MAX_TAGS: usize = 64;
/// How often a quiet stream says something, so that proxies keep it open.
const PING: Duration = Duration::from_secs(25);
/// How long a [`Topic`] stream lasts before the browser connects again, which runs the handler
/// and its guard again.
const EVENTS_LIFETIME: Duration = Duration::from_secs(10 * 60);
/// How far two instances' clocks may be apart without a change being missed.
const CLOCK_MARGIN_MS: u64 = 2_000;
/// Tags whose last change is remembered. Past it, the older half is forgotten, and a page
/// rendered before those changes refreshes once for nothing.
const MAX_REMEMBERED: usize = 10_000;
/// Messages a slow stream may fall behind before it misses some.
const BUFFER: usize = 256;

tokio::task_local! {
    /// When the request being answered came in, in milliseconds since 1970.
    static STARTED: u64;
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| {
            u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
        })
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The middleware that notes when a page started rendering, for its `<Live>` blocks: what they
/// show was read after that. A streamed page's blocks render while its body is sent.
pub(crate) async fn layer(request: Request, next: Next) -> Response {
    let started = now_ms();
    let response = STARTED.scope(started, next.run(request)).await;
    if http_body::Body::size_hint(response.body())
        .exact()
        .is_some()
    {
        return response;
    }
    response.map(|body| Body::new(Timed { body, started }))
}

/// A body whose polls know when its request started.
struct Timed {
    body: Body,
    started: u64,
}

impl http_body::Body for Timed {
    type Data = axum::body::Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        let started = self.started;
        let body = std::pin::Pin::new(&mut self.body);
        STARTED.sync_scope(started, || body.poll_frame(cx))
    }

    fn is_end_stream(&self) -> bool {
        http_body::Body::is_end_stream(&self.body)
    }

    fn size_hint(&self) -> http_body::SizeHint {
        http_body::Body::size_hint(&self.body)
    }
}

/// Whether the browser asks for its page again to refresh a `<Live>` block. Like a prefetch, it
/// must not use up a message meant for the next page the visitor opens, nor keep a session alive
/// that nobody is using.
pub(crate) fn is_refresh(headers: &HeaderMap) -> bool {
    headers.contains_key(REFRESH_HEADER)
}

/// What the browser knows a tag by: names say things about an app that its pages do not.
fn name_of(tag: &str) -> Option<u64> {
    crate::csrf::label("coldforge-live:", tag)
}

// ---------------------------------------------------------------------------------------------
// The hub

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Tag(u64),
    /// Changes may have been missed: whatever a page follows may be out of date.
    Everything,
}

/// When each tag last changed.
struct Seen {
    at: HashMap<u64, u64>,
    /// Changes up to here may be missing from `at`: from before the app started, or forgotten.
    unknown_until: u64,
}

#[derive(Default)]
struct Open {
    total: usize,
    clients: HashMap<IpAddr, usize>,
}

struct Hub {
    changes: broadcast::Sender<Change>,
    seen: Mutex<Seen>,
    topics: Mutex<HashMap<Box<str>, broadcast::Sender<Arc<str>>>>,
    open: Arc<Mutex<Open>>,
    closed: watch::Sender<bool>,
}

static HUB: LazyLock<Hub> = LazyLock::new(|| Hub::new(now_ms()));

/// A place among the open streams, given back when the stream ends.
struct Slot {
    open: Arc<Mutex<Open>>,
    client: Option<IpAddr>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut open = lock(&self.open);
        open.total = open.total.saturating_sub(1);
        if let Some(client) = self.client
            && let Some(count) = open.clients.get_mut(&client)
        {
            *count -= 1;
            if *count == 0 {
                open.clients.remove(&client);
            }
        }
    }
}

/// Why a stream was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Full {
    Client,
    App,
}

impl IntoResponse for Full {
    fn into_response(self) -> Response {
        let status = match self {
            Self::Client => StatusCode::TOO_MANY_REQUESTS,
            Self::App => StatusCode::SERVICE_UNAVAILABLE,
        };
        (
            status,
            [
                (header::CACHE_CONTROL, "no-store"),
                (header::RETRY_AFTER, "30"),
            ],
        )
            .into_response()
    }
}

impl Hub {
    fn new(now: u64) -> Self {
        Self {
            changes: broadcast::Sender::new(BUFFER),
            seen: Mutex::new(Seen {
                at: HashMap::new(),
                unknown_until: now,
            }),
            topics: Mutex::default(),
            open: Arc::default(),
            closed: watch::Sender::new(false),
        }
    }

    /// Note that `tag` changed, then tell the streams: one that subscribes in between finds it
    /// noted.
    fn changed(&self, tag: u64, now: u64) {
        {
            let mut seen = lock(&self.seen);
            if seen.at.len() >= MAX_REMEMBERED && !seen.at.contains_key(&tag) {
                let mut times: Vec<u64> = seen.at.values().copied().collect();
                let middle = times.len() / 2;
                let (_, &mut until, _) = times.select_nth_unstable(middle);
                seen.at.retain(|_, at| *at > until);
                seen.unknown_until = seen.unknown_until.max(until);
            }
            seen.at.insert(tag, now);
        }
        // An error only means that nobody listens.
        let _ = self.changes.send(Change::Tag(tag));
    }

    fn everything_changed(&self, now: u64) {
        lock(&self.seen).unknown_until = now;
        let _ = self.changes.send(Change::Everything);
    }

    /// Whether any of `tags` may have changed since `at`.
    fn changed_since(&self, tags: &[u64], at: u64) -> bool {
        let seen = lock(&self.seen);
        let since = at.saturating_sub(CLOCK_MARGIN_MS);
        at <= seen.unknown_until
            || tags
                .iter()
                .any(|tag| seen.at.get(tag).is_some_and(|&changed| changed >= since))
    }

    fn slot(&self, client: Option<IpAddr>) -> Result<Slot, Full> {
        let client = client.map(crate::rate_limit::key);
        let mut open = lock(&self.open);
        if open.total >= MAX_STREAMS {
            return Err(Full::App);
        }
        if let Some(client) = client {
            let count = open.clients.entry(client).or_default();
            if *count >= MAX_PER_CLIENT {
                return Err(Full::Client);
            }
            *count += 1;
        }
        open.total += 1;
        Ok(Slot {
            open: Arc::clone(&self.open),
            client,
        })
    }

    /// How long browsers spread their refreshes over, in milliseconds: with many pages open, one
    /// change must not bring them all back at the same moment.
    fn spread(&self) -> usize {
        lock(&self.open).total.clamp(50, MAX_STREAMS)
    }

    fn message(&self, event: &str) -> String {
        format!("event: {event}\ndata: {} {}\n\n", now_ms(), self.spread())
    }

    /// The stream for a page rendered at `at` that follows `tags`.
    fn follow(
        &'static self,
        tags: Vec<u64>,
        at: u64,
        client: Option<IpAddr>,
    ) -> Result<impl Stream<Item = String> + Send + 'static, Full> {
        let slot = self.slot(client)?;
        // Before looking at what changed already, so that no change falls in between.
        let changes = self.changes.subscribe();
        let first = if self.changed_since(&tags, at) {
            "changed"
        } else {
            "ready"
        };
        let state = (Some(first), changes, self.closed.subscribe(), slot);
        Ok(futures_util::stream::unfold(
            state,
            move |(first, mut changes, mut closed, slot)| {
                let tags = tags.clone();
                async move {
                    let event = match first {
                        Some(first) => first,
                        None => tokio::select! {
                            biased;
                            () = until_closed(&mut closed) => return None,
                            changed = next_change(&mut changes, &tags) => {
                                changed.then_some("changed")?
                            }
                            () = tokio::time::sleep(PING) => "ping",
                        },
                    };
                    Some((self.message(event), (None, changes, closed, slot)))
                }
            },
        ))
    }

    fn topic(&self, name: &str) -> broadcast::Sender<Arc<str>> {
        lock(&self.topics)
            .entry(name.into())
            .or_insert_with(|| broadcast::Sender::new(BUFFER))
            .clone()
    }
}

async fn until_closed(closed: &mut watch::Receiver<bool>) {
    let _ = closed.wait_for(|closed| *closed).await;
}

/// Wait for a change to one of `tags`, taking those that came with it. `false` when no more can
/// come.
async fn next_change(changes: &mut broadcast::Receiver<Change>, tags: &[u64]) -> bool {
    loop {
        match changes.recv().await {
            Ok(Change::Tag(tag)) if !tags.contains(&tag) => {}
            // Too slow to be told everything: something of it may concern this page.
            Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => break,
            Err(broadcast::error::RecvError::Closed) => return false,
        }
    }
    // An action that revalidates several tags, or one tag many times, is one change.
    while !matches!(
        changes.try_recv(),
        Err(broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed)
    ) {}
    true
}

/// `tag` was revalidated, here or on another instance.
pub(crate) fn changed(tag: &str) {
    if let Some(tag) = name_of(tag) {
        HUB.changed(tag, now_ms());
    }
}

/// Revalidations may have been missed.
pub(crate) fn everything_changed() {
    HUB.everything_changed(now_ms());
}

/// End every stream, and any opened from now on: the app is stopping, and waits for its
/// responses to end.
pub(crate) fn close_all() {
    HUB.closed.send_replace(true);
}

/// Hand an event to this instance's streams.
pub(crate) fn deliver(topic: &str, json: &str) {
    let _ = HUB.topic(topic).send(json.into());
}

// ---------------------------------------------------------------------------------------------
// HTTP

/// Marks a response that stays open and is counted by [`MAX_STREAMS`], not among the requests
/// being answered.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LongLived;

fn event_stream(stream: impl Stream<Item = String> + Send + 'static) -> Response {
    use futures_util::StreamExt;
    let body = Body::from_stream(stream.map(Ok::<_, Infallible>));
    let mut response = body.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    // Not kept, and not compressed: an event must not wait in an encoder's buffer.
    headers.insert(header::CACHE_CONTROL, crate::http::PRIVATE_NO_STORE);
    // nginx buffers proxied responses unless told not to.
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    response.extensions_mut().insert(LongLived);
    response
}

/// The tags and the time in `?t=<name>,<name>&at=<milliseconds>`.
fn asked(uri: &Uri) -> Option<(Vec<u64>, u64)> {
    let mut tags = None;
    let mut at = None;
    for (name, value) in form_urlencoded::parse(uri.query()?.as_bytes()) {
        match &*name {
            "t" if tags.is_none() => {
                let names: Option<Vec<u64>> = value
                    .split(',')
                    .take(MAX_TAGS + 1)
                    .map(|name| {
                        let hex = name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit());
                        hex.then(|| u64::from_str_radix(name, 16).ok())?
                    })
                    .collect();
                tags = Some(names.filter(|names| names.len() <= MAX_TAGS)?);
            }
            "at" if at.is_none() => at = Some(value.parse().ok()?),
            _ => return None,
        }
    }
    Some((tags?, at?))
}

/// `GET /_cf/live`: says when one of the tags changes. Not what changed, nor what any page shows.
pub(crate) async fn endpoint(client: ClientIp, uri: Uri, headers: HeaderMap) -> Response {
    // Another site's page could only use up its visitor's streams.
    if crate::csrf::is_foreign_site(&headers) {
        return (StatusCode::FORBIDDEN, [(header::CACHE_CONTROL, "no-store")]).into_response();
    }
    let Some((tags, at)) = asked(&uri) else {
        return (
            StatusCode::BAD_REQUEST,
            [(header::CACHE_CONTROL, "no-store")],
        )
            .into_response();
    };
    match HUB.follow(tags, at, client.0) {
        Ok(stream) => event_stream(stream),
        Err(full) => full.into_response(),
    }
}

/// `GET /_cf/live.js`.
pub(crate) async fn script_endpoint() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        SCRIPT_JS,
    )
        .into_response()
}

// ---------------------------------------------------------------------------------------------
// The component

/// A part of the page that stays up to date while it is open.
///
/// ```ignore
/// view! {
///     <Live tags=["rooms"]>
///         <RoomList rooms={rooms} />
///     </Live>
/// }
/// ```
///
/// When something calls [`revalidate_tag("rooms")`](crate::revalidate_tag), an action or a
/// background job, every open page that shows the block gets its new HTML. The action needs no
/// change, and with Redis connected it reaches the pages open on every instance.
///
/// The browser asks for its page again and takes the block out of the answer. So each visitor
/// gets what the page shows *them*, through its guard, middleware and session, every time: once
/// someone signs out, their blocks stop. It also means that the whole page renders for each
/// update: `cached` data and `#[page(cached)]` make that cheap, and a cached page must carry the
/// block's tags too, or the block gets the old copy back.
///
/// What the visitor is doing is left alone: a block holding a field that has the focus or an
/// unsent change waits until it does not. Islands in a block start again when it changes. Hidden
/// tabs do not listen, and catch up when they are shown.
///
/// Only pages with a block load the script (`/_cf/live.js`). Without JavaScript, and when a
/// stream cannot be opened, the page stays as it loaded. The element is `<cf-live>`,
/// `display: block`; give it `class` or `id` to style it.
#[allow(non_snake_case)]
#[must_use]
pub fn Live(props: LiveProps) -> View {
    let LiveProps {
        tags,
        children,
        attributes,
    } = props;
    let names: Option<Vec<String>> = tags
        .iter()
        .map(|tag| name_of(tag).map(|name| format!("{name:016x}")))
        .collect();
    let mut out = HtmlWriter::new();
    out.raw(r#"<cf-live style="display:block""#);
    if let Some(names) = names.filter(|names| !names.is_empty()) {
        out.live();
        out.attribute("data-cf-live", &names.join(","));
        let at = STARTED.try_with(|at| *at).unwrap_or_else(|_| now_ms());
        out.attribute("data-at", &at.to_string());
    } else {
        tracing::warn!("a <Live> block without tags never updates");
    }
    attributes
        .remove("style")
        .remove("data-cf-live")
        .remove("data-at")
        .render_attributes(&mut out);
    out.raw(">");
    out.view(children);
    out.raw("</cf-live>");
    out.finish()
}

/// Props for [`Live`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct LiveProps {
    /// The tags whose revalidation updates the block.
    pub tags: Vec<String>,
    /// What it shows.
    pub children: View,
    /// Attributes for the `<cf-live>` element, such as `class`.
    pub attributes: Attributes,
}

#[doc = "Builds [`LiveProps`]; `view!` calls it."]
#[must_use]
pub struct LivePropsBuilder {
    props: LiveProps,
}

impl LiveProps {
    #[doc(hidden)]
    pub fn __cf_builder() -> LivePropsBuilder {
        Self {
            tags: Vec::new(),
            children: View::empty(),
            attributes: Attributes::new(),
        }
        .__cf_builder_from()
    }

    #[doc(hidden)]
    pub fn __cf_builder_from(self) -> LivePropsBuilder {
        LivePropsBuilder { props: self }
    }
}

impl LivePropsBuilder {
    #[doc = "Set the tags, as an array, slice or `Vec` of strings."]
    pub fn tags<I>(mut self, tags: I) -> Self
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        self.props.tags = tags
            .into_iter()
            .map(|tag| tag.as_ref().to_owned())
            .collect();
        self
    }

    #[doc = "Set what the block shows."]
    pub fn children(mut self, children: View) -> Self {
        self.props.children = children;
        self
    }

    #[doc = "Set the element's CSS class."]
    pub fn class(mut self, class: String) -> Self {
        self.props.attributes = self.props.attributes.set("class", class);
        self
    }

    #[doc = "Set the element's ID."]
    pub fn id(mut self, id: String) -> Self {
        self.props.attributes = self.props.attributes.set("id", id);
        self
    }

    #[doc = "Set more attributes for the element."]
    pub fn attributes(mut self, attributes: Attributes) -> Self {
        self.props.attributes = attributes;
        self
    }

    #[doc(hidden)]
    pub fn __cf_build(self) -> LiveProps {
        self.props
    }
}

// ---------------------------------------------------------------------------------------------
// Typed events

/// A named stream of events of type `T`, from anywhere in the app to the browsers listening.
///
/// ```ignore
/// #[derive(Serialize, Deserialize)]
/// pub struct Booked { pub room: i64, pub guest: String }
///
/// pub static BOOKED: Topic<Booked> = Topic::new("booked");
///
/// // In an action or a job:
/// BOOKED.send(&Booked { room: 7, guest });
///
/// // app/api/booked/route.rs: a guard.rs in the folder decides who may listen.
/// pub async fn get(client: ClientIp) -> Events<Booked> {
///     BOOKED.events(client)
/// }
/// ```
///
/// An island listens with `on_server_event`, and other scripts with `EventSource`. With Redis
/// connected, events reach the browsers connected to every instance.
///
/// Events are for what is happening now, and are not kept: a browser gets those sent while it is
/// connected. For a page that must show the current state, use [`Live`].
pub struct Topic<T> {
    name: &'static str,
    of: PhantomData<fn(T) -> T>,
}

impl<T> fmt::Debug for Topic<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Topic").field("name", &self.name).finish()
    }
}

impl<T> Topic<T> {
    /// The topic called `name`. Two topics with the same name are the same stream, so give them
    /// the same type.
    #[must_use]
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            of: PhantomData,
        }
    }

    /// The events from now on, as the answer of a `route.rs` handler.
    ///
    /// Everyone the handler answers gets every event: decide who that is with a `guard.rs` or
    /// in the handler, and leave some out with [`Events::only`]. The stream ends after ten
    /// minutes, and the browser connects again by itself, so the guard is asked again.
    pub fn events(&self, client: ClientIp) -> Events<T> {
        Events {
            open: HUB
                .slot(client.0)
                .map(|slot| (HUB.topic(self.name).subscribe(), slot)),
            only: None,
            of: PhantomData,
        }
    }
}

impl<T: Serialize> Topic<T> {
    /// Send `event` to every browser listening. Never waits; a value that cannot be written as
    /// JSON is logged and dropped.
    pub fn send(&self, event: &T) {
        let json = match serde_json::to_string(event) {
            Ok(json) => json,
            Err(error) => {
                tracing::error!(topic = self.name, %error, "an event could not be serialized");
                return;
            }
        };
        #[cfg(feature = "redis")]
        if let Some(shared) = crate::shared::get() {
            // It comes back from Redis to this instance too.
            shared.send_event(self.name, json);
            return;
        }
        deliver(self.name, &json);
    }
}

/// Which events a visitor is sent, asked with the event's JSON.
type Keep = Box<dyn Fn(&str) -> bool + Send + Sync>;

type Receiving = (broadcast::Receiver<Arc<str>>, Slot);

/// The events of a [`Topic`], as a response (`text/event-stream`).
#[must_use]
pub struct Events<T> {
    open: Result<Receiving, Full>,
    only: Option<Keep>,
    of: PhantomData<fn() -> T>,
}

impl<T> fmt::Debug for Events<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Events")
            .field("refused", &self.open.as_ref().err())
            .finish_non_exhaustive()
    }
}

impl<T: DeserializeOwned> Events<T> {
    /// Send this visitor only the events `keep` says yes to.
    ///
    /// ```ignore
    /// BOOKED.events(client).only(move |booked| booked.hotel == user.hotel)
    /// ```
    pub fn only(mut self, keep: impl Fn(&T) -> bool + Send + Sync + 'static) -> Self {
        // What does not read as `T` was sent by another version of the app: not for this visitor.
        self.only = Some(Box::new(move |json| {
            serde_json::from_str(json).is_ok_and(|event| keep(&event))
        }));
        self
    }
}

impl<T> IntoResponse for Events<T> {
    fn into_response(self) -> Response {
        let (events, slot) = match self.open {
            Ok(open) => open,
            Err(full) => return full.into_response(),
        };
        event_stream(events_stream(
            events,
            slot,
            self.only,
            HUB.closed.subscribe(),
        ))
    }
}

fn events_stream(
    events: broadcast::Receiver<Arc<str>>,
    slot: Slot,
    only: Option<Keep>,
    closed: watch::Receiver<bool>,
) -> impl Stream<Item = String> + Send + 'static {
    let ends = Instant::now() + EVENTS_LIFETIME;
    let state = (true, events, closed, slot, only);
    futures_util::stream::unfold(state, move |(first, mut events, mut closed, slot, only)| {
        async move {
            if first {
                // Connect again a second after the stream ends.
                let hello = "retry: 1000\n\n".to_owned();
                return Some((hello, (false, events, closed, slot, only)));
            }
            let next = async {
                loop {
                    match events.recv().await {
                        Ok(json) if only.as_ref().is_some_and(|only| !only(&json)) => {}
                        // JSON has no line breaks outside its escapes.
                        Ok(json) => return Some(format!("data: {json}\n\n")),
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            return Some("event: missed\ndata: 1\n\n".to_owned());
                        }
                        Err(broadcast::error::RecvError::Closed) => return None,
                    }
                }
            };
            let message = tokio::select! {
                biased;
                () = until_closed(&mut closed) => None,
                () = tokio::time::sleep_until(ends) => None,
                message = next => message,
                () = tokio::time::sleep(PING) => Some(": ping\n\n".to_owned()),
            }?;
            Some((message, (false, events, closed, slot, only)))
        }
    })
}

#[cfg(test)]
mod tests {
    use futures_util::{FutureExt, StreamExt};

    use super::*;

    fn hub(started: u64) -> &'static Hub {
        Box::leak(Box::new(Hub::new(started)))
    }

    fn kind(message: &str) -> &str {
        message
            .strip_prefix("event: ")
            .and_then(|rest| rest.split('\n').next())
            .unwrap()
    }

    #[tokio::test]
    async fn a_stream_says_when_one_of_its_tags_changes_and_nothing_else() {
        let hub = hub(0);
        let mut stream = Box::pin(hub.follow(vec![1, 2], now_ms(), None).ok().unwrap());
        assert_eq!(kind(&stream.next().await.unwrap()), "ready");
        hub.changed(3, now_ms());
        assert!(stream.next().now_or_never().is_none());
        // Many at once are one.
        for tag in [2, 1, 1, 3, 2] {
            hub.changed(tag, now_ms());
        }
        assert_eq!(kind(&stream.next().await.unwrap()), "changed");
        assert!(stream.next().now_or_never().is_none());
        hub.everything_changed(now_ms());
        assert_eq!(kind(&stream.next().await.unwrap()), "changed");
    }

    #[tokio::test]
    async fn a_change_between_rendering_and_subscribing_is_not_missed() {
        let hub = hub(1_000);
        hub.changed(7, 50_000);
        let first = async |tags: Vec<u64>, at| {
            let mut stream = Box::pin(hub.follow(tags, at, None).ok().unwrap());
            kind(&stream.next().await.unwrap()).to_owned()
        };
        assert_eq!(first(vec![7], 49_000).await, "changed");
        // Another instance's clock may be a little ahead.
        assert_eq!(first(vec![7], 51_000).await, "changed");
        assert_eq!(first(vec![7], 53_000).await, "ready");
        assert_eq!(first(vec![8], 49_000).await, "ready");
        // Rendered before this instance started: it cannot know.
        assert_eq!(first(vec![8], 900).await, "changed");
    }

    #[tokio::test]
    async fn a_slow_stream_that_missed_changes_refreshes() {
        let hub = hub(0);
        let mut stream = Box::pin(hub.follow(vec![1], now_ms(), None).ok().unwrap());
        stream.next().await.unwrap();
        for tag in 0..BUFFER as u64 * 2 {
            hub.changed(tag + 10, now_ms());
        }
        assert_eq!(kind(&stream.next().await.unwrap()), "changed");
    }

    #[test]
    fn remembering_changes_is_bounded_and_forgets_on_the_safe_side() {
        let hub = hub(0);
        for tag in 0..MAX_REMEMBERED as u64 + 1 {
            hub.changed(tag, 10_000 + tag);
        }
        assert!(lock(&hub.seen).at.len() <= MAX_REMEMBERED);
        // The first is forgotten: a page from before it refreshes for whatever it follows.
        assert!(hub.changed_since(&[999_999], 10_000));
        assert!(!hub.changed_since(&[999_999], 10_000 + MAX_REMEMBERED as u64));
    }

    #[tokio::test]
    async fn streams_are_limited_per_client_and_in_total_and_give_their_place_back() {
        let hub = hub(0);
        let one: Option<IpAddr> = Some("192.0.2.1".parse().unwrap());
        let other: Option<IpAddr> = Some("192.0.2.2".parse().unwrap());
        let mut open: Vec<_> = (0..MAX_PER_CLIENT)
            .map(|_| hub.follow(vec![1], 0, one).ok().unwrap())
            .collect();
        assert_eq!(hub.follow(vec![1], 0, one).err(), Some(Full::Client));
        assert!(hub.follow(vec![1], 0, other).is_ok());
        open.pop();
        assert!(hub.follow(vec![1], 0, one).is_ok());
        let slots: Vec<_> = (open.len()..MAX_STREAMS)
            .map(|_| hub.slot(None).unwrap())
            .collect();
        assert_eq!(hub.follow(vec![1], 0, other).err(), Some(Full::App));
        drop((slots, open));
        assert_eq!(lock(&hub.open).total, 0);
        assert!(lock(&hub.open).clients.is_empty());
    }

    #[tokio::test]
    async fn every_stream_ends_when_the_app_stops() {
        let hub = hub(0);
        let mut pages = Box::pin(hub.follow(vec![1], now_ms(), None).ok().unwrap());
        let mut events = Box::pin(events_stream(
            hub.topic("t").subscribe(),
            hub.slot(None).unwrap(),
            None,
            hub.closed.subscribe(),
        ));
        pages.next().await.unwrap();
        events.next().await.unwrap();
        assert!(pages.next().now_or_never().is_none());
        hub.closed.send_replace(true);
        assert_eq!(pages.next().await, None);
        assert_eq!(events.next().await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn quiet_streams_are_kept_open_and_events_ask_their_guard_again() {
        let hub = hub(0);
        let mut pages = Box::pin(hub.follow(vec![1], now_ms(), None).ok().unwrap());
        pages.next().await.unwrap();
        assert_eq!(kind(&pages.next().await.unwrap()), "ping");
        let events = events_stream(
            hub.topic("t").subscribe(),
            hub.slot(None).unwrap(),
            None,
            hub.closed.subscribe(),
        );
        let before = Instant::now();
        let messages: Vec<String> = events.collect().await;
        assert_eq!(before.elapsed(), EVENTS_LIFETIME);
        assert!(messages[1..].iter().all(|message| message == ": ping\n\n"));
    }

    #[tokio::test]
    async fn events_reach_those_they_are_for() {
        static NUMBERS: Topic<u32> = Topic::new("unit-test-numbers");
        let everyone = NUMBERS.events(ClientIp(None)).into_response();
        let even = NUMBERS
            .events(ClientIp(None))
            .only(|n| n % 2 == 0)
            .into_response();
        NUMBERS.send(&1);
        NUMBERS.send(&2);
        let mut everyone = everyone.into_body().into_data_stream();
        let mut even = even.into_body().into_data_stream();
        assert_eq!(everyone.next().await.unwrap().unwrap(), "retry: 1000\n\n");
        assert_eq!(everyone.next().await.unwrap().unwrap(), "data: 1\n\n");
        assert_eq!(everyone.next().await.unwrap().unwrap(), "data: 2\n\n");
        even.next().await;
        assert_eq!(even.next().await.unwrap().unwrap(), "data: 2\n\n");
    }

    #[test]
    fn only_whole_and_bounded_queries_are_read() {
        let ask = |query: &str| asked(&format!("/_cf/live?{query}").parse().unwrap());
        let name = "00000000000000ff";
        assert_eq!(ask(&format!("t={name}&at=5")), Some((vec![255], 5)));
        assert_eq!(
            ask(&format!("t={name},{name}&at=5")),
            Some((vec![255, 255], 5))
        );
        let many = vec![name; MAX_TAGS + 1].join(",");
        for bad in [
            "",
            "t=&at=1",
            "t=rooms&at=1",
            "at=1",
            &format!("t={name}"),
            &format!("t={name}&at=-1"),
            &format!("t={name}&at=1&x=1"),
            &format!("t={name}&t={name}&at=1"),
            &format!("t=+{}&at=1", &name[1..]),
            &format!("t={many}&at=1"),
        ] {
            assert_eq!(ask(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_block_names_its_tags_without_saying_them() {
        let block = |tags: &[&str]| {
            Live(
                LiveProps::__cf_builder()
                    .tags(tags)
                    .class("rooms".to_owned())
                    .children(View::text("two rooms"))
                    .__cf_build(),
            )
        };
        let view = block(&["secret-project", "rooms"]);
        assert!(view.has_live());
        let html = view.into_html();
        assert!(
            html.contains(r#"class="rooms">two rooms</cf-live>"#),
            "{html}"
        );
        assert!(html.contains("data-at=\""));
        assert!(!html.contains("secret-project"));
        // Nothing to follow: plain markup, and no script for it.
        let view = block(&[]);
        assert!(!view.has_live());
        assert!(view.into_html().contains("two rooms"));
    }
}
