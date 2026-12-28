use std::any::Any;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{MatchedPath, Request};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tokio::sync::Semaphore;
use tower_http::catch_panic::CatchPanicLayer;
use tower_http::compression::CompressionLayer;
use tower_http::compression::predicate::{DefaultPredicate, Predicate};
use tower_http::trace::TraceLayer;

pub(crate) const PRIVATE_NO_STORE: HeaderValue = HeaderValue::from_static("private, no-store");

pub(crate) struct ProductionLimits {
    in_flight: Arc<Semaphore>,
    request_timeout: Duration,
}

impl ProductionLimits {
    pub(crate) fn new(max_concurrent: usize, request_timeout: Duration) -> Self {
        Self {
            in_flight: Arc::new(Semaphore::new(max_concurrent)),
            request_timeout,
        }
    }
}

#[doc = "A build-time public asset. Paths are URL paths, bytes are embedded, and ETags are weak SHA-256 validators."]
pub struct StaticAsset {
    #[doc = "The decoded absolute URL path."]
    pub path: &'static str,
    #[doc = "Embedded file contents."]
    pub bytes: &'static [u8],
    #[doc = "The precomputed weak entity tag."]
    pub etag: &'static str,
    /// The URL changes whenever the contents do (`/_cf/styles.<hash>.css`), so browsers may keep
    /// it for a year without asking again.
    pub immutable: bool,
    /// A second URL for the same file with its content hash in the name
    /// (`/images/card.<hash>.png`), served with a year-long cache. `asset!` gives it.
    pub hashed: Option<&'static str>,
}

impl StaticAsset {
    /// Whether this file is served at `path`, and whether that URL is immutable.
    fn matches(&self, path: &str) -> Option<bool> {
        if self.path == path {
            Some(self.immutable)
        } else if self.hashed == Some(path) {
            Some(true)
        } else {
            None
        }
    }
}

/// Whether `request` is for a file in `assets`, or has a path that is not valid UTF-8 once
/// decoded (which [`static_response`] answers with `400`).
pub(crate) fn is_asset_request(request: &Request, assets: &[StaticAsset]) -> bool {
    percent_encoding::percent_decode_str(request.uri().path())
        .decode_utf8()
        .map_or(true, |path| {
            assets.iter().any(|asset| asset.matches(&path).is_some())
        })
}

/// What a `Range` header asks of a file `len` bytes long.
#[derive(Debug, PartialEq, Eq)]
enum ByteRange {
    /// No range, or one this server ignores: answer with the whole file, as RFC 9110 allows
    /// for several ranges, another unit or a malformed header.
    Whole,
    /// One satisfiable range, first and last byte included.
    Part(usize, usize),
    /// A well-formed range that starts past the end: `416`.
    Unsatisfiable,
}

/// Read a `Range` header value for a file of `len` bytes: `bytes=a-b`, `bytes=a-` or
/// `bytes=-n` (the last `n` bytes). A last byte past the end is cut to the end.
fn byte_range(value: &str, len: usize) -> ByteRange {
    let Some(spec) = value.trim().strip_prefix("bytes=") else {
        return ByteRange::Whole;
    };
    let spec = spec.trim();
    if spec.contains(',') {
        return ByteRange::Whole;
    }
    let Some((first, last)) = spec.split_once('-') else {
        return ByteRange::Whole;
    };
    let number = |text: &str| {
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse::<u64>().ok())
            .flatten()
    };
    let len64 = u64::try_from(len).unwrap_or(u64::MAX);
    let (start, end) = match (first.trim(), last.trim()) {
        ("", suffix) => match number(suffix) {
            Some(0) => return ByteRange::Unsatisfiable,
            Some(suffix) => (len64.saturating_sub(suffix), len64.saturating_sub(1)),
            None => return ByteRange::Whole,
        },
        (first, "") => match number(first) {
            Some(start) => (start, len64.saturating_sub(1)),
            None => return ByteRange::Whole,
        },
        (first, last) => match (number(first), number(last)) {
            (Some(start), Some(end)) if start <= end => (start, end.min(len64.saturating_sub(1))),
            _ => return ByteRange::Whole,
        },
    };
    if len == 0 || start >= len64 {
        return ByteRange::Unsatisfiable;
    }
    match (usize::try_from(start), usize::try_from(end)) {
        (Ok(start), Ok(end)) => ByteRange::Part(start, end),
        _ => ByteRange::Unsatisfiable,
    }
}

#[doc = "Serve an embedded public file, supporting GET, HEAD, If-None-Match and a single byte range (`Range: bytes=...`, answered with 206), so audio and video can seek."]
#[must_use]
pub fn static_response(request: Request, assets: &'static [StaticAsset]) -> Response {
    let Ok(path) = percent_encoding::percent_decode_str(request.uri().path()).decode_utf8() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some((asset, immutable)) = assets
        .iter()
        .find_map(|asset| asset.matches(&path).map(|immutable| (asset, immutable)))
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if request.method() != Method::GET && request.method() != Method::HEAD {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            [(header::ALLOW, "GET, HEAD")],
        )
            .into_response();
    }
    let not_modified = request
        .headers()
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|value| {
            value.trim() == "*"
                || value.trim().trim_start_matches("W/") == asset.etag.trim_start_matches("W/")
        });
    // Only a GET is answered in part. With `If-Range` the client wants the part only if the
    // file is unchanged, which a weak ETag cannot promise (RFC 9110, 13.1.5): it gets it whole.
    let range = match request.headers().get(header::RANGE) {
        Some(value)
            if request.method() == Method::GET
                && !not_modified
                && !request.headers().contains_key(header::IF_RANGE) =>
        {
            value.to_str().map_or(ByteRange::Whole, |value| {
                byte_range(value, asset.bytes.len())
            })
        }
        _ => ByteRange::Whole,
    };
    let mut length = asset.bytes.len();
    let mut response = if not_modified {
        StatusCode::NOT_MODIFIED.into_response()
    } else if range == ByteRange::Unsatisfiable {
        let mut response = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
        if let Ok(value) = HeaderValue::from_str(&format!("bytes */{}", asset.bytes.len())) {
            response.headers_mut().insert(header::CONTENT_RANGE, value);
        }
        return response;
    } else if let ByteRange::Part(start, end) = range {
        let Some(part) = asset.bytes.get(start..=end) else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        length = part.len();
        let mut response = Response::new(Body::from(part));
        *response.status_mut() = StatusCode::PARTIAL_CONTENT;
        let Ok(value) =
            HeaderValue::from_str(&format!("bytes {start}-{end}/{}", asset.bytes.len()))
        else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        response.headers_mut().insert(header::CONTENT_RANGE, value);
        response
    } else if request.method() == Method::HEAD {
        Response::new(Body::empty())
    } else {
        Response::new(Body::from(asset.bytes))
    };
    let headers = response.headers_mut();
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    let Ok(etag) = HeaderValue::from_str(asset.etag) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    headers.insert(header::ETAG, etag);
    headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if immutable {
            "public, max-age=31536000, immutable"
        } else {
            "public, max-age=0, must-revalidate"
        }),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    let mime = mime_guess::from_path(asset.path).first_or_octet_stream();
    if mime.essence_str() == "image/svg+xml" {
        // An SVG opened as a page runs its scripts on this site's origin. Sandboxed with no
        // script, it is still an image; `<img>` never ran them anyway.
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox"),
        );
    }
    if !not_modified {
        if let Ok(content_type) = HeaderValue::from_str(mime.as_ref()) {
            headers.insert(header::CONTENT_TYPE, content_type);
        }
        if let Ok(length) = HeaderValue::from_str(&length.to_string()) {
            headers.insert(header::CONTENT_LENGTH, length);
        }
    }
    response
}

#[derive(Clone)]
struct PublicCompression;

impl Predicate for PublicCompression {
    fn should_compress<B: axum::body::HttpBody>(&self, response: &axum::http::Response<B>) -> bool {
        // A part of a file is a range of its plain bytes, so it is never compressed.
        !response.headers().contains_key(header::SET_COOKIE)
            && !response.headers().contains_key(header::CONTENT_RANGE)
            && !response
                .headers()
                .get_all(header::CACHE_CONTROL)
                .iter()
                .filter_map(|value| value.to_str().ok())
                .any(|value| {
                    value.split(',').any(|part| {
                        part.trim().split('=').next().is_some_and(|name| {
                            name.eq_ignore_ascii_case("private")
                                || name.eq_ignore_ascii_case("no-store")
                        })
                    })
                })
            && DefaultPredicate::new().should_compress(response)
    }
}

#[doc = "Install liveness, the islands' CSRF token endpoint, sessions, compression, the action rate limit, request IDs and security headers outside application middleware."]
pub fn http_layers<S: Clone + Send + Sync + 'static>(router: Router<S>) -> Router<S> {
    let health = Router::new()
        .route("/_cf/health", get(liveness))
        .route(crate::csrf::ENDPOINT, get(crate::csrf::endpoint))
        .route(crate::links::RULES, get(crate::links::rules_endpoint))
        .route(
            crate::links::TRANSITIONS,
            get(crate::links::transitions_endpoint),
        )
        .route(crate::live::ENDPOINT, get(crate::live::endpoint))
        .route(crate::live::SCRIPT, get(crate::live::script_endpoint));
    #[cfg(feature = "mail")]
    let health = health.merge(crate::mail::mailbox::routes());
    let router = if crate::dev::templates_file().is_some() {
        // Under `coldforge dev`: markup edited since the build, before anything renders.
        router.layer(from_fn(crate::dev::templates_layer))
    } else {
        router
    };
    router
        // A cancelled handler drops its session changes. Liveness needs neither layer.
        .layer(from_fn(crate::session::layer))
        .layer(from_fn(crate::live::layer))
        .layer(from_fn(limit_application))
        .merge(trace_routes(health))
        .layer(CatchPanicLayer::custom(panic_response))
        .layer(CompressionLayer::new().compress_when(PublicCompression))
        // Before the body is read or the session decrypted.
        .layer(from_fn(crate::rate_limit::layer))
        .layer(from_fn(request_context))
        // Outermost, so every answer gets them: 404s, 429s and errors included.
        .layer(from_fn(crate::headers::layer))
}

/// When a production request must be answered by. A response that streams (a page with
/// `<Await>` blocks) stops waiting for its blocks then.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Deadline(pub(crate) tokio::time::Instant);

/// Lets a request move its own deadline: an action that takes large uploads needs the time to
/// receive one, which the app's request timeout does not know of.
#[derive(Clone, Debug)]
pub(crate) struct MoreTime {
    until: Arc<Mutex<tokio::time::Instant>>,
    request_timeout: Duration,
}

impl MoreTime {
    /// Allow `time` from now, if that is later than the deadline.
    pub(crate) fn allow(&self, time: Duration) {
        let mut until = self.until.lock().unwrap_or_else(PoisonError::into_inner);
        *until = (*until).max(tokio::time::Instant::now() + time);
    }

    /// Back to the app's request timeout, counted from now.
    pub(crate) fn restart(&self) -> Deadline {
        let deadline = tokio::time::Instant::now() + self.request_timeout;
        *self.until.lock().unwrap_or_else(PoisonError::into_inner) = deadline;
        Deadline(deadline)
    }

    fn until(&self) -> tokio::time::Instant {
        *self.until.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

async fn limit_application(mut request: Request, next: Next) -> Response {
    let Some(limits) = request.extensions().get::<Arc<ProductionLimits>>().cloned() else {
        return next.run(request).await;
    };
    let Ok(permit) = Arc::clone(&limits.in_flight).try_acquire_owned() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::CACHE_CONTROL, "no-store")],
            "Service Unavailable",
        )
            .into_response();
    };
    let deadline = tokio::time::Instant::now() + limits.request_timeout;
    request.extensions_mut().insert(Deadline(deadline));
    let more_time = MoreTime {
        until: Arc::new(Mutex::new(deadline)),
        request_timeout: limits.request_timeout,
    };
    request.extensions_mut().insert(more_time.clone());
    let mut answer = std::pin::pin!(next.run(request));
    let answer = loop {
        let until = more_time.until();
        match tokio::time::timeout_at(until, &mut answer).await {
            Err(_) if more_time.until() > until => {}
            answer => break answer,
        }
    };
    match answer {
        // An event stream has limits of its own, and would otherwise hold its permit for good.
        Ok(response)
            if response
                .extensions()
                .get::<crate::live::LongLived>()
                .is_some() =>
        {
            response
        }
        // A body still being produced (a streamed page) counts against the limit until it ends.
        Ok(response)
            if http_body::Body::size_hint(response.body())
                .exact()
                .is_none() =>
        {
            response.map(|body| {
                Body::new(Held {
                    body,
                    _permit: permit,
                })
            })
        }
        Ok(response) => response,
        Err(_) => (
            StatusCode::GATEWAY_TIMEOUT,
            [(header::CACHE_CONTROL, "no-store")],
            "Gateway Timeout",
        )
            .into_response(),
    }
}

/// A response body that keeps its request's concurrency permit until it ends.
struct Held {
    body: Body,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl http_body::Body for Held {
    type Data = axum::body::Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        std::pin::Pin::new(&mut self.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        http_body::Body::is_end_stream(&self.body)
    }

    fn size_hint(&self) -> http_body::SizeHint {
        http_body::Body::size_hint(&self.body)
    }
}

async fn liveness() -> impl IntoResponse {
    ([(header::CACHE_CONTROL, "no-store")], "ok\n")
}

fn panic_response(_: Box<dyn Any + Send>) -> Response {
    tracing::error!("request handler panicked");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        [(header::CACHE_CONTROL, "no-store")],
        "Internal Server Error",
    )
        .into_response()
}

#[doc = "Trace matched route templates rather than user-controlled URL paths or queries."]
pub fn trace_routes<S: Clone + Send + Sync + 'static>(router: Router<S>) -> Router<S> {
    router.layer(
        TraceLayer::new_for_http().make_span_with(|request: &Request| {
            let route = request
                .extensions()
                .get::<MatchedPath>()
                .map_or("<unmatched>", MatchedPath::as_str);
            let request_id = request
                .headers()
                .get("x-request-id")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("");
            tracing::info_span!("http.request", method = %request.method(), route, request_id)
        }),
    )
}

async fn request_context(mut request: Request, next: Next) -> Response {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    static PREFIX: OnceLock<u64> = OnceLock::new();
    let prefix = PREFIX.get_or_init(|| {
        let mut bytes = [0; 8];
        match getrandom::fill(&mut bytes) {
            Ok(()) => u64::from_ne_bytes(bytes),
            Err(_) => u64::from(std::process::id()),
        }
    });
    let id = format!(
        "{prefix:016x}-{:x}",
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    );
    let Ok(id) = HeaderValue::from_str(&id) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    request.headers_mut().insert("x-request-id", id.clone());
    let mut response = next.run(request).await;
    response.headers_mut().insert("x-request-id", id);
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower::ServiceExt;

    static ASSETS: &[StaticAsset] = &[
        StaticAsset {
            path: "/hello.txt",
            bytes: b"hello",
            etag: "W/\"abc\"",
            immutable: false,
            hashed: None,
        },
        StaticAsset {
            path: "/_cf/styles.0123.css",
            bytes: b"body{}",
            etag: "W/\"0123\"",
            immutable: true,
            hashed: None,
        },
    ];

    #[test]
    fn hashed_assets_are_cached_for_a_year_and_others_revalidate() {
        let get = |path| static_response(Request::get(path).body(Body::empty()).unwrap(), ASSETS);
        assert_eq!(
            get("/_cf/styles.0123.css").headers()[header::CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        assert_eq!(
            get("/_cf/styles.0123.css").headers()[header::CONTENT_TYPE],
            "text/css"
        );
        assert_eq!(
            get("/hello.txt").headers()[header::CACHE_CONTROL],
            "public, max-age=0, must-revalidate"
        );
    }

    #[test]
    fn a_public_file_is_also_served_at_its_hashed_url_for_a_year() {
        static PUBLIC: &[StaticAsset] = &[StaticAsset {
            path: "/images/card.png",
            bytes: b"png",
            etag: "W/\"1\"",
            immutable: false,
            hashed: Some("/images/card.0123456789abcdef.png"),
        }];
        let get = |path| static_response(Request::get(path).body(Body::empty()).unwrap(), PUBLIC);
        let plain = get("/images/card.png");
        assert_eq!(
            plain.headers()[header::CACHE_CONTROL],
            "public, max-age=0, must-revalidate"
        );
        let hashed = get("/images/card.0123456789abcdef.png");
        assert_eq!(hashed.status(), StatusCode::OK);
        assert_eq!(
            hashed.headers()[header::CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        assert_eq!(hashed.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(
            get("/images/card.0123456789abcdee.png").status(),
            StatusCode::NOT_FOUND
        );
        let request = Request::get("/images/card.0123456789abcdef.png")
            .body(Body::empty())
            .unwrap();
        assert!(is_asset_request(&request, PUBLIC));
    }

    #[test]
    fn svg_files_are_sandboxed_and_other_files_are_not() {
        static SVG: &[StaticAsset] = &[StaticAsset {
            path: "/pic.svg",
            bytes: b"<svg onload=\"alert(1)\"/>",
            etag: "W/\"1\"",
            immutable: false,
            hashed: None,
        }];
        let get =
            |path, assets| static_response(Request::get(path).body(Body::empty()).unwrap(), assets);
        let csp = get("/pic.svg", SVG).headers()[header::CONTENT_SECURITY_POLICY].clone();
        let csp = csp.to_str().unwrap();
        assert!(
            csp.contains("sandbox") && csp.contains("default-src 'none'"),
            "{csp}"
        );
        assert!(
            !get("/hello.txt", ASSETS)
                .headers()
                .contains_key(header::CONTENT_SECURITY_POLICY)
        );
    }

    #[tokio::test]
    async fn static_files_support_get_head_and_conditional_requests() {
        let request = Request::get("/hello.txt").body(Body::empty()).unwrap();
        let response = static_response(request, ASSETS);
        assert_eq!(response.headers()[header::CONTENT_LENGTH], "5");
        assert_eq!(response.headers()[header::ETAG], "W/\"abc\"");
        assert_eq!(response.headers()[header::VARY], "Accept-Encoding");
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap(),
            "hello"
        );
        let response = static_response(
            Request::head("/hello.txt").body(Body::empty()).unwrap(),
            ASSETS,
        );
        assert_eq!(response.headers()[header::CONTENT_LENGTH], "5");
        assert!(
            axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap()
                .is_empty()
        );
        for condition in ["\"other\", \"abc\"", "W/\"abc\"", "*"] {
            let request = Request::get("/hello.txt")
                .header(header::IF_NONE_MATCH, condition)
                .body(Body::empty())
                .unwrap();
            let response = static_response(request, ASSETS);
            assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
            assert_eq!(response.headers()[header::VARY], "Accept-Encoding");
            assert!(
                axum::body::to_bytes(response.into_body(), 1024)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[test]
    fn range_headers_are_read_as_rfc_9110_says() {
        use ByteRange::{Part, Unsatisfiable, Whole};
        for (value, expected) in [
            ("bytes=0-4", Part(0, 4)),
            ("bytes=2-", Part(2, 9)),
            ("bytes=-3", Part(7, 9)),
            ("bytes=-30", Part(0, 9)),
            ("bytes=5-500", Part(5, 9)),
            ("bytes=9-9", Part(9, 9)),
            (" bytes=1-2 ", Part(1, 2)),
            ("bytes=10-", Unsatisfiable),
            ("bytes=10-20", Unsatisfiable),
            ("bytes=-0", Unsatisfiable),
            // Ignored, so the whole file is sent: several ranges, other units, nonsense.
            ("bytes=0-1,4-5", Whole),
            ("items=0-1", Whole),
            ("bytes=5-2", Whole),
            ("bytes=a-b", Whole),
            ("bytes=-", Whole),
            ("bytes=+1-2", Whole),
            ("bytes=1", Whole),
            ("bytes=99999999999999999999999-", Whole),
        ] {
            assert_eq!(byte_range(value, 10), expected, "{value}");
        }
        assert_eq!(byte_range("bytes=0-", 0), Unsatisfiable);
        assert_eq!(byte_range("bytes=-1", 0), Unsatisfiable);
    }

    #[tokio::test]
    async fn a_single_byte_range_is_answered_with_206_and_its_slice() {
        // Issue #69: browsers seek in audio and video with ranges.
        let ranged = |range: &str| {
            static_response(
                Request::get("/hello.txt")
                    .header(header::RANGE, range)
                    .body(Body::empty())
                    .unwrap(),
                ASSETS,
            )
        };
        let response = ranged("bytes=1-3");
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 1-3/5");
        assert_eq!(response.headers()[header::CONTENT_LENGTH], "3");
        assert_eq!(response.headers()[header::ACCEPT_RANGES], "bytes");
        assert_eq!(response.headers()[header::ETAG], "W/\"abc\"");
        assert_eq!(response.headers()[header::CONTENT_TYPE], "text/plain");
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap(),
            "ell"
        );
        let response = ranged("bytes=-2");
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 3-4/5");
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap(),
            "lo"
        );

        let response = ranged("bytes=5-");
        assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes */5");

        // Several ranges are not supported: the whole file, as a plain GET.
        let response = ranged("bytes=0-0,2-3");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_LENGTH], "5");
        assert!(!response.headers().contains_key(header::CONTENT_RANGE));
    }

    #[tokio::test]
    async fn ranges_leave_head_conditional_and_if_range_requests_whole() {
        let request = |method: Method, extra: &[(header::HeaderName, &str)]| {
            let mut builder = Request::builder()
                .method(method)
                .uri("/hello.txt")
                .header(header::RANGE, "bytes=0-1");
            for (name, value) in extra {
                builder = builder.header(name, *value);
            }
            static_response(builder.body(Body::empty()).unwrap(), ASSETS)
        };
        let head = request(Method::HEAD, &[]);
        assert_eq!(head.status(), StatusCode::OK);
        assert_eq!(head.headers()[header::CONTENT_LENGTH], "5");
        assert_eq!(head.headers()[header::ACCEPT_RANGES], "bytes");
        let cached = request(Method::GET, &[(header::IF_NONE_MATCH, "W/\"abc\"")]);
        assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);
        let resumed = request(Method::GET, &[(header::IF_RANGE, "W/\"abc\"")]);
        assert_eq!(resumed.status(), StatusCode::OK);
        assert_eq!(
            axum::body::to_bytes(resumed.into_body(), 1024)
                .await
                .unwrap(),
            "hello"
        );
    }

    #[tokio::test]
    async fn a_range_is_never_compressed() {
        static BIG: &[StaticAsset] = &[StaticAsset {
            path: "/big.txt",
            bytes: &[b'a'; 4096],
            etag: "W/\"big\"",
            immutable: false,
            hashed: None,
        }];
        let router = http_layers(
            Router::new().fallback(|request: Request| async move { static_response(request, BIG) }),
        );
        let response = router
            .oneshot(
                Request::get("/big.txt")
                    .header(header::ACCEPT_ENCODING, "gzip")
                    .header(header::RANGE, "bytes=0-99")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert!(!response.headers().contains_key(header::CONTENT_ENCODING));
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 1 << 16)
                .await
                .unwrap()
                .len(),
            100
        );
    }

    #[test]
    fn static_paths_cannot_escape_the_asset_table() {
        for path in [
            "/../secret",
            "/%2e%2e/secret",
            "/%5csecret",
            "/.env",
            "/missing",
        ] {
            assert_eq!(
                static_response(Request::get(path).body(Body::empty()).unwrap(), ASSETS).status(),
                StatusCode::NOT_FOUND
            );
        }
        assert_eq!(
            static_response(
                Request::post("/hello.txt").body(Body::empty()).unwrap(),
                ASSETS
            )
            .status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
    }

    #[tokio::test]
    async fn request_ids_are_generated_and_propagated_even_on_not_found() {
        let router = http_layers(Router::new());
        let request = || {
            Request::get("/missing")
                .header("x-request-id", "untrusted")
                .body(Body::empty())
                .unwrap()
        };
        let first = router.clone().oneshot(request()).await.unwrap();
        let second = router.oneshot(request()).await.unwrap();
        assert_eq!(first.status(), StatusCode::NOT_FOUND);
        assert_ne!(first.headers()["x-request-id"], "untrusted");
        assert_ne!(
            first.headers()["x-request-id"],
            second.headers()["x-request-id"]
        );
    }

    #[tokio::test]
    async fn production_limits_reject_busy_requests_and_allow_liveness() {
        let limits = Arc::new(ProductionLimits::new(1, Duration::from_millis(10)));
        let router = http_layers(
            Router::new().fallback(|session: crate::Session| async move {
                session.insert("unfinished", true).unwrap();
                std::future::pending::<StatusCode>().await
            }),
        )
        .layer(axum::Extension(Arc::clone(&limits)));
        let request = |path| Request::get(path).body(Body::empty()).unwrap();
        let permit = limits.in_flight.try_acquire().unwrap();
        for (path, status) in [
            ("/", StatusCode::SERVICE_UNAVAILABLE),
            ("/_cf/health", StatusCode::OK),
        ] {
            let response = router.clone().oneshot(request(path)).await.unwrap();
            assert_eq!(response.status(), status);
            assert!(response.headers().contains_key("x-request-id"));
        }
        drop(permit);
        let response = router.oneshot(request("/")).await.unwrap();
        assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        assert_eq!(limits.in_flight.available_permits(), 1);
    }

    #[tokio::test]
    async fn a_streamed_body_keeps_its_slot_until_it_ends_and_sees_the_deadline() {
        let limits = Arc::new(ProductionLimits::new(1, Duration::from_secs(30)));
        let (send, receive) = tokio::sync::oneshot::channel::<()>();
        let receive = Arc::new(std::sync::Mutex::new(Some(receive)));
        let router = http_layers(Router::new().fallback(move |request: Request| {
            assert!(
                request.extensions().get::<Deadline>().is_some(),
                "the handler sees the request deadline"
            );
            let receive = receive.lock().unwrap().take().unwrap();
            async move {
                let chunks = futures_util::stream::once(async move {
                    let _ = receive.await;
                    Ok::<_, std::convert::Infallible>("done")
                });
                Body::from_stream(chunks)
            }
        }))
        .layer(axum::Extension(Arc::clone(&limits)));
        let response = router
            .oneshot(Request::get("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            limits.in_flight.available_permits(),
            0,
            "held while streaming"
        );
        let _ = send.send(());
        let body = axum::body::to_bytes(response.into_body(), 64)
            .await
            .unwrap();
        assert_eq!(&body[..], b"done");
        assert_eq!(
            limits.in_flight.available_permits(),
            1,
            "released at the end"
        );
    }

    #[tokio::test]
    async fn the_csrf_token_endpoint_is_mounted_for_islands() {
        let response = http_layers(Router::new())
            .oneshot(Request::get("/_cf/csrf").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert!(response.headers().contains_key(header::SET_COOKIE));
        // The usual security headers apply, `nosniff` among them.
        assert_eq!(
            response.headers()[header::X_CONTENT_TYPE_OPTIONS],
            "nosniff"
        );
    }

    #[tokio::test]
    async fn panic_responses_keep_request_ids_and_hide_panic_details() {
        async fn handler() -> &'static str {
            panic!("private application data")
        }
        let response = http_layers(Router::new().route("/", get(handler)))
            .oneshot(Request::get("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert!(response.headers().contains_key("x-request-id"));
        assert_eq!(
            axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap(),
            "Internal Server Error"
        );
    }

    #[tokio::test]
    async fn compression_negotiates_gzip_but_never_compresses_private_forms() {
        let text = "public content ".repeat(200);
        let router = http_layers(
            Router::new()
                .route(
                    "/public",
                    axum::routing::get({
                        let text = text.clone();
                        move || async move { text }
                    }),
                )
                .route(
                    "/private",
                    axum::routing::get(move || async move {
                        (
                            [
                                (header::CACHE_CONTROL, "max-age=0"),
                                (header::CACHE_CONTROL, "private"),
                            ],
                            text,
                        )
                    }),
                ),
        );
        let request = |path| {
            Request::get(path)
                .header(header::ACCEPT_ENCODING, "gzip")
                .body(Body::empty())
                .unwrap()
        };
        let public = router.clone().oneshot(request("/public")).await.unwrap();
        assert_eq!(public.headers()[header::CONTENT_ENCODING], "gzip");
        let private = router.oneshot(request("/private")).await.unwrap();
        assert!(!private.headers().contains_key(header::CONTENT_ENCODING));
    }
}
