//! An in-memory cache for data and whole pages, emptied by tag.
//!
//! - [`cached`] and [`try_cached`] keep the result of an async computation for a while, under a
//!   key and tags. Concurrent misses on one key wait for a single computation.
//! - `#[page(cache(revalidate = "60s", tags = ["rooms"]))]` keeps a page's HTML. After
//!   `revalidate` the stale copy is still served while one fresh render runs in the background.
//! - `#[page(static)]` keeps a page until a tag drops it. A static page without parameters is
//!   rendered when the server starts, so even its first visitor gets the copy.
//! - [`revalidate_tag`] drops everything with a tag, pages and data alike: call it from the action
//!   that changed the data.
//!
//! The cache lives in the process. Every instance of the app has its own, and a restart empties
//! it, unless the app connects Redis (the `redis` feature and `COLDFORGE_REDIS_URL`): then
//! pages and [`shared_cached`] values are shared by every instance, and [`revalidate_tag`]
//! reaches all of them. It holds at most [`MAX_ENTRIES`] entries and [`MAX_PAGE_BYTES_TOTAL`] bytes of pages; when
//! full, expired entries go first, then the oldest.

use std::any::Any;
use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::Body;
use axum::extract::Request;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::future::BoxFuture;
use tokio::time::Instant;

use crate::{CspNonce, FormContext, Session};

mod export;

/// The most entries the cache holds, pages and data together.
pub const MAX_ENTRIES: usize = 10_000;

/// The largest page body the cache keeps. Larger pages are rendered every time.
const MAX_PAGE_BYTES: usize = 2 << 20;

/// The most bytes of page bodies the cache holds. Every query string is its own page, so
/// without this a visitor could fill memory with `?1`, `?2`, ...
pub const MAX_PAGE_BYTES_TOTAL: usize = 64 << 20;

/// Stands for the request's CSRF and page fields in a stored page.
pub(crate) const FIELDS_MARK: &str = "<!--cf:form-fields-->";

/// Stands for the response's CSP nonce in a stored page.
const NONCE_MARK: &str = "cf:nonce";

/// The header saying how the cache answered: `hit`, `stale` or `miss`.
pub const CACHE_HEADER: &str = "x-coldforge-cache";

// ---------------------------------------------------------------------------------------------
// The store

struct Entry {
    value: Arc<dyn Any + Send + Sync>,
    stored: Instant,
    /// Fresh until `stored + fresh_for`; without it, until it is dropped.
    fresh_for: Option<Duration>,
    /// Data is dropped at its expiry; pages stay, stale, until replaced or revalidated.
    expires: Option<Instant>,
    tags: Box<[Box<str>]>,
    /// Bytes counted against [`MAX_PAGE_BYTES_TOTAL`]: a page's body, `0` for data.
    bytes: usize,
}

#[derive(Default)]
struct Entries {
    map: HashMap<String, Entry>,
    bytes: usize,
    /// When everything was last dropped, in the store's `epoch` ticks.
    cleared: u64,
}

impl Entries {
    fn remove(&mut self, key: &str) {
        if let Some(entry) = self.map.remove(key) {
            self.bytes -= entry.bytes;
        }
    }

    fn retain(&mut self, mut keep: impl FnMut(&Entry) -> bool) {
        let bytes = &mut self.bytes;
        self.map.retain(|_, entry| {
            let kept = keep(entry);
            if !kept {
                *bytes -= entry.bytes;
            }
            kept
        });
    }

    fn evict_oldest(&mut self) -> bool {
        let oldest = self
            .map
            .iter()
            .min_by_key(|(_, entry)| entry.stored)
            .map(|(key, _)| key.clone());
        match oldest {
            Some(key) => {
                self.remove(&key);
                true
            }
            None => false,
        }
    }
}

impl Entry {
    fn is_expired(&self, now: Instant) -> bool {
        self.expires.is_some_and(|expires| now >= expires)
    }

    fn is_fresh(&self, now: Instant) -> bool {
        self.fresh_for.is_none_or(|fresh_for| {
            self.stored
                .checked_add(fresh_for)
                .is_none_or(|end| now < end)
        })
    }
}

#[derive(Default)]
struct Store {
    entries: Mutex<Entries>,
    /// One lock per key being computed, so concurrent misses wait for one computation.
    flights: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// When each tag was last revalidated, in `epoch` ticks.
    revalidated: Mutex<HashMap<Box<str>, u64>>,
    epoch: AtomicU64,
}

static STORE: LazyLock<Store> = LazyLock::new(Store::default);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Store {
    fn get(&self, key: &str) -> Option<(Arc<dyn Any + Send + Sync>, bool)> {
        let now = Instant::now();
        let mut entries = lock(&self.entries);
        let entry = entries.map.get(key)?;
        if entry.is_expired(now) {
            entries.remove(key);
            return None;
        }
        Some((Arc::clone(&entry.value), entry.is_fresh(now)))
    }

    /// The current epoch: a computation that started at it is stored only if none of its tags
    /// were revalidated since, and the store was not cleared.
    fn now(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    fn insert(&self, key: String, entry: Entry, started: u64) {
        // Held from the checks to the insertion: a revalidation in between would find nothing
        // to drop, and the old value would then be kept.
        let mut entries = lock(&self.entries);
        if entries.cleared > started {
            return;
        }
        {
            let revalidated = lock(&self.revalidated);
            if entry
                .tags
                .iter()
                .any(|tag| revalidated.get(tag).is_some_and(|&at| at > started))
            {
                return;
            }
        }
        entries.remove(&key);
        let full = |entries: &Entries| {
            entries.map.len() >= MAX_ENTRIES || entries.bytes + entry.bytes > MAX_PAGE_BYTES_TOTAL
        };
        if full(&entries) {
            let now = Instant::now();
            entries.retain(|entry| !entry.is_expired(now));
        }
        while full(&entries) && entries.evict_oldest() {}
        entries.bytes += entry.bytes;
        entries.map.insert(key, entry);
    }

    fn flight(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(lock(&self.flights).entry(key.to_owned()).or_default())
    }

    fn land(&self, key: &str, flight: Arc<tokio::sync::Mutex<()>>) {
        let mut flights = lock(&self.flights);
        // Ours and the map's: nobody else is waiting.
        if Arc::strong_count(&flight) <= 2 {
            flights.remove(key);
        }
    }

    fn revalidate(&self, tag: &str) {
        let at = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        lock(&self.revalidated).insert(tag.into(), at);
        lock(&self.entries).retain(|entry| !entry.tags.iter().any(|t| &**t == tag));
    }

    /// Drop everything, and whatever is still being computed when it lands.
    fn clear(&self) {
        let mut entries = lock(&self.entries);
        entries.cleared = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        entries.retain(|_| false);
    }
}

fn tags(tags: &[&str]) -> Box<[Box<str>]> {
    tags.iter().map(|&tag| tag.into()).collect()
}

// ---------------------------------------------------------------------------------------------
// Data

/// The value cached under `key`, or `load`'s output, kept for `ttl` under `tags`.
///
/// ```ignore
/// let rooms = cached("rooms", &["rooms"], Duration::from_secs(60), || async move {
///     db.rooms().await
/// })
/// .await;
/// ```
///
/// While one request computes a key, others asking for it wait for that result instead of
/// computing it again. A key cached with another type counts as a miss. Use [`try_cached`] when
/// `load` can fail, so failures are not kept.
pub async fn cached<T, F, Fut>(key: &str, tags: &[&str], ttl: Duration, load: F) -> T
where
    T: Clone + Send + Sync + 'static,
    F: FnOnce() -> Fut,
    Fut: Future<Output = T>,
{
    match try_cached(key, tags, ttl, || async move {
        Ok::<T, Infallible>(load().await)
    })
    .await
    {
        Ok(value) => value,
        Err(never) => match never {},
    }
}

/// Like [`cached`], for a `load` that can fail: only `Ok` values are kept, and an `Err` is
/// returned to this caller alone.
pub async fn try_cached<T, E, F, Fut>(
    key: &str,
    tags: &[&str],
    ttl: Duration,
    load: F,
) -> Result<T, E>
where
    T: Clone + Send + Sync + 'static,
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    let key = format!("data:{key}");
    let store = &*STORE;
    if let Some(value) = cached_value::<T>(store, &key) {
        return Ok(value);
    }
    let flight = store.flight(&key);
    let result = {
        let _guard = flight.lock().await;
        match cached_value::<T>(store, &key) {
            Some(value) => Ok(value),
            None => {
                let started = store.now();
                let result = load().await;
                if let Ok(value) = &result {
                    let now = Instant::now();
                    store.insert(
                        key.clone(),
                        Entry {
                            value: Arc::new(value.clone()),
                            stored: now,
                            fresh_for: Some(ttl),
                            expires: Some(now + ttl),
                            tags: self::tags(tags),
                            bytes: 0,
                        },
                        started,
                    );
                }
                result
            }
        }
    };
    store.land(&key, flight);
    result
}

fn cached_value<T: Clone + 'static>(store: &Store, key: &str) -> Option<T> {
    let (value, _) = store.get(key)?;
    value.downcast_ref::<T>().cloned()
}

/// Drop every cached page and value tagged `tag`. The next request renders or loads them again.
///
/// Call it from the action that changed what they show:
///
/// ```ignore
/// #[action]
/// async fn add_room(State(db): State<Db>, Form(room): Form<NewRoom>) -> Result<Redirect> {
///     db.insert(room).await?;
///     revalidate_tag("rooms");
///     Ok(Redirect::to(Route::Rooms))
/// }
/// ```
///
/// A computation already running when it is called is not kept. Open pages with a
/// [`Live`](crate::Live) block for the tag get its new HTML.
///
/// With Redis connected, it also drops the copies there and tells the other instances, which
/// drop theirs.
pub fn revalidate_tag(tag: &str) {
    STORE.revalidate(tag);
    #[cfg(feature = "redis")]
    if let Some(shared) = crate::shared::get() {
        // Open pages are told once Redis has dropped its copies: asking again earlier, they
        // could be given one by another instance.
        shared.revalidate(tag);
        return;
    }
    crate::live::changed(tag);
}

/// Drop this instance's copies tagged `tag`: another instance revalidated it.
#[cfg(feature = "redis")]
pub(crate) fn revalidate_here(tag: &str) {
    STORE.revalidate(tag);
    crate::live::changed(tag);
}

/// Drop everything this instance keeps: it may have missed revalidations, or, under
/// `coldforge dev`, the markup of its pages changed. A page still rendering is not kept.
pub(crate) fn forget_all() {
    STORE.clear();
    crate::live::everything_changed();
}

/// Share the page cache and [`shared_cached`] values with every instance through the Redis at
/// `url`, and have [`revalidate_tag`] reach them all. `serve` calls it when
/// `COLDFORGE_REDIS_URL` is set; call it yourself only to serve the router another way.
///
/// # Errors
///
/// When the URL is not valid, Redis does not answer, or the cache is already connected.
#[cfg(feature = "redis")]
pub async fn connect_redis(url: &str) -> std::io::Result<()> {
    crate::shared::connect(url).await
}

/// Like [`cached`], for values every instance of the app shares when Redis is connected (the
/// `redis` feature and `COLDFORGE_REDIS_URL`): one instance computes the value, and the others
/// read it from Redis until `ttl` runs out or a tag is revalidated. Without Redis it is
/// [`cached`].
///
/// The value goes to Redis as JSON, so it must be `Serialize` and `Deserialize`.
pub async fn shared_cached<T, F, Fut>(key: &str, tags: &[&str], ttl: Duration, load: F) -> T
where
    T: Clone + Send + Sync + serde::Serialize + serde::de::DeserializeOwned + 'static,
    F: FnOnce() -> Fut,
    Fut: Future<Output = T>,
{
    match try_shared_cached(key, tags, ttl, || async move {
        Ok::<T, Infallible>(load().await)
    })
    .await
    {
        Ok(value) => value,
        Err(never) => match never {},
    }
}

/// Like [`shared_cached`], for a `load` that can fail: only `Ok` values are kept.
pub async fn try_shared_cached<T, E, F, Fut>(
    key: &str,
    tags: &[&str],
    ttl: Duration,
    load: F,
) -> Result<T, E>
where
    T: Clone + Send + Sync + serde::Serialize + serde::de::DeserializeOwned + 'static,
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    #[cfg(feature = "redis")]
    if let Some(shared) = crate::shared::get() {
        let key = format!("data:{key}");
        let read = || async {
            let (value, _) = shared.load(&key, tags).await?;
            serde_json::from_str::<T>(&value).ok()
        };
        if let Some(value) = read().await {
            return Ok(value);
        }
        let flight = STORE.flight(&key);
        let result = {
            let _guard = flight.lock().await;
            match read().await {
                Some(value) => Ok(value),
                None => {
                    let versions = shared.versions(tags).await;
                    let result = load().await;
                    if let (Ok(value), Some(versions)) = (&result, versions)
                        && let Ok(json) = serde_json::to_string(value)
                    {
                        shared.save(&key, json, versions, ttl).await;
                    }
                    result
                }
            }
        };
        STORE.land(&key, flight);
        return result;
    }
    try_cached(key, tags, ttl, load).await
}

// ---------------------------------------------------------------------------------------------
// Pages

/// A page's cache settings, from `#[page(cache(...))]` or `#[page(static)]`.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct PageCache {
    /// How long a stored page is fresh. After that it is served stale while it renders again.
    /// `None` for a static page: fresh until a tag drops it.
    pub revalidate: Option<Duration>,
    /// What [`revalidate_tag`] drops it with.
    pub tags: &'static [&'static str],
}

/// Put on a request the page cache renders: forms write [`FIELDS_MARK`] instead of the
/// request's own fields, and the response is not marked private for them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Capture;

/// When a render began: the epoch of this instance's cache, and with Redis the versions of the
/// page's tags there. What it renders is kept only if no tag was revalidated since.
struct Started {
    epoch: u64,
    #[cfg(feature = "redis")]
    versions: Option<Vec<u64>>,
}

async fn begin(store: &Store, config: PageCache) -> Started {
    let epoch = store.now();
    #[cfg(feature = "redis")]
    let versions = match crate::shared::get() {
        Some(shared) => shared.versions(config.tags).await,
        None => None,
    };
    #[cfg(not(feature = "redis"))]
    let _ = config;
    Started {
        epoch,
        #[cfg(feature = "redis")]
        versions,
    }
}

/// A page as Redis keeps it.
#[cfg(feature = "redis")]
#[derive(serde::Serialize, serde::Deserialize)]
struct PageRecord {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
    anonymous_only: bool,
}

/// A page as stored: everything but what belongs to one request.
#[derive(Debug)]
pub(crate) struct StoredPage {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
    /// Rendered for a visitor without a session, and the page read it: only such visitors may
    /// see it.
    anonymous_only: bool,
}

impl StoredPage {
    /// The response for `visitor`, with their form fields and nonce.
    fn respond(&self, visitor: &FormContext, nonce: Option<&str>, how: &'static str) -> Response {
        let mut body = self.body.replace(NONCE_MARK, nonce.unwrap_or(""));
        let has_form = body.contains(FIELDS_MARK);
        if has_form {
            body = body.replace(FIELDS_MARK, &visitor.hidden_fields());
        }
        let mut response = Response::new(Body::from(body));
        *response.status_mut() = self.status;
        *response.headers_mut() = self.headers.clone();
        let headers = response.headers_mut();
        headers.insert(CACHE_HEADER, HeaderValue::from_static(how));
        // The page read the session: a shared cache must not give this copy to visitors who
        // have one.
        if self.anonymous_only {
            headers.append(header::VARY, HeaderValue::from_static("cookie"));
        }
        if has_form {
            headers.insert(header::CACHE_CONTROL, crate::http::PRIVATE_NO_STORE);
            if let Some(cookie) = visitor.set_cookie() {
                headers.append(header::SET_COOKIE, cookie);
            }
        }
        response
    }
}

/// A rendered page.
enum Rendered {
    /// One the cache may keep.
    Page(StoredPage),
    /// One for this request only (it sets a cookie, is private, or showed a visitor's session),
    /// still holding marks.
    Once(StoredPage),
    /// A response to pass on as it is.
    Other(Response),
}

impl Rendered {
    fn status(&self) -> StatusCode {
        match self {
            Self::Page(page) | Self::Once(page) => page.status,
            Self::Other(response) => response.status(),
        }
    }
}

/// Whether a page answered that it no longer exists.
fn gone(status: StatusCode) -> bool {
    matches!(status, StatusCode::NOT_FOUND | StatusCode::GONE)
}

/// The layer `#[page(cache(...))]` puts on its route. Without settings it passes requests on.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct PageCacheLayer(pub Option<PageCache>);

impl<S> tower::Layer<S> for PageCacheLayer {
    type Service = PageCacheService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        PageCacheService {
            inner,
            config: self.0,
        }
    }
}

#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct PageCacheService<S> {
    inner: S,
    config: Option<PageCache>,
}

impl<S> tower::Service<Request> for PageCacheService<S>
where
    S: tower::Service<Request, Response = Response, Error = Infallible> + Clone + Send + 'static,
    S::Future: Send,
{
    type Response = Response;
    type Error = Infallible;
    type Future = BoxFuture<'static, Result<Response, Infallible>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: Request) -> Self::Future {
        let inner = self.inner.clone();
        let config = self.config;
        Box::pin(async move { Ok(page(&STORE, config, inner, request).await) })
    }
}

async fn call<S>(mut inner: S, request: Request) -> Response
where
    S: tower::Service<Request, Response = Response, Error = Infallible>,
{
    use tower::ServiceExt;
    match inner.ready().await {
        Ok(service) => match service.call(request).await {
            Ok(response) => response,
            Err(never) => match never {},
        },
        Err(never) => match never {},
    }
}

async fn page<S>(
    store: &'static Store,
    config: Option<PageCache>,
    inner: S,
    request: Request,
) -> Response
where
    S: tower::Service<Request, Response = Response, Error = Infallible> + Clone + Send + 'static,
    S::Future: Send,
{
    let Some(config) = config else {
        return call(inner, request).await;
    };
    if !matches!(*request.method(), Method::GET | Method::HEAD)
        || request.headers().contains_key(header::AUTHORIZATION)
    {
        return call(inner, request).await;
    }
    let key = format!(
        "page:{}",
        request
            .uri()
            .path_and_query()
            .map_or("/", |path| path.as_str())
    );
    let (parts, _) = request.into_parts();
    let visitor = FormContext::from_parts(&parts);
    let nonce = parts
        .extensions
        .get::<CspNonce>()
        .map(|n| n.as_str().to_owned());
    let nonce = nonce.as_deref();
    let signed_in = parts
        .extensions
        .get::<Session>()
        .is_some_and(|session| !session.is_anonymous());

    // An export writes what this router renders. The cache is left out of it: under this URL it
    // may hold the page of another app in the process.
    if let Some(Exported(copy)) = parts.extensions.get::<Exported>().cloned() {
        return match render(inner, parts).await {
            Rendered::Page(page) => {
                let response = page.respond(&visitor, nonce, "miss");
                *lock(&copy) = Some(Arc::new(page));
                response
            }
            Rendered::Once(page) => page.respond(&visitor, nonce, "miss"),
            Rendered::Other(response) => response,
        };
    }

    if let Some(stored) = find_page(store, &key, config).await {
        let (page, fresh) = stored;
        if !(page.anonymous_only && signed_in) {
            if !fresh {
                refresh(store, key, config, inner, &parts);
                return page.respond(&visitor, nonce, "stale");
            }
            return page.respond(&visitor, nonce, "hit");
        }
        return call(inner, Request::from_parts(parts, Body::empty())).await;
    }

    // A visitor with a session renders on their own: their page may well be theirs alone, and
    // others should not queue behind it.
    if signed_in {
        let started = begin(store, config).await;
        return match render(inner, parts).await {
            Rendered::Page(page) => {
                let response = page.respond(&visitor, nonce, "miss");
                if !page.anonymous_only {
                    store_page(store, key, page, config, started).await;
                }
                response
            }
            Rendered::Once(page) => page.respond(&visitor, nonce, "miss"),
            Rendered::Other(response) => response,
        };
    }

    let flight = store.flight(&key);
    let response = {
        let _guard = flight.lock().await;
        match stored_page(store, &key) {
            Some((page, _)) => page.respond(&visitor, nonce, "hit"),
            None => {
                let started = begin(store, config).await;
                match render(inner, parts).await {
                    Rendered::Page(page) => {
                        let response = page.respond(&visitor, nonce, "miss");
                        store_page(store, key.clone(), page, config, started).await;
                        response
                    }
                    Rendered::Once(page) => page.respond(&visitor, nonce, "miss"),
                    Rendered::Other(response) => response,
                }
            }
        }
    };
    store.land(&key, flight);
    response
}

fn stored_page(store: &Store, key: &str) -> Option<(Arc<StoredPage>, bool)> {
    let (value, fresh) = store.get(key)?;
    let page = value.downcast::<Arc<StoredPage>>().ok()?;
    Some((Arc::clone(&page), fresh))
}

/// The page under `key`, and whether it is fresh: from this instance's cache, or with Redis
/// connected from there, then kept here too.
async fn find_page(store: &Store, key: &str, config: PageCache) -> Option<(Arc<StoredPage>, bool)> {
    if let Some(found) = stored_page(store, key) {
        return Some(found);
    }
    #[cfg(feature = "redis")]
    if let Some(shared) = crate::shared::get() {
        let epoch = store.now();
        let (record, age) = shared.load_page(key, config.tags).await?;
        let record: PageRecord = serde_json::from_str(&record).ok()?;
        let mut headers = HeaderMap::new();
        for (name, value) in record.headers {
            if let (Ok(name), Ok(value)) = (
                header::HeaderName::try_from(name),
                HeaderValue::try_from(value),
            ) {
                headers.append(name, value);
            }
        }
        let page = Arc::new(StoredPage {
            status: StatusCode::from_u16(record.status).ok()?,
            headers,
            body: record.body,
            anonymous_only: record.anonymous_only,
        });
        let now = Instant::now();
        let stored = now.checked_sub(age).unwrap_or(now);
        let entry = Entry {
            value: Arc::new(Arc::clone(&page)),
            stored,
            fresh_for: config.revalidate,
            expires: None,
            tags: tags(config.tags),
            bytes: page.body.len(),
        };
        let fresh = entry.is_fresh(now);
        store.insert(key.to_owned(), entry, epoch);
        return Some((page, fresh));
    }
    #[cfg(not(feature = "redis"))]
    let _ = config;
    None
}

/// Drop the page under `key`, here and, with Redis connected, for every instance.
async fn forget_page(store: &Store, key: &str) {
    lock(&store.entries).remove(key);
    #[cfg(feature = "redis")]
    if let Some(shared) = crate::shared::get() {
        shared.remove_page(key).await;
    }
}

async fn store_page(
    store: &Store,
    key: String,
    page: StoredPage,
    config: PageCache,
    started: Started,
) {
    #[cfg(feature = "redis")]
    if let (Some(shared), Some(versions)) = (crate::shared::get(), started.versions) {
        let record = PageRecord {
            status: page.status.as_u16(),
            headers: page
                .headers
                .iter()
                .filter_map(|(name, value)| {
                    Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
                })
                .collect(),
            body: page.body.clone(),
            anonymous_only: page.anonymous_only,
        };
        if let Ok(record) = serde_json::to_string(&record) {
            shared.save_page(&key, record, versions).await;
        }
    }
    let started = started.epoch;
    let bytes = page.body.len();
    store.insert(
        key,
        Entry {
            value: Arc::new(Arc::new(page)),
            stored: Instant::now(),
            fresh_for: config.revalidate,
            expires: None,
            tags: tags(config.tags),
            bytes,
        },
        started,
    );
}

/// Render the page again in the background, as a visitor without cookies, unless a render of
/// it is already running.
///
/// A page that is gone (404 or 410) is dropped, so the next visitor gets that answer instead
/// of the old copy. Any other answer that cannot be kept (a 500, a redirect, a timeout) is
/// taken as passing: the stale copy stays, and the next visitor's request tries again.
fn refresh<S>(store: &'static Store, key: String, config: PageCache, inner: S, parts: &Parts)
where
    S: tower::Service<Request, Response = Response, Error = Infallible> + Clone + Send + 'static,
    S::Future: Send,
{
    let flight = store.flight(&key);
    let Ok(guard) = Arc::clone(&flight).try_lock_owned() else {
        return;
    };
    let mut parts = parts.clone();
    parts.headers.remove(header::COOKIE);
    parts.extensions.insert(Session::anonymous(&parts));
    tokio::spawn(async move {
        let started = begin(store, config).await;
        match render(inner, parts).await {
            Rendered::Page(page) => store_page(store, key.clone(), page, config, started).await,
            rendered if gone(rendered.status()) => forget_page(store, &key).await,
            _ => {}
        }
        drop(guard);
        store.land(&key, flight);
    });
}

/// Render the page for the cache: a `GET`, whose forms and nonce are written as marks.
async fn render<S>(inner: S, mut parts: Parts) -> Rendered
where
    S: tower::Service<Request, Response = Response, Error = Infallible>,
{
    // A `HEAD` would come back without a body.
    parts.method = Method::GET;
    parts.extensions.insert(Capture);
    let session = parts.extensions.get::<Session>().cloned();
    let nonce = parts
        .extensions
        .get::<CspNonce>()
        .map(|n| n.as_str().to_owned());
    let response = call(inner, Request::from_parts(parts, Body::empty())).await;

    // A page rendered for the cache comes whole, its `<Await>` blocks in place, though its
    // length may not be known up front. A body streamed to the visitor (private) is passed on
    // as it comes: it is not kept, and has no marks.
    if http_body::Body::size_hint(response.body())
        .exact()
        .is_none()
        && !storable(&response)
    {
        return Rendered::Other(response);
    }
    let (anonymous_only, personal) = match &session {
        Some(session) if session.was_used() => {
            (true, !session.is_anonymous() || session.was_changed())
        }
        _ => (false, false),
    };
    let keep = !personal && storable(&response);
    let (mut head, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
        return Rendered::Other(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    };
    let Ok(mut body) = String::from_utf8(bytes.to_vec()) else {
        return Rendered::Other(Response::from_parts(head, Body::from(bytes)));
    };
    if let Some(nonce) = &nonce {
        body = body.replace(nonce.as_str(), NONCE_MARK);
    }
    head.headers.remove(header::CONTENT_LENGTH);
    let page = StoredPage {
        status: head.status,
        headers: head.headers,
        body,
        anonymous_only,
    };
    if keep && page.body.len() <= MAX_PAGE_BYTES {
        Rendered::Page(page)
    } else {
        Rendered::Once(page)
    }
}

/// What a static page's `params` function becomes: a list of its URLs, or why there is none.
#[doc(hidden)]
pub type ParamsFuture = std::pin::Pin<Box<dyn Future<Output = Result<Vec<String>, String>> + Send>>;

/// `#[page(static(params = f))]`'s `f`, wrapped by [`static_params`]. It is given the app's
/// state, whose type only the generated code knows.
#[doc(hidden)]
pub type ParamsFn = fn(&(dyn Any + Send + Sync)) -> ParamsFuture;

/// A function that lists a static page's URLs: an `async fn` without arguments, or with
/// `State<T>`, where `T` is the app's state or a part of it (`FromRef`), as pages take it.
/// `Marker` only tells the two apart.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`params` must be an `async fn` that takes nothing or `State<T>`, and returns a \
               list of URLs or a `Result` with one",
    label = "not a function that lists URLs for this app's state",
    note = "for example: `async fn rooms(State(db): State<Db>) -> Result<Vec<Route>>`"
)]
pub trait ListParams<S, Marker> {
    /// Call it with the app's state.
    fn list(self, state: &S) -> ParamsFuture;
}

impl<S, F, Fut, M> ListParams<S, ((), M)> for F
where
    F: FnOnce() -> Fut,
    Fut: Future + Send + 'static,
    Fut::Output: ParamsList<M>,
{
    fn list(self, _: &S) -> ParamsFuture {
        let list = self();
        Box::pin(async move { list.await.urls() })
    }
}

impl<S, T, F, Fut, M> ListParams<S, (axum::extract::State<T>, M)> for F
where
    T: axum::extract::FromRef<S>,
    F: FnOnce(axum::extract::State<T>) -> Fut,
    Fut: Future + Send + 'static,
    Fut::Output: ParamsList<M>,
{
    fn list(self, state: &S) -> ParamsFuture {
        let list = self(axum::extract::State(T::from_ref(state)));
        Box::pin(async move { list.await.urls() })
    }
}

/// What a `params` function returns: any list of URLs, such as `Vec<Route>`, or a `Result` with
/// one and an error that can be shown.
#[doc(hidden)]
pub trait ParamsList<Marker> {
    /// The URLs, or the error's text.
    fn urls(self) -> Result<Vec<String>, String>;
}

/// Marks a `params` function that cannot fail.
#[doc(hidden)]
#[derive(Debug)]
pub struct Infallibly;

/// Marks one that returns a `Result`.
#[doc(hidden)]
#[derive(Debug)]
pub struct Fallibly;

impl<I> ParamsList<Infallibly> for I
where
    I: IntoIterator,
    I::Item: std::fmt::Display,
{
    fn urls(self) -> Result<Vec<String>, String> {
        Ok(self.into_iter().map(|url| url.to_string()).collect())
    }
}

impl<I, E> ParamsList<Fallibly> for Result<I, E>
where
    I: IntoIterator,
    I::Item: std::fmt::Display,
    E: std::fmt::Display,
{
    fn urls(self) -> Result<Vec<String>, String> {
        match self {
            Ok(list) => Ok(list.into_iter().map(|url| url.to_string()).collect()),
            // The alternate form is the one that shows the causes, where an error type has it.
            Err(error) => Err(format!("{error:#}")),
        }
    }
}

/// Call a static page's `params` function with the app's state, of type `S`.
#[doc(hidden)]
pub fn static_params<S, F, Marker>(list: F, state: &(dyn Any + Send + Sync)) -> ParamsFuture
where
    S: 'static,
    F: ListParams<S, Marker>,
{
    match state.downcast_ref::<S>() {
        Some(state) => list.list(state),
        None => Box::pin(std::future::ready(Err(
            "the router was given another state than the app's".to_owned(),
        ))),
    }
}

/// One of an app's pages: its route, cache settings and `params` function.
#[doc(hidden)]
pub type PageEntry = (&'static str, Option<PageCache>, Option<ParamsFn>);

/// Put on a request that asks the generated router to call a `params` function: only the router
/// has the app's state. It is an extension, so no request from outside can carry one.
#[derive(Clone)]
struct ParamsRequest {
    params: ParamsFn,
    list: Arc<Mutex<Option<ParamsFuture>>>,
}

/// Put on a request that asks the generated router what it has to prerender. Each router answers
/// for itself, so two apps in one process do not mix. An extension too, for the same reason.
#[derive(Clone, Default)]
struct PlanRequest(Arc<Mutex<Option<AppPlan>>>);

/// Put on the request an export renders a page with: where the page cache leaves the copy.
#[derive(Clone, Default)]
struct Exported(Arc<Mutex<Option<Arc<StoredPage>>>>);

/// Answer a request of [`prerender`] or [`export`], which ask for the app's static pages and
/// files, and for the URLs a `params` function lists. `None` for every other request. The
/// generated `router()` calls it first, with all its pages and embedded files.
#[doc(hidden)]
pub fn answer_prerender<S: Send + Sync + 'static>(
    request: &Request,
    state: &S,
    pages: &[PageEntry],
    assets: &'static [crate::StaticAsset],
) -> Option<Response> {
    if let Some(asked) = request.extensions().get::<ParamsRequest>() {
        *lock(&asked.list) = Some((asked.params)(state));
    } else {
        let PlanRequest(plan) = request.extensions().get::<PlanRequest>()?;
        *lock(plan) = Some(AppPlan::new(pages, assets));
    }
    Some(StatusCode::NO_CONTENT.into_response())
}

/// The URLs the `params` function of `route` lists, asked for through `router`.
async fn list_params(
    router: &axum::Router,
    route: &str,
    params: ParamsFn,
) -> Result<Vec<String>, String> {
    use tower::ServiceExt;
    let asked = ParamsRequest {
        params,
        list: Arc::default(),
    };
    // Shaped like a request for the page, for layers that look at the path.
    let path = route.replace('{', "%7B").replace('}', "%7D");
    let request = Request::get(path)
        .extension(asked.clone())
        .body(Body::empty())
        .map_err(|error| error.to_string())?;
    let Ok(response) = router.clone().oneshot(request).await;
    let list = lock(&asked.list).take();
    match list {
        Some(list) => list.await,
        None => Err(format!(
            "a layer around the router answered {} before the app's state was reached",
            response.status()
        )),
    }
}

/// A static page `serve` renders at start: a URL, or a function listing them.
#[derive(Clone, Copy)]
enum Prerender {
    Url(&'static str),
    Params(&'static str, ParamsFn),
}

/// What `serve` renders when it starts, and the app's embedded files, which an export copies.
struct AppPlan {
    pages: Vec<Prerender>,
    assets: &'static [crate::StaticAsset],
}

impl AppPlan {
    /// Of all `pages`, the static ones without parameters, and those with parameters whose
    /// `params` lists their URLs.
    fn new(pages: &[PageEntry], assets: &'static [crate::StaticAsset]) -> Self {
        let pages = pages
            .iter()
            .filter(|(_, settings, _)| {
                settings.is_some_and(|settings| settings.revalidate.is_none())
            })
            .filter_map(|&(path, _, params)| {
                if !path.contains('{') {
                    Some(Prerender::Url(path))
                } else {
                    params.map(|params| Prerender::Params(path, params))
                }
            })
            .collect();
        Self { pages, assets }
    }
}

/// Ask `router` what it has to prerender. An error is the status something else answered with.
async fn app_plan(router: &axum::Router) -> Result<AppPlan, StatusCode> {
    use tower::ServiceExt;
    let asked = PlanRequest::default();
    let mut request = Request::new(Body::empty());
    *request.uri_mut() = axum::http::Uri::from_static("/_cf/prerender");
    request.extensions_mut().insert(asked.clone());
    let Ok(response) = router.clone().oneshot(request).await;
    lock(&asked.0).take().ok_or_else(|| response.status())
}

/// The URLs of the static pages to render: those without parameters, then every one the
/// `params` functions list. Then the routes whose function failed, with why.
async fn prerender_urls(
    router: &axum::Router,
    plan: &AppPlan,
) -> (Vec<String>, Vec<(&'static str, String)>) {
    let mut urls = Vec::new();
    let mut failed = Vec::new();
    for &page in &plan.pages {
        match page {
            Prerender::Url(path) => urls.push(path.to_owned()),
            Prerender::Params(route, params) => match list_params(router, route, params).await {
                Ok(listed) => {
                    if listed.is_empty() {
                        tracing::warn!(route, "`params` listed no URLs for this static page");
                    }
                    urls.extend(listed);
                }
                Err(error) => {
                    tracing::error!(
                        route,
                        error,
                        "`params` failed: the pages render on their first visit"
                    );
                    failed.push((route, error));
                }
            },
        }
    }
    (urls, failed)
}

/// What [`render_plan`] rendered.
#[derive(Debug, Default)]
pub(crate) struct Prerendered {
    /// The pages kept, each with the copy it rendered.
    kept: Vec<(String, Arc<StoredPage>)>,
    /// The URLs that did not render, or whose page is not kept.
    failed: Vec<String>,
    /// The routes whose `params` function failed, with why.
    unlisted: Vec<(&'static str, String)>,
}

/// Render the static pages of `router`, which keeps them: its first visitors get the copy. A
/// page that fails is only logged, and renders on its first visit.
pub(crate) async fn prerender(router: &axum::Router) -> Prerendered {
    match app_plan(router).await {
        Ok(plan) => render_plan(router, &plan, false).await,
        // Not a generated router: it has no static pages.
        Err(StatusCode::NOT_FOUND) => Prerendered::default(),
        Err(status) => {
            tracing::warn!(
                status = status.as_u16(),
                "a layer around the router answered for it: static pages render on their first \
                 visit"
            );
            Prerendered::default()
        }
    }
}

/// Render the pages of `plan` through `router`: into the cache, or for an export only.
///
/// The copies are taken as each page renders, since the cache is bounded: a site larger than
/// it evicts early pages while later ones render, and an export must still write them.
async fn render_plan(router: &axum::Router, plan: &AppPlan, exporting: bool) -> Prerendered {
    use tower::ServiceExt;
    let (urls, unlisted) = prerender_urls(router, plan).await;
    let renders = urls.into_iter().map(|url| {
        let router = router.clone();
        async move {
            let request = Request::get(url.as_str()).body(Body::empty());
            let Ok(mut request) = request else {
                tracing::warn!(url, "static page has a URL that is not valid");
                return Err(url);
            };
            let exported = exporting.then(Exported::default);
            if let Some(exported) = &exported {
                request.extensions_mut().insert(exported.clone());
            }
            let Ok(response) = router.oneshot(request).await;
            let status = response.status();
            let copy = match exported {
                Some(Exported(copy)) => lock(&copy).take(),
                None => stored_page(&STORE, &format!("page:{url}")).map(|(page, _)| page),
            };
            if let Some(page) = copy {
                tracing::info!(url, "static page rendered");
                Ok((url, page))
            } else {
                tracing::warn!(
                    url,
                    status = status.as_u16(),
                    "static page not kept: it renders on its first visit"
                );
                Err(url)
            }
        }
    });
    let mut rendered = Prerendered {
        unlisted,
        ..Prerendered::default()
    };
    for result in futures_util::future::join_all(renders).await {
        match result {
            Ok(page) => rendered.kept.push(page),
            Err(url) => rendered.failed.push(url),
        }
    }
    rendered
}

/// Render the app's static pages through `router` and write them under `dir` as plain files,
/// with every embedded file of the app beside them: a folder a CDN or any static host can
/// serve. `serve` does this when `COLDFORGE_PRERENDER` names a folder, which `coldforge build
/// --prerender <dir>` sets; tests can call it directly.
///
/// Static pages are those with `#[page(static)]`: without parameters, or at the URLs their
/// `params` function lists. `/` becomes `index.html` and `/blog/first`
/// `blog/first/index.html`. A page with a form is left out, since its CSRF token belongs to one
/// visitor and its action to the server.
///
/// Exporting again into the same folder replaces the earlier export: files it wrote that are no
/// longer part of the app are removed. It knows them from `.coldforge-export.json`, a list it
/// keeps in the folder, so files put there by anything else stay.
///
/// # Errors
///
/// When a layer around the router answers in its place, a `params` function fails, a page does
/// not render (or is not kept), a URL cannot be a
/// file name, two pages or files would be written to one place, or a file cannot be written.
/// Nothing is written until everything has rendered and has a place of its own.
pub async fn export_static(router: axum::Router, dir: &std::path::Path) -> std::io::Result<()> {
    export(&router, dir).await
}

/// [`export_static`], for `serve`.
pub(crate) async fn export(router: &axum::Router, dir: &std::path::Path) -> std::io::Result<()> {
    use std::io;
    let app = app_plan(router).await.map_err(|status| {
        let problem = format!(
            "a layer around the router answered {status} before the app could list its static pages"
        );
        eprintln!("coldforge: {problem}");
        io::Error::other(problem)
    })?;
    let rendered = render_plan(router, &app, true).await;
    if !rendered.unlisted.is_empty() || !rendered.failed.is_empty() {
        let mut problems: Vec<String> = rendered
            .unlisted
            .iter()
            .map(|(route, error)| format!("the `params` function of {route} failed: {error}"))
            .collect();
        if !rendered.failed.is_empty() {
            problems.push(format!(
                "these static pages did not render: {}",
                rendered.failed.join(", ")
            ));
        }
        // The app's `main` may print the error as Rust debug text: say it plainly too.
        for problem in &problems {
            eprintln!("coldforge: {problem}");
        }
        return Err(io::Error::other(problems.join("; ")));
    }

    let mut plan = export::Plan::default();
    let mut pages = 0;
    for (url, page) in &rendered.kept {
        if page.body.contains(FIELDS_MARK) {
            tracing::warn!(
                url,
                "not exported: the page has a form, which needs the server"
            );
            println!("coldforge: {url} not exported: it has a form, which needs the server");
            continue;
        }
        let html = page.body.replace(NONCE_MARK, "").into_bytes();
        plan.add_page(url, html.into())?;
        pages += 1;
    }
    for asset in app.assets {
        for path in std::iter::once(asset.path).chain(asset.hashed) {
            plan.add_file(path, asset.bytes.into())?;
        }
    }
    let removed = plan.write(dir)?;
    println!(
        "coldforge: exported {pages} pages and {} files to {}",
        app.assets.len(),
        dir.display()
    );
    if removed > 0 {
        println!("coldforge: removed {removed} files of the previous export");
    }
    Ok(())
}

/// Whether the cache may keep `response`: a `200` that sets no cookie and is not private.
fn storable(response: &Response) -> bool {
    response.status() == StatusCode::OK
        && !response.headers().contains_key(header::SET_COOKIE)
        && !response
            .headers()
            .get_all(header::CACHE_CONTROL)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .any(|value| {
                value.split(',').any(|part| {
                    matches!(
                        part.trim().to_ascii_lowercase().as_str(),
                        "private" | "no-store" | "no-cache"
                    )
                })
            })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU16, AtomicUsize};

    use axum::Router;
    use axum::routing::get;
    use coldforge_view::HtmlWriter;
    use tower::ServiceExt;

    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    #[tokio::test]
    async fn a_value_is_loaded_once_and_kept_for_its_ttl() {
        tokio::time::pause();
        let loads = AtomicUsize::new(0);
        let load = || async {
            loads.fetch_add(1, Ordering::SeqCst);
            vec![1, 2, 3]
        };
        assert_eq!(cached("ttl", &[], MINUTE, load).await, [1, 2, 3]);
        assert_eq!(cached("ttl", &[], MINUTE, load).await, [1, 2, 3]);
        assert_eq!(loads.load(Ordering::SeqCst), 1);
        tokio::time::advance(MINUTE).await;
        assert_eq!(cached("ttl", &[], MINUTE, load).await, [1, 2, 3]);
        assert_eq!(loads.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn concurrent_misses_share_one_load() {
        let loads = Arc::new(AtomicUsize::new(0));
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                let loads = Arc::clone(&loads);
                tokio::spawn(async move {
                    cached("flight", &[], MINUTE, || async move {
                        loads.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        7_u32
                    })
                    .await
                })
            })
            .collect();
        for task in tasks {
            assert_eq!(task.await.unwrap(), 7);
        }
        assert_eq!(loads.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn failures_are_not_kept() {
        let first: Result<u8, &str> =
            try_cached("fails", &[], MINUTE, || async { Err("down") }).await;
        assert_eq!(first, Err("down"));
        let second: Result<u8, &str> = try_cached("fails", &[], MINUTE, || async { Ok(1) }).await;
        assert_eq!(second, Ok(1));
        let third: Result<u8, &str> = try_cached("fails", &[], MINUTE, || async { Ok(2) }).await;
        assert_eq!(third, Ok(1));
    }

    #[tokio::test]
    async fn revalidating_a_tag_drops_its_values_only() {
        assert_eq!(cached("tag-a", &["fruit"], MINUTE, || async { 1 }).await, 1);
        assert_eq!(cached("tag-b", &["veg"], MINUTE, || async { 1 }).await, 1);
        revalidate_tag("fruit");
        assert_eq!(cached("tag-a", &["fruit"], MINUTE, || async { 2 }).await, 2);
        assert_eq!(cached("tag-b", &["veg"], MINUTE, || async { 2 }).await, 1);
    }

    #[tokio::test]
    async fn a_load_running_when_its_tag_is_revalidated_is_not_kept() {
        let value = cached("racing", &["race"], MINUTE, || async {
            revalidate_tag("race");
            "old"
        })
        .await;
        assert_eq!(value, "old", "the caller still gets what it loaded");
        assert_eq!(
            cached("racing", &["race"], MINUTE, || async { "new" }).await,
            "new"
        );
    }

    #[tokio::test]
    async fn a_key_kept_with_another_type_is_a_miss() {
        assert_eq!(cached("typed", &[], MINUTE, || async { 1_u8 }).await, 1);
        assert_eq!(
            cached("typed", &[], MINUTE, || async { "one" }).await,
            "one"
        );
    }

    // Pages

    static RENDERS: AtomicUsize = AtomicUsize::new(0);

    fn view(markup: &str, form: bool) -> View {
        let mut out = HtmlWriter::new();
        out.raw("<html><body>");
        out.raw(markup);
        if form {
            out.raw("<form>");
            out.form_fields();
            out.raw("</form>");
        }
        out.raw("</body></html>");
        out.finish()
    }

    use coldforge_view::View;

    /// The page: how many times it rendered, and the nonce it was rendered with.
    async fn counted(request: Request) -> Response {
        let n = RENDERS.fetch_add(1, Ordering::SeqCst);
        let (parts, _) = request.into_parts();
        let nonce = parts
            .extensions
            .get::<CspNonce>()
            .map(|n| n.as_str().to_owned())
            .unwrap();
        let form = FormContext::from_parts(&parts);
        let form_page = parts.uri.path().ends_with("form");
        crate::respond(
            Vec::new(),
            view(
                &format!(r#"<p>render {n}</p><script nonce="{nonce}"></script>"#),
                form_page,
            ),
            &form,
        )
    }

    async fn greet(session: Session, request: Request) -> Response {
        let name = session
            .get::<String>("name")
            .unwrap_or_else(|| "stranger".to_owned());
        let (parts, _) = request.into_parts();
        crate::respond(
            Vec::new(),
            view(&format!("<p>hello {name}</p>"), false),
            &FormContext::from_parts(&parts),
        )
    }

    async fn sign_in(session: Session) -> &'static str {
        session.insert("name", "ada").unwrap();
        "ok"
    }

    /// A page with a form inside an `<Await>` block still waiting on its first poll.
    async fn awaiting(request: Request) -> Response {
        let n = RENDERS.fetch_add(1, Ordering::SeqCst);
        let (parts, _) = request.into_parts();
        let block = async move {
            tokio::task::yield_now().await;
            view(&format!("<p>block {n}</p>"), true)
        };
        let page = coldforge_view::Await(
            coldforge_view::AwaitProps::__cf_builder()
                .future(block)
                .children(view("<p>waiting</p>", false))
                .__cf_build(),
        );
        crate::respond(Vec::new(), page, &FormContext::from_parts(&parts))
    }

    /// What `/vanishing` and `/flaky` answer: 0 the page, otherwise that status.
    static VANISHING: AtomicU16 = AtomicU16::new(0);
    static FLAKY: AtomicU16 = AtomicU16::new(0);

    async fn switchable(status: &AtomicU16, request: Request) -> Response {
        match status.load(Ordering::SeqCst) {
            0 => counted(request).await,
            code => StatusCode::from_u16(code).unwrap().into_response(),
        }
    }

    async fn cookie_page() -> Response {
        ([(header::SET_COOKIE, "theme=dark")], "<p>dark</p>").into_response()
    }

    const STATIC: PageCacheLayer = PageCacheLayer(Some(PageCache {
        revalidate: None,
        tags: &["static-tag"],
    }));

    fn app(tags: &'static [&'static str]) -> Router {
        let cache = PageCacheLayer(Some(PageCache {
            revalidate: Some(MINUTE),
            tags,
        }));
        crate::http_layers(
            Router::new()
                .route("/counted", get(counted).layer(cache))
                .route("/counted-form", get(counted).layer(cache))
                .route("/tagged", get(counted).layer(cache))
                .route("/stale", get(counted).layer(cache))
                .route("/greet", get(greet).layer(cache))
                .route("/cookie", get(cookie_page).layer(cache))
                .route("/uncached", get(counted).layer(PageCacheLayer(None)))
                .route("/awaiting", get(awaiting).layer(cache))
                .route("/static", get(counted).layer(STATIC))
                .route("/prerendered", get(counted).layer(STATIC))
                .route("/prerendered/{id}", get(counted).layer(STATIC))
                .route("/prerendered-form", get(counted).layer(STATIC))
                // Evicts another static page from the cache while it renders, as a site larger
                // than the cache would.
                .route(
                    "/prerendered-evicts",
                    get(|request: Request| async move {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        lock(&STORE.entries).remove("page:/prerendered/1");
                        counted(request).await
                    })
                    .layer(STATIC),
                )
                .route(
                    "/vanishing",
                    get(|request| switchable(&VANISHING, request)).layer(cache),
                )
                .route(
                    "/flaky",
                    get(|request| switchable(&FLAKY, request)).layer(cache),
                )
                .route("/sign-in", get(sign_in)),
        )
    }

    struct Reply {
        status: StatusCode,
        headers: HeaderMap,
        body: String,
    }

    async fn send(app: &Router, method: Method, path: &str, cookie: Option<&str>) -> Reply {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        Reply {
            status,
            headers,
            body: String::from_utf8(body.to_vec()).unwrap(),
        }
    }

    async fn get_page(app: &Router, path: &str) -> Reply {
        send(app, Method::GET, path, None).await
    }

    fn how(reply: &Reply) -> &str {
        reply
            .headers
            .get(CACHE_HEADER)
            .map_or("none", |v| v.to_str().unwrap())
    }

    fn csp_nonce(reply: &Reply) -> String {
        let policy = reply.headers[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        let start = policy.find("'nonce-").unwrap() + 7;
        policy[start..].split('\'').next().unwrap().to_owned()
    }

    #[tokio::test]
    async fn a_page_renders_once_and_each_answer_carries_its_own_nonce() {
        let app = app(&[]);
        let first = get_page(&app, "/counted?a").await;
        let second = get_page(&app, "/counted?a").await;
        assert_eq!((how(&first), how(&second)), ("miss", "hit"));
        let render = |reply: &Reply| {
            let after = reply.body.split("<p>").nth(1).unwrap();
            after.split("</p>").next().unwrap().to_owned()
        };
        assert_eq!(render(&first), render(&second));
        for reply in [&first, &second] {
            let nonce = csp_nonce(reply);
            assert!(
                reply.body.contains(&format!(r#"nonce="{nonce}""#)),
                "{}",
                reply.body
            );
            assert!(!reply.body.contains(NONCE_MARK));
        }
        assert_ne!(csp_nonce(&first), csp_nonce(&second));
        // Another query string is another page; HEAD is answered from the GET's copy.
        assert_eq!(how(&get_page(&app, "/counted?b").await), "miss");
        let head = send(&app, Method::HEAD, "/counted?a", None).await;
        assert_eq!((how(&head), head.body.as_str()), ("hit", ""));
        // Without settings, nothing is kept.
        assert_eq!(how(&get_page(&app, "/uncached").await), "none");
    }

    #[tokio::test]
    async fn a_stale_page_is_served_while_it_renders_again() {
        tokio::time::pause();
        let app = app(&[]);
        let first = get_page(&app, "/stale").await;
        tokio::time::advance(MINUTE + Duration::from_secs(1)).await;
        let stale = get_page(&app, "/stale").await;
        assert_eq!(how(&stale), "stale");
        assert_eq!(
            stale.body,
            first.body.replace(&csp_nonce(&first), &csp_nonce(&stale))
        );
        // The background render lands, and the next visitor gets it, fresh.
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        let fresh = get_page(&app, "/stale").await;
        assert_eq!(how(&fresh), "hit");
        assert_ne!(
            fresh.body.split("<p>").nth(1),
            first.body.split("<p>").nth(1),
            "rendered again"
        );
    }

    /// Which render a page is: `render <n>`.
    fn rendered(reply: &Reply) -> &str {
        let after = reply.body.split("<p>").nth(1).unwrap();
        after.split("</p>").next().unwrap()
    }

    async fn settle() {
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn a_page_that_is_gone_when_it_renders_again_is_dropped() {
        tokio::time::pause();
        let app = app(&[]);
        assert_eq!(how(&get_page(&app, "/vanishing").await), "miss");
        VANISHING.store(404, Ordering::SeqCst);
        tokio::time::advance(MINUTE + Duration::from_secs(1)).await;
        // The visitor who finds it stale still gets the old copy, and the refresh finds a 404.
        assert_eq!(how(&get_page(&app, "/vanishing").await), "stale");
        settle().await;
        let after = get_page(&app, "/vanishing").await;
        assert_eq!(
            after.status,
            StatusCode::NOT_FOUND,
            "the old copy is still served"
        );
        assert_ne!(how(&after), "stale");
        // 410 Gone does the same.
        VANISHING.store(0, Ordering::SeqCst);
        assert_eq!(how(&get_page(&app, "/vanishing").await), "miss");
        VANISHING.store(410, Ordering::SeqCst);
        tokio::time::advance(MINUTE + Duration::from_secs(1)).await;
        assert_eq!(how(&get_page(&app, "/vanishing").await), "stale");
        settle().await;
        assert_eq!(get_page(&app, "/vanishing").await.status, StatusCode::GONE);
    }

    #[tokio::test]
    async fn a_failed_render_keeps_the_stale_copy_and_tries_again() {
        tokio::time::pause();
        let app = app(&[]);
        let first = get_page(&app, "/flaky").await;
        assert_eq!(how(&first), "miss");
        FLAKY.store(503, Ordering::SeqCst);
        tokio::time::advance(MINUTE + Duration::from_secs(1)).await;
        assert_eq!(how(&get_page(&app, "/flaky").await), "stale");
        settle().await;
        // Still the old page, still stale: the next request renders again.
        let kept = get_page(&app, "/flaky").await;
        assert_eq!(how(&kept), "stale");
        assert_eq!(kept.status, StatusCode::OK);
        assert_eq!(rendered(&kept), rendered(&first));
        settle().await;
        FLAKY.store(0, Ordering::SeqCst);
        assert_eq!(how(&get_page(&app, "/flaky").await), "stale");
        settle().await;
        let fresh = get_page(&app, "/flaky").await;
        assert_eq!(how(&fresh), "hit");
        assert_ne!(rendered(&fresh), rendered(&first));
    }

    #[tokio::test]
    async fn revalidating_a_tag_renders_the_page_again() {
        let app = app(&["page-tag"]);
        assert_eq!(how(&get_page(&app, "/tagged").await), "miss");
        assert_eq!(how(&get_page(&app, "/tagged").await), "hit");
        revalidate_tag("page-tag");
        assert_eq!(how(&get_page(&app, "/tagged").await), "miss");
    }

    #[tokio::test]
    async fn a_static_page_stays_fresh_until_its_tag_is_revalidated() {
        tokio::time::pause();
        let app = app(&[]);
        assert_eq!(how(&get_page(&app, "/static").await), "miss");
        tokio::time::advance(Duration::from_secs(400 * 86_400)).await;
        assert_eq!(how(&get_page(&app, "/static").await), "hit");
        revalidate_tag("static-tag");
        assert_eq!(how(&get_page(&app, "/static").await), "miss");
        assert_eq!(how(&get_page(&app, "/static").await), "hit");
    }

    /// The state of the test's app: what a database would list, or why it cannot.
    #[derive(Clone)]
    struct Listing(Result<&'static [&'static str], &'static str>);

    #[derive(Clone)]
    struct Rooms(Listing);

    impl axum::extract::FromRef<Listing> for Rooms {
        fn from_ref(state: &Listing) -> Self {
            Self(state.clone())
        }
    }

    /// `app`, answering for its `pages` and `assets` with `state` as the generated router does.
    fn planned(
        app: Router,
        state: Listing,
        pages: &[PageEntry],
        assets: &'static [crate::StaticAsset],
    ) -> Router {
        let pages = pages.to_vec();
        app.layer(axum::middleware::from_fn(
            move |request: Request, next: axum::middleware::Next| {
                let answer = answer_prerender(&request, &state, &pages, assets);
                async move {
                    match answer {
                        Some(response) => response,
                        None => next.run(request).await,
                    }
                }
            },
        ))
    }

    async fn from_a_part_of_the_state(
        axum::extract::State(Rooms(rooms)): axum::extract::State<Rooms>,
    ) -> crate::Result<Vec<&'static str>> {
        rooms.0.map(<[_]>::to_vec).map_err(crate::Error::internal)
    }

    fn listed_rooms(state: &(dyn Any + Send + Sync)) -> ParamsFuture {
        static_params::<Listing, _, _>(from_a_part_of_the_state, state)
    }

    fn listed_nothing(state: &(dyn Any + Send + Sync)) -> ParamsFuture {
        static_params::<Listing, _, _>(|| async { Vec::<String>::new() }, state)
    }

    #[tokio::test]
    async fn params_functions_take_state_or_nothing_and_may_fail() {
        use axum::extract::State;
        let state = Listing(Ok(&["/a"]));
        let state: &(dyn Any + Send + Sync) = &state;
        let list = static_params::<Listing, _, _>(|| async { ["/x", "/y"] }, state).await;
        assert_eq!(list.unwrap(), ["/x", "/y"]);
        let list = static_params::<Listing, _, _>(
            |State(all): State<Listing>| async move { all.0.map(<[_]>::to_vec) },
            state,
        );
        assert_eq!(list.await.unwrap(), ["/a"]);
        assert_eq!(listed_rooms(state).await.unwrap(), ["/a"]);
        let list = static_params::<Listing, _, _>(
            || async { Err::<Vec<String>, _>(std::io::Error::other("no such table")) },
            state,
        );
        assert_eq!(list.await.unwrap_err(), "no such table");
        // The router of an app with another state.
        assert!(listed_rooms(&3_u8).await.is_err());
    }

    #[tokio::test]
    async fn static_pages_are_rendered_before_their_first_visit_and_can_be_exported() {
        let rooms = Listing(Ok(&["/prerendered/1", "/prerendered/b%20c"]));
        static ASSETS: &[crate::StaticAsset] = &[
            crate::StaticAsset {
                path: "/images/logo.svg",
                bytes: b"<svg/>",
                etag: "W/\"1\"",
                immutable: false,
                hashed: Some("/images/logo.0123456789abcdef.svg"),
            },
            // A file's name is not a URL: its percent sign is one (#132).
            crate::StaticAsset {
                path: "/sale%20today.txt",
                bytes: b"half price",
                etag: "W/\"3\"",
                immutable: false,
                hashed: None,
            },
        ];
        let app = planned(
            self::app(&[]),
            rooms.clone(),
            &[
                ("/prerendered", STATIC.0, None),
                ("/prerendered/{id}", STATIC.0, Some(listed_rooms)),
                ("/prerendered-form", STATIC.0, None),
                // Not static, or no list: rendered on their first visit.
                ("/uncached", None, None),
                ("/counted", app_settings(), None),
                ("/static/{id}", STATIC.0, None),
                ("/counted/{id}", app_settings(), Some(listed_nothing)),
            ],
            ASSETS,
        );
        assert_eq!(
            prerender_urls(&app, &app_plan(&app).await.ok().unwrap()).await,
            (
                [
                    "/prerendered",
                    "/prerendered/1",
                    "/prerendered/b%20c",
                    "/prerendered-form"
                ]
                .map(str::to_owned)
                .to_vec(),
                Vec::new()
            )
        );
        let Prerendered { kept, failed, .. } = prerender(&app).await;
        assert_eq!(
            kept.len(),
            4,
            "{:?}",
            kept.iter().map(|(url, _)| url).collect::<Vec<_>>()
        );
        assert!(failed.is_empty(), "{failed:?}");
        for url in ["/prerendered", "/prerendered/1"] {
            let first = get_page(&app, url).await;
            assert_eq!(how(&first), "hit", "{url}");
            // Rendered at start, answered with this visitor's nonce.
            assert!(first.body.contains(&csp_nonce(&first)), "{}", first.body);
            assert!(!first.body.contains(NONCE_MARK));
        }

        let dir = tempfile::tempdir().unwrap();
        export(&app, dir.path()).await.unwrap();
        let read = |file: &str| std::fs::read_to_string(dir.path().join(file)).unwrap();
        assert!(read("prerendered/index.html").contains("<p>render"));
        assert!(read("prerendered/1/index.html").contains("<p>render"));
        assert!(read("prerendered/b c/index.html").contains("<p>render"));
        // No nonce or mark is left in the files, and the page with a form stays on the server.
        assert!(!read("prerendered/index.html").contains(NONCE_MARK));
        assert!(!dir.path().join("prerendered-form").exists());
        assert_eq!(read("images/logo.svg"), "<svg/>");
        assert_eq!(read("images/logo.0123456789abcdef.svg"), "<svg/>");
        assert_eq!(read("sale%20today.txt"), "half price");

        // A page the cache evicts before the export is written is still exported.
        let app = planned(
            self::app(&[]),
            rooms.clone(),
            &[
                ("/prerendered/{id}", STATIC.0, Some(listed_rooms)),
                ("/prerendered-evicts", STATIC.0, None),
            ],
            &[],
        );
        let dir = tempfile::tempdir().unwrap();
        export(&app, dir.path()).await.unwrap();
        assert!(dir.path().join("prerendered/1/index.html").exists());
        assert!(dir.path().join("prerendered-evicts/index.html").exists());

        // Exported again without `/prerendered-evicts`: its file goes.
        let app = planned(
            self::app(&[]),
            rooms.clone(),
            &[("/prerendered/{id}", STATIC.0, Some(listed_rooms))],
            &[],
        );
        export(&app, dir.path()).await.unwrap();
        assert!(dir.path().join("prerendered/1/index.html").exists());
        assert!(!dir.path().join("prerendered-evicts").exists());

        // A public file where a page goes: neither is written over the other.
        static CLASH: &[crate::StaticAsset] = &[crate::StaticAsset {
            path: "/prerendered/index.html",
            bytes: b"<p>a public file</p>",
            etag: "W/\"2\"",
            immutable: false,
            hashed: None,
        }];
        let app = planned(
            self::app(&[]),
            rooms.clone(),
            &[("/prerendered", STATIC.0, None)],
            CLASH,
        );
        let clash = tempfile::tempdir().unwrap();
        let error = export(&app, clash.path()).await.unwrap_err().to_string();
        assert!(
            error.contains("the page /prerendered")
                && error.contains("the file /prerendered/index.html"),
            "{error}"
        );
        assert!(std::fs::read_dir(clash.path()).unwrap().next().is_none());

        // A `params` function that fails says which one and why, and what was exported stays.
        let pages = [
            ("/prerendered", STATIC.0, None),
            (
                "/prerendered/{id}",
                STATIC.0,
                Some(listed_rooms as ParamsFn),
            ),
        ];
        let down = Listing(Err("the database is down"));
        let down = planned(self::app(&[]), down, &pages, &[]);
        let error = export(&down, dir.path()).await.unwrap_err().to_string();
        assert!(
            error.contains("the `params` function of /prerendered/{id} failed")
                && error.contains("the database is down"),
            "{error}"
        );
        assert!(dir.path().join("prerendered/1/index.html").exists());
        // The server starts all the same, with the pages it could list.
        assert_eq!(prerender(&down).await.kept.len(), 1);
        // A layer that answers before the router is named as the reason.
        let locked = planned(self::app(&[]), rooms, &pages, &[]).layer(axum::middleware::from_fn(
            |_: Request, _: axum::middleware::Next| async { StatusCode::UNAUTHORIZED },
        ));
        let error = export(&locked, dir.path()).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("a layer around the router answered 401"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn two_apps_in_one_process_export_their_own_pages_and_files() {
        // Issue #133: the last router made decided what every export wrote. Both apps have a
        // page at `/two-apps`, which the process-wide cache keeps under one key.
        static BLUE: &[crate::StaticAsset] = &[crate::StaticAsset {
            path: "/blue.txt",
            bytes: b"blue",
            etag: "W/\"1\"",
            immutable: false,
            hashed: None,
        }];
        static RED: &[crate::StaticAsset] = &[crate::StaticAsset {
            path: "/red.txt",
            bytes: b"red",
            etag: "W/\"2\"",
            immutable: false,
            hashed: None,
        }];
        let make = |name: &'static str, own: &'static str, assets| {
            let page = move || async move { axum::response::Html(name) };
            let routes = Router::new()
                .route("/two-apps", get(page).layer(STATIC))
                .route(own, get(page).layer(STATIC));
            let pages = [("/two-apps", STATIC.0, None), (own, STATIC.0, None)];
            planned(routes, Listing(Ok(&[])), &pages, assets)
        };
        let blue = make("blue", "/two-apps/blue", BLUE);
        let red = make("red", "/two-apps/red", RED);
        // Blue is running, so its page is the one in the cache.
        assert_eq!(prerender(&blue).await.kept.len(), 2);
        for order in [[&blue, &red], [&red, &blue]] {
            for app in order {
                let name = if std::ptr::eq(app, &raw const blue) {
                    "blue"
                } else {
                    "red"
                };
                let other = if name == "blue" { "red" } else { "blue" };
                let dir = tempfile::tempdir().unwrap();
                export(app, dir.path()).await.unwrap();
                let read = |file: String| std::fs::read_to_string(dir.path().join(file)).unwrap();
                assert_eq!(read("two-apps/index.html".to_owned()), name);
                assert_eq!(read(format!("two-apps/{name}/index.html")), name);
                assert_eq!(read(format!("{name}.txt")), name);
                assert!(!dir.path().join(format!("two-apps/{other}")).exists());
                assert!(!dir.path().join(format!("{other}.txt")).exists());
            }
        }
    }

    #[tokio::test]
    async fn a_page_rendering_while_the_cache_is_cleared_is_not_kept() {
        // Issue #136: markup hot reload clears the cache while an old render still runs. Its
        // own store, since clearing the shared one would disturb the other tests.
        let store: &'static Store = Box::leak(Box::default());
        let markup = Arc::new(Mutex::new("old"));
        let (reached, mut at_gate) = tokio::sync::mpsc::unbounded_channel();
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let service = {
            let (markup, gate) = (Arc::clone(&markup), Arc::clone(&gate));
            tower::service_fn(move |_: Request| {
                let (markup, gate) = (Arc::clone(&markup), Arc::clone(&gate));
                let reached = reached.clone();
                async move {
                    let html = *lock(&markup);
                    reached.send(()).unwrap();
                    gate.acquire().await.unwrap().forget();
                    Ok::<_, Infallible>(html.into_response())
                }
            })
        };
        // Without tags: nothing but the clear can drop it.
        let settings = PageCache {
            revalidate: None,
            tags: &[],
        };
        let visit = || {
            let request = Request::get("/hot").body(Body::empty()).unwrap();
            tokio::spawn(page(store, Some(settings), service.clone(), request))
        };
        let body = async |response: Response| {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 10).await;
            String::from_utf8(bytes.unwrap().to_vec()).unwrap()
        };

        let old = visit();
        at_gate.recv().await.unwrap();
        *lock(&markup) = "new";
        store.clear();
        gate.add_permits(1);
        assert_eq!(body(old.await.unwrap()).await, "old");

        gate.add_permits(1);
        let next = visit().await.unwrap();
        assert_eq!(next.headers()[CACHE_HEADER], "miss");
        assert_eq!(body(next).await, "new");
        // A render that began after the clear is kept.
        let kept = visit().await.unwrap();
        assert_eq!(kept.headers()[CACHE_HEADER], "hit");
        assert_eq!(body(kept).await, "new");
    }

    fn app_settings() -> Option<PageCache> {
        Some(PageCache {
            revalidate: Some(MINUTE),
            tags: &[],
        })
    }

    #[tokio::test]
    async fn a_page_with_await_blocks_is_kept_whole() {
        let app = app(&[]);
        let first = get_page(&app, "/awaiting").await;
        assert_eq!(how(&first), "miss");
        assert!(first.body.contains("<p>block "), "{}", first.body);
        assert!(!first.body.contains("cf-a"), "not streamed: {}", first.body);
        assert!(!first.body.contains("<p>waiting</p>"), "{}", first.body);
        assert!(!first.body.contains(FIELDS_MARK));
        assert!(first.body.contains(r#"name="_cf_csrf""#), "{}", first.body);
        assert!(!first.headers.contains_key("x-accel-buffering"));

        let second = get_page(&app, "/awaiting").await;
        assert_eq!(how(&second), "hit");
        // Rendered once; each visitor has their own token.
        let block = |reply: &Reply| reply.body.split("</p>").next().unwrap().to_owned();
        assert_eq!(block(&first), block(&second));
        assert_ne!(first.body, second.body);
    }

    #[tokio::test]
    async fn a_kept_form_gets_each_visitors_token_and_stays_private() {
        let app = app(&[]);
        let first = get_page(&app, "/counted-form").await;
        let second = get_page(&app, "/counted-form").await;
        assert_eq!(how(&second), "hit");
        let token = |reply: &Reply| {
            let start = reply.body.find(r#"name="_cf_csrf" value=""#).unwrap() + 23;
            reply.body[start..].split('"').next().unwrap().to_owned()
        };
        assert_ne!(
            token(&first),
            token(&second),
            "every visitor has their own token"
        );
        for reply in [&first, &second] {
            assert!(!reply.body.contains(FIELDS_MARK));
            assert_eq!(reply.headers[header::CACHE_CONTROL], "private, no-store");
            let cookie = reply.headers[header::SET_COOKIE].to_str().unwrap();
            assert!(
                cookie.contains(&token(reply)),
                "the cookie matches the field"
            );
        }
        // A visitor who has a token keeps it.
        let cookie = first.headers[header::SET_COOKIE].to_str().unwrap();
        let pair = cookie.split(';').next().unwrap();
        let again = send(&app, Method::GET, "/counted-form", Some(pair)).await;
        assert_eq!(token(&again), token(&first));
        assert!(!again.headers.contains_key(header::SET_COOKIE));
    }

    #[tokio::test]
    async fn a_page_that_reads_the_session_is_kept_only_for_visitors_without_one() {
        let app = app(&[]);
        let first = get_page(&app, "/greet").await;
        assert_eq!(how(&first), "miss");
        assert!(first.body.contains("hello stranger"));
        let hit = get_page(&app, "/greet").await;
        assert_eq!(how(&hit), "hit");
        let varies = |reply: &Reply| {
            reply
                .headers
                .get_all(header::VARY)
                .iter()
                .any(|value| value.to_str().unwrap().contains("cookie"))
        };
        assert!(varies(&hit), "no shared cache keeps it for everyone");
        assert!(!varies(&get_page(&app, "/counted?vary").await));

        let signed_in = get_page(&app, "/sign-in").await;
        let cookie = signed_in.headers[header::SET_COOKIE].to_str().unwrap();
        let pair = cookie.split(';').next().unwrap();
        for _ in 0..2 {
            let mine = send(&app, Method::GET, "/greet", Some(pair)).await;
            assert!(mine.body.contains("hello ada"), "{}", mine.body);
            assert_eq!(mine.headers[header::CACHE_CONTROL], "private, no-store");
        }
        // Ada's page was never kept.
        assert!(
            get_page(&app, "/greet")
                .await
                .body
                .contains("hello stranger")
        );
    }

    #[test]
    fn pages_past_the_byte_budget_push_out_the_oldest() {
        let store = Store::default();
        let page = |n: usize| Entry {
            value: Arc::new(n),
            stored: Instant::now() + Duration::from_secs(n as u64),
            fresh_for: Some(MINUTE),
            expires: None,
            tags: tags(&[]),
            bytes: MAX_PAGE_BYTES_TOTAL / 4,
        };
        for n in 0..6 {
            store.insert(format!("page:/?{n}"), page(n), 0);
        }
        let entries = lock(&store.entries);
        assert_eq!(entries.bytes, MAX_PAGE_BYTES_TOTAL);
        let mut kept: Vec<_> = entries.map.keys().cloned().collect();
        kept.sort();
        assert_eq!(kept, ["page:/?2", "page:/?3", "page:/?4", "page:/?5"]);
    }

    #[tokio::test]
    async fn a_page_that_sets_a_cookie_is_never_kept() {
        let app = app(&[]);
        for _ in 0..2 {
            let reply = get_page(&app, "/cookie").await;
            assert_eq!(how(&reply), "miss");
            assert_eq!(reply.headers[header::SET_COOKIE], "theme=dark");
        }
    }
}
