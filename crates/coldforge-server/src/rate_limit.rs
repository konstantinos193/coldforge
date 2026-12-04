//! A per-client limit on action posts, against password guessing and form spam.
//!
//! Every client gets a bucket of [`BURST`] posts that refills at [`PER_SECOND`]. A post finding it
//! empty answers `429 Too Many Requests` with `Retry-After`, before the body is read or the
//! action runs. Pages and `route.rs` handlers are not limited.
//!
//! Clients are told apart by [`ClientIp`](crate::ClientIp). IPv6 addresses count per `/64`, the
//! block a single household or server usually gets, so rotating through it does not help. The
//! table holds at most [`MAX_CLIENTS`] buckets; past that, full (idle) ones are dropped first.
//!
//! The limit lives in this process's memory: each instance of the app counts on its own.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, OnceLock};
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

#[derive(Clone, Copy, Debug)]
struct Bucket {
    tokens: f64,
    updated: Instant,
}

/// Token buckets per client.
#[derive(Debug)]
pub(crate) struct Limiter {
    burst: f64,
    per_second: f64,
    max_clients: usize,
    buckets: Mutex<HashMap<IpAddr, Bucket>>,
}

impl Limiter {
    pub(crate) fn new(burst: f64, per_second: f64, max_clients: usize) -> Self {
        Self {
            burst,
            per_second,
            max_clients,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Take a token for `ip` at `now`, or say how long until one is back.
    pub(crate) fn check(&self, ip: IpAddr, now: Instant) -> Result<(), Duration> {
        let key = key(ip);
        let Ok(mut buckets) = self.buckets.lock() else {
            // A panic while holding the lock: limiting is not worth failing every post.
            return Ok(());
        };
        if !buckets.contains_key(&key) && buckets.len() >= self.max_clients {
            let (burst, per_second) = (self.burst, self.per_second);
            buckets.retain(|_, bucket| refilled(*bucket, now, burst, per_second) < burst);
            if buckets.len() >= self.max_clients {
                // Every tracked client is mid-burst: a flood from very many addresses. Let this
                // one through untracked rather than lock real visitors out.
                tracing::warn!("action rate limit table is full");
                return Ok(());
            }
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
}

fn refilled(bucket: Bucket, now: Instant, burst: f64, per_second: f64) -> f64 {
    let elapsed = now.saturating_duration_since(bucket.updated).as_secs_f64();
    (bucket.tokens + elapsed * per_second).min(burst)
}

/// IPv4 as is; IPv6 by its `/64`.
fn key(ip: IpAddr) -> IpAddr {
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
        if let Some(ip) = crate::client_ip::client_ip(request.headers(), request.extensions()) {
            if let Err(wait) = limiter().check(ip, Instant::now()) {
                return too_many(wait);
            }
        }
    }
    next.run(request).await
}

fn too_many(wait: Duration) -> Response {
    let seconds = wait.as_secs().max(1);
    let mut response = (
        StatusCode::TOO_MANY_REQUESTS,
        "Too many submissions. Wait a moment and try again.",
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
        // Both mid-burst, table full: a third is let through untracked.
        limiter.check(ip("192.0.2.3"), start).unwrap();
        assert_eq!(limiter.buckets.lock().unwrap().len(), 2);
        // Later both are idle again and make room.
        let later = start + Duration::from_secs(10);
        limiter.check(ip("192.0.2.3"), later).unwrap();
        assert_eq!(limiter.buckets.lock().unwrap().len(), 1);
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
}
