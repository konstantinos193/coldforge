//! A per-client limit on action posts and, when enabled, on `route.rs` handlers: against password
//! guessing, form spam and API scraping.
//!
//! Every client gets a bucket of [`BURST`] posts that refills at [`PER_SECOND`], unless
//! `[rate_limit]` in `coldforge.toml` (or `COLDFORGE_ACTION_BURST` and
//! `COLDFORGE_ACTION_PER_SECOND`) says otherwise. A post finding it empty answers
//! `429 Too Many Requests` with `Retry-After`, before the body is read or the action runs.
//! `route.rs` handlers get a bucket of their own when `handler_burst` (`COLDFORGE_HANDLER_BURST`)
//! is above 0; it is 0, off, by default. Pages are not limited.
//!
//! Clients are told apart by [`ClientIp`](crate::ClientIp). IPv6 addresses count per `/64`, the
//! block a single household or server usually gets, so rotating through it does not help. The
//! table holds at most [`MAX_CLIENTS`] buckets; past that, the fullest (idle) ones are dropped first.
//!
//! The limit lives in this process's memory: each instance of the app counts on its own.

use std::collections::HashMap;
use std::hash::Hash;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

/// Posts a client may send at once.
pub(crate) const BURST: f64 = 20.0;
/// Posts per second a client gets back.
pub(crate) const PER_SECOND: f64 = 1.0;
/// Clients tracked at once.
pub(crate) const MAX_CLIENTS: usize = 100_000;

/// Where actions are mounted (see [`Action::PATH`](crate::Action::PATH)).
const ACTION_PREFIX: &str = "/_cf/action/";

/// A burst and the rate it refills at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Limit {
    pub(crate) burst: f64,
    pub(crate) per_second: f64,
}

/// The limits `serve()` loaded: `None` is off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RateLimits {
    pub(crate) actions: Option<Limit>,
    pub(crate) handlers: Option<Limit>,
}

/// The configured limiters, handed to requests by `serve()`. A router used without it (in tests)
/// limits actions with the defaults and leaves handlers alone.
#[derive(Clone, Debug)]
pub(crate) struct Limiters {
    actions: Option<Arc<Limiter>>,
    handlers: Option<Arc<Limiter>>,
}

impl Limiters {
    pub(crate) fn new(limits: RateLimits) -> Self {
        let make = |limit: Option<Limit>| {
            limit.map(|limit| Arc::new(Limiter::new(limit.burst, limit.per_second, MAX_CLIENTS)))
        };
        Self {
            actions: make(limits.actions),
            handlers: make(limits.handlers),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Bucket {
    tokens: f64,
    updated: Instant,
}

/// Token buckets, one per key: a client's address here, an account in `accounts`.
#[derive(Debug)]
pub(crate) struct Limiter<K = IpAddr> {
    burst: f64,
    per_second: f64,
    max_clients: usize,
    buckets: Mutex<HashMap<K, Bucket>>,
}

impl Limiter {
    /// Take a token for `ip` at `now`, or say how long until one is back.
    pub(crate) fn check(&self, ip: IpAddr, now: Instant) -> Result<(), Duration> {
        self.take(key(ip), now)
    }
}

impl<K: Eq + Hash> Limiter<K> {
    pub(crate) fn new(burst: f64, per_second: f64, max_clients: usize) -> Self {
        Self {
            burst,
            per_second,
            max_clients,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Take a token for `key` at `now`, or say how long until one is back.
    pub(crate) fn take(&self, key: K, now: Instant) -> Result<(), Duration> {
        let Ok(mut buckets) = self.buckets.lock() else {
            // A panic while holding the lock: limiting is not worth failing every post.
            return Ok(());
        };
        if !buckets.contains_key(&key) && buckets.len() >= self.max_clients {
            self.make_room(&mut buckets, now);
        }
        let bucket = buckets.entry(key).or_insert(Bucket {
            tokens: self.burst,
            updated: now,
        });
        let tokens = refilled(*bucket, now, self.burst, self.per_second);
        if tokens >= 1.0 {
            *bucket = Bucket {
                tokens: tokens - 1.0,
                updated: now,
            };
            Ok(())
        } else {
            *bucket = Bucket {
                tokens,
                updated: now,
            };
            Err(Duration::from_secs_f64((1.0 - tokens) / self.per_second))
        }
    }

    /// Forget the idle keys, and at least a tenth of the table: those with the most tokens left,
    /// so whoever used theirs up stays refused however many new keys a flood brings. A tenth at
    /// a time keeps the walk over the table rare.
    fn make_room(&self, buckets: &mut HashMap<K, Bucket>, now: Instant) {
        let tokens = |bucket: &Bucket| refilled(*bucket, now, self.burst, self.per_second);
        buckets.retain(|_, bucket| tokens(bucket) < self.burst);
        let keep = self.max_clients - (self.max_clients / 10).max(1).min(self.max_clients);
        let Some(mut extra) = buckets.len().checked_sub(keep).filter(|extra| *extra > 0) else {
            return;
        };
        tracing::warn!("rate limit table is full: forgetting the clients that used the least");
        let mut left: Vec<f64> = buckets.values().map(tokens).collect();
        let (_, threshold, _) = left.select_nth_unstable_by(extra - 1, |a, b| b.total_cmp(a));
        let threshold = *threshold;
        buckets.retain(|_, bucket| {
            let forget = extra > 0 && tokens(bucket) >= threshold;
            extra -= usize::from(forget);
            !forget
        });
    }
}

fn refilled(bucket: Bucket, now: Instant, burst: f64, per_second: f64) -> f64 {
    let elapsed = now.saturating_duration_since(bucket.updated).as_secs_f64();
    (bucket.tokens + elapsed * per_second).min(burst)
}

/// IPv4 as is; IPv6 by its `/64`.
pub(crate) fn key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => IpAddr::V6((u128::from(v6) & !u128::from(u64::MAX)).into()),
    }
}

fn limiter() -> &'static Limiter {
    static LIMITER: OnceLock<Limiter> = OnceLock::new();
    LIMITER.get_or_init(|| Limiter::new(BURST, PER_SECOND, MAX_CLIENTS))
}

/// The middleware: limit `POST /_cf/action/...` per client.
pub(crate) async fn layer(request: Request, next: Next) -> Response {
    if request.method() == Method::POST && request.uri().path().starts_with(ACTION_PREFIX) {
        let configured = request.extensions().get::<Limiters>();
        let limiter = match configured {
            Some(limiters) => limiters.actions.as_deref(),
            None => Some(limiter()),
        };
        if let Some(limiter) = limiter
            && let Some(ip) = crate::client_ip::client_ip(request.headers(), request.extensions())
            && let Err(wait) = limiter.check(ip, Instant::now())
        {
            return too_many(wait);
        }
    }
    next.run(request).await
}

/// The middleware on every `route.rs` handler: refuse prefetches, and limit it per client when
/// `serve()` was told to.
#[doc(hidden)]
pub async fn handler_layer(request: Request, next: Next) -> Response {
    // A handler is not a page: it must not run because a visitor hovered a link to it.
    if crate::links::is_speculative(request.headers()) {
        return crate::links::refuse();
    }
    if let Some(limiter) = request
        .extensions()
        .get::<Limiters>()
        .and_then(|limiters| limiters.handlers.as_deref())
        && let Some(ip) = crate::client_ip::client_ip(request.headers(), request.extensions())
        && let Err(wait) = limiter.check(ip, Instant::now())
    {
        return too_many(wait);
    }
    next.run(request).await
}

fn too_many(wait: Duration) -> Response {
    let seconds = wait.as_secs().max(1);
    let mut response = (
        StatusCode::TOO_MANY_REQUESTS,
        "Too many requests. Wait a moment and try again.",
    )
        .into_response();
    if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    response
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests: panics are failures.

    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn a_burst_is_allowed_then_refused_then_refilled() {
        let limiter = Limiter::new(3.0, 1.0, 10);
        let start = Instant::now();
        for _ in 0..3 {
            limiter.check(ip("198.51.100.1"), start).unwrap();
        }
        let wait = limiter.check(ip("198.51.100.1"), start).unwrap_err();
        assert_eq!(wait, Duration::from_secs(1));
        // Someone else is not affected.
        limiter.check(ip("198.51.100.2"), start).unwrap();
        // A second later, one more.
        let later = start + Duration::from_secs(1);
        limiter.check(ip("198.51.100.1"), later).unwrap();
        assert!(limiter.check(ip("198.51.100.1"), later).is_err());
        // It never refills past the burst.
        let much_later = start + Duration::from_secs(3600);
        for _ in 0..3 {
            limiter.check(ip("198.51.100.1"), much_later).unwrap();
        }
        assert!(limiter.check(ip("198.51.100.1"), much_later).is_err());
    }

    #[test]
    fn ipv6_counts_per_64() {
        let limiter = Limiter::new(1.0, 1.0, 10);
        let now = Instant::now();
        limiter.check(ip("2001:db8:1:2::1"), now).unwrap();
        assert!(limiter.check(ip("2001:db8:1:2:ffff::9"), now).is_err());
        limiter.check(ip("2001:db8:1:3::1"), now).unwrap();
    }

    #[test]
    fn a_full_table_drops_idle_clients_first_and_never_locks_people_out() {
        let limiter = Limiter::new(2.0, 1.0, 2);
        let start = Instant::now();
        limiter.check(ip("192.0.2.1"), start).unwrap();
        limiter.check(ip("192.0.2.2"), start).unwrap();
        // Both mid-burst, table full: a third takes the place of one of them.
        limiter.check(ip("192.0.2.3"), start).unwrap();
        assert_eq!(limiter.buckets.lock().unwrap().len(), 2);
        // Later both are idle again and make room.
        let later = start + Duration::from_secs(10);
        limiter.check(ip("192.0.2.4"), later).unwrap();
        assert_eq!(limiter.buckets.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_flood_of_new_clients_is_counted_and_frees_nobody_who_is_refused() {
        let limiter = Limiter::new(3.0, 0.001, 20);
        let now = Instant::now();
        let guesser = ip("192.0.2.1");
        for _ in 0..3 {
            limiter.check(guesser, now).unwrap();
        }
        for n in 0..200 {
            let other = ip(&format!("198.51.100.{n}"));
            limiter.check(other, now).unwrap();
            assert!(limiter.check(guesser, now).is_err(), "free after {n}");
            assert!(limiter.buckets.lock().unwrap().len() <= 20);
        }
        // The newest are counted too, which they were not while the table was full.
        let last = ip("203.0.113.1");
        for _ in 0..3 {
            limiter.check(last, now).unwrap();
        }
        assert!(limiter.check(last, now).is_err());
    }

    #[tokio::test]
    async fn only_action_posts_from_known_clients_are_limited() {
        use axum::Router;
        use axum::body::Body;
        use tower::ServiceExt;

        let app = Router::new()
            .route("/_cf/action/abc", axum::routing::post(|| async { "done" }))
            .route("/page", axum::routing::post(|| async { "page" }))
            .layer(axum::middleware::from_fn(layer));
        let post = |path: &str, peer: Option<&str>| {
            let mut request = Request::post(path);
            if let Some(peer) = peer {
                request = request.extension(crate::conn::PeerAddr(
                    format!("{peer}:5000").parse().unwrap(),
                ));
            }
            request.body(Body::empty()).unwrap()
        };
        let mut refused = None;
        for _ in 0..=(BURST as usize) {
            let response = app
                .clone()
                .oneshot(post("/_cf/action/abc", Some("203.0.113.50")))
                .await
                .unwrap();
            if response.status() == StatusCode::TOO_MANY_REQUESTS {
                refused = Some(response);
            }
        }
        let refused = refused.expect("the burst was never limited");
        assert_eq!(refused.headers()[header::RETRY_AFTER], "1");
        // Other paths, and requests with no known client, are not counted.
        for _ in 0..=(BURST as usize) {
            let page = app
                .clone()
                .oneshot(post("/page", Some("203.0.113.50")))
                .await
                .unwrap();
            assert_eq!(page.status(), StatusCode::OK);
            let anonymous = app
                .clone()
                .oneshot(post("/_cf/action/abc", None))
                .await
                .unwrap();
            assert_eq!(anonymous.status(), StatusCode::OK);
        }
    }

    #[tokio::test]
    async fn configured_limits_replace_the_defaults_and_reach_handlers() {
        use axum::body::Body;
        use axum::{Extension, Router};
        use tower::ServiceExt;

        let limits = Limiters::new(RateLimits {
            actions: None,
            handlers: Some(Limit {
                burst: 2.0,
                per_second: 1.0,
            }),
        });
        let app = Router::new()
            .route("/_cf/action/abc", axum::routing::post(|| async { "done" }))
            .route(
                "/api",
                axum::routing::get(|| async { "api" })
                    .route_layer(axum::middleware::from_fn(handler_layer)),
            )
            .layer(axum::middleware::from_fn(layer))
            .layer(Extension(limits));
        let request = |method: Method, path: &str| {
            Request::builder()
                .method(method)
                .uri(path)
                .extension(crate::conn::PeerAddr("203.0.113.60:5000".parse().unwrap()))
                .body(Body::empty())
                .unwrap()
        };
        let mut statuses = Vec::new();
        for _ in 0..3 {
            let response = app
                .clone()
                .oneshot(request(Method::GET, "/api"))
                .await
                .unwrap();
            statuses.push(response.status());
        }
        assert_eq!(
            statuses,
            [
                StatusCode::OK,
                StatusCode::OK,
                StatusCode::TOO_MANY_REQUESTS
            ]
        );
        // Actions were switched off.
        for _ in 0..=(BURST as usize) {
            let response = app
                .clone()
                .oneshot(request(Method::POST, "/_cf/action/abc"))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
        }
    }
}
