//! The `redis` feature against a real Redis: sessions, pages and values shared by instances,
//! and revalidations that reach every one. Another instance is played by a plain Redis client
//! writing what an instance would.
//!
//! Needs `redis-server` on `PATH`; without it the test says so and passes, unless
//! `COLDFORGE_REQUIRE_REDIS` is set, as in CI.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Tests: panics are failures.

use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use coldforge_server::cache::{self, PageCache, PageCacheLayer};
use coldforge_server::live::Topic;
use coldforge_server::{ClientIp, Live, LiveProps, RedisStore, SessionStore, StaticAsset};
use futures_util::{FutureExt, StreamExt};
use tower::ServiceExt;

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A throwaway Redis on a free port, or `None` without `redis-server`.
async fn start() -> Option<(Server, String)> {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let child = Command::new("redis-server")
        .args([
            "--port",
            &port.to_string(),
            "--save",
            "",
            "--appendonly",
            "no",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let server = Server(child);
    let url = format!("redis://127.0.0.1:{port}");
    for _ in 0..100 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            return Some((server, url));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("redis-server did not start");
}

static RENDERS: AtomicUsize = AtomicUsize::new(0);

async fn page(request: Request) -> String {
    let n = RENDERS.fetch_add(1, Ordering::SeqCst);
    format!("<p>{} render {n}</p>", request.uri().path())
}

/// A page that was there, until it was deleted.
async fn deleted() -> (StatusCode, &'static str) {
    (StatusCode::NOT_FOUND, "<p>gone</p>")
}

fn app() -> Router {
    let cached = PageCacheLayer(Some(PageCache {
        revalidate: Some(Duration::from_secs(60)),
        tags: &["rooms"],
    }));
    let kept_for_good = PageCacheLayer(Some(PageCache {
        revalidate: None,
        tags: &[],
    }));
    coldforge_server::http_layers(
        Router::new()
            .route("/rooms", get(page).layer(cached))
            .route("/other", get(page).layer(cached))
            .route("/deleted", get(deleted).layer(cached))
            .route("/release", get(release).layer(kept_for_good))
            .fallback(|request: Request| async {
                coldforge_server::static_response(request, ASSETS)
            }),
    )
}

/// What this build embeds: the stylesheet the previous release had is not in it.
const ASSETS: &[StaticAsset] = &[StaticAsset {
    path: "/_cf/app.2222222222222222.css",
    bytes: b"h1{color:green}",
    etag: "W/\"2\"",
    immutable: true,
    hashed: None,
}];

/// A static page without tags, inside this release's layout.
async fn release() -> axum::response::Html<&'static str> {
    axum::response::Html(
        "<link rel=\"stylesheet\" href=\"/_cf/app.2222222222222222.css\"><h1>release 2</h1>",
    )
}

async fn visit(path: &str) -> (String, String) {
    let response = app()
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let how = response.headers()[cache::CACHE_HEADER]
        .to_str()
        .unwrap()
        .to_owned();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (how, String::from_utf8(body.to_vec()).unwrap())
}

/// Wait for `check` to hold: messages between instances take a moment.
async fn eventually(mut check: impl AsyncFnMut() -> bool) {
    for _ in 0..100 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never happened");
}

// One test: the cache connects once per process.
#[tokio::test(flavor = "multi_thread")]
async fn instances_share_sessions_pages_values_and_revalidations() {
    let Some((_server, url)) = start().await else {
        // CI installs it, and must not pass without it.
        assert!(
            std::env::var_os("COLDFORGE_REQUIRE_REDIS").is_none(),
            "redis-server is not installed"
        );
        eprintln!("redis-server is not installed: skipping the Redis test");
        return;
    };
    let other = redis::Client::open(url.as_str()).unwrap();
    let mut other = other.get_multiplexed_async_connection().await.unwrap();

    // Sessions: kept, expired and deleted in Redis.
    let store = RedisStore::connect(&url).await.unwrap();
    store
        .save("abc", "{\"n\":1}".to_owned(), Duration::from_secs(60))
        .await
        .unwrap();
    assert_eq!(
        store.load("abc").await.unwrap().as_deref(),
        Some("{\"n\":1}")
    );
    let raw: Option<String> = redis::cmd("GET")
        .arg("cf:session:abc")
        .query_async(&mut other)
        .await
        .unwrap();
    assert_eq!(raw.as_deref(), Some("{\"n\":1}"));
    store.delete("abc").await.unwrap();
    assert_eq!(store.load("abc").await.unwrap(), None);
    store
        .save("brief", "x".to_owned(), Duration::from_millis(50))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(store.load("brief").await.unwrap(), None);
    assert!(RedisStore::connect("not a url").await.is_err());

    cache::connect_redis(&url).await.unwrap();
    assert!(cache::connect_redis(&url).await.is_err(), "connects once");

    // A page rendered here is kept in Redis for the others.
    let (how, body) = visit("/rooms").await;
    assert_eq!(
        (how.as_str(), body.as_str()),
        ("miss", "<p>/rooms render 0</p>")
    );
    // Its key names this build: `cf:page:<release>:/rooms`.
    let keys: Vec<String> = redis::cmd("KEYS")
        .arg("cf:page:*")
        .query_async(&mut other)
        .await
        .unwrap();
    let [key] = keys.as_slice() else {
        panic!("one page is kept: {keys:?}");
    };
    let pages = key.strip_suffix("/rooms").unwrap().to_owned();
    assert_eq!(pages.len(), "cf:page:0123456789abcdef:".len(), "{pages}");
    let kept: Option<String> = redis::cmd("GET")
        .arg(key)
        .query_async(&mut other)
        .await
        .unwrap();
    assert!(kept.unwrap().contains("/rooms render 0"));
    assert_eq!(visit("/rooms").await.0, "hit");

    // A page another instance rendered is served without rendering here.
    let record = serde_json::json!({
        "status": 200,
        "headers": [["content-type", "text/html; charset=utf-8"]],
        "body": "<p>rendered elsewhere</p>",
        "anonymous_only": false,
    });
    let envelope = |versions: Vec<u64>| {
        serde_json::json!({ "versions": versions, "at": 0, "value": record.to_string() })
            .to_string()
    };
    redis::cmd("SET")
        .arg(format!("{pages}/other"))
        .arg(envelope(vec![0]))
        .query_async::<()>(&mut other)
        .await
        .unwrap();
    let renders = RENDERS.load(Ordering::SeqCst);
    // Stored a long time ago: served stale while it renders again here.
    let (how, body) = visit("/other").await;
    assert_eq!(
        (how.as_str(), body.as_str()),
        ("stale", "<p>rendered elsewhere</p>")
    );
    eventually(async || RENDERS.load(Ordering::SeqCst) == renders + 1).await;

    // Another instance revalidates `rooms`: this one drops its copy, and the copy in Redis,
    // stored with the old version, is not served either.
    redis::pipe()
        .cmd("INCR")
        .arg("cf:tag:rooms")
        .ignore()
        .cmd("PUBLISH")
        .arg("cf:revalidate")
        .arg("rooms")
        .ignore()
        .query_async::<()>(&mut other)
        .await
        .unwrap();
    eventually(async || visit("/rooms").await.0 == "miss").await;
    assert_eq!(visit("/rooms").await.0, "hit");
    // A copy stored before that revalidation is never served.
    redis::cmd("SET")
        .arg(format!("{pages}/other"))
        .arg(envelope(vec![0]))
        .query_async::<()>(&mut other)
        .await
        .unwrap();
    cache::revalidate_tag("rooms");
    eventually(async || {
        let version: Option<u64> = redis::cmd("GET")
            .arg("cf:tag:rooms")
            .query_async(&mut other)
            .await
            .unwrap();
        version == Some(2)
    })
    .await;
    let (how, body) = visit("/other").await;
    assert_eq!(how, "miss");
    assert!(body.contains("render"), "{body}");

    // Values: computed once for every instance, dropped with their tag.
    let loads = AtomicUsize::new(0);
    let load = || async {
        loads.fetch_add(1, Ordering::SeqCst);
        vec![1_u32, 2, 3]
    };
    let minute = Duration::from_secs(60);
    assert_eq!(
        cache::shared_cached("beds", &["rooms"], minute, load).await,
        [1, 2, 3]
    );
    assert_eq!(
        cache::shared_cached("beds", &["rooms"], minute, load).await,
        [1, 2, 3]
    );
    assert_eq!(loads.load(Ordering::SeqCst), 1);
    let kept: Option<String> = redis::cmd("GET")
        .arg("cf:data:beds")
        .query_async(&mut other)
        .await
        .unwrap();
    assert!(kept.unwrap().contains("[1,2,3]"));
    redis::cmd("SET")
        .arg("cf:data:beds")
        .arg(serde_json::json!({ "versions": [2], "at": 0, "value": "[7]" }).to_string())
        .query_async::<()>(&mut other)
        .await
        .unwrap();
    assert_eq!(
        cache::shared_cached("beds", &["rooms"], minute, load).await,
        [7]
    );
    cache::revalidate_tag("rooms");
    eventually(async || cache::shared_cached("beds", &["rooms"], minute, load).await == [1, 2, 3])
        .await;
    assert_eq!(loads.load(Ordering::SeqCst), 2);
    let failed: Result<u8, &str> =
        cache::try_shared_cached("flaky", &[], minute, || async { Err("down") }).await;
    assert_eq!(failed, Err("down"));
    let worked: Result<u8, &str> =
        cache::try_shared_cached("flaky", &[], minute, || async { Ok(4) }).await;
    assert_eq!(worked, Ok(4));

    // A page that renders again to a 404 leaves Redis too, so no instance serves the old copy.
    let version: u64 = redis::cmd("GET")
        .arg("cf:tag:rooms")
        .query_async(&mut other)
        .await
        .unwrap();
    redis::cmd("SET")
        .arg(format!("{pages}/deleted"))
        .arg(envelope(vec![version]))
        .query_async::<()>(&mut other)
        .await
        .unwrap();
    assert_eq!(visit("/deleted").await.0, "stale");
    eventually(async || {
        let kept: Option<String> = redis::cmd("GET")
            .arg(format!("{pages}/deleted"))
            .query_async(&mut other)
            .await
            .unwrap();
        kept.is_none()
    })
    .await;

    // A release rolled out beside the previous one: Redis holds that one's copy of a static
    // page, under its own key (and under the one 0.0.9 used). This build
    // renders its own, and has every file it names.
    let previous = serde_json::json!({
        "status": 200,
        "headers": [["content-type", "text/html; charset=utf-8"]],
        "body": "<link rel=\"stylesheet\" href=\"/_cf/app.1111111111111111.css\"><h1>release 1</h1>",
        "anonymous_only": false,
    });
    let previous =
        serde_json::json!({ "versions": [], "at": 0, "value": previous.to_string() }).to_string();
    for key in ["cf:page:1111111111111111:/release", "cf:page:/release"] {
        redis::cmd("SET")
            .arg(key)
            .arg(&previous)
            .query_async::<()>(&mut other)
            .await
            .unwrap();
    }
    let (how, body) = visit("/release").await;
    assert_eq!(how, "miss");
    assert!(body.contains("release 2"), "{body}");
    let stylesheet = body.split('"').nth(3).unwrap();
    let response = app()
        .oneshot(Request::get(stylesheet).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK, "{stylesheet}");
    // The previous release's instances still find theirs.
    let kept: Option<String> = redis::cmd("GET")
        .arg("cf:page:1111111111111111:/release")
        .query_async(&mut other)
        .await
        .unwrap();
    assert!(kept.unwrap().contains("release 1"));

    live_pages_and_events(&mut other).await;
}

/// The next message of a stream of events.
async fn said(stream: &mut axum::body::BodyDataStream) -> String {
    let chunk = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("the stream says something")
        .expect("the stream is open")
        .unwrap();
    String::from_utf8(chunk.to_vec()).unwrap()
}

async fn publish(other: &mut redis::aio::MultiplexedConnection, channel: &str, text: &str) {
    redis::cmd("PUBLISH")
        .arg(channel)
        .arg(text)
        .query_async::<()>(other)
        .await
        .unwrap();
}

/// What changes on one instance reaches the browsers connected to another.
async fn live_pages_and_events(other: &mut redis::aio::MultiplexedConnection) {
    static BOOKED: Topic<String> = Topic::new("booked");

    let block = Live(LiveProps::__cf_builder().tags(["floor"]).__cf_build()).into_html();
    let tag = block
        .split_once("data-cf-live=\"")
        .and_then(|(_, rest)| rest.split_once('"'))
        .unwrap()
        .0
        .to_owned();
    // A page rendered after all that came before this.
    tokio::time::sleep(Duration::from_millis(5)).await;
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    let response = app()
        .oneshot(
            Request::get(format!("/_cf/live?t={tag}&at={at}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let mut page = response.into_body().into_data_stream();
    assert!(said(&mut page).await.starts_with("event: ready\n"));
    publish(other, "cf:revalidate", "another").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(page.next().now_or_never().is_none());
    publish(other, "cf:revalidate", "floor").await;
    assert!(said(&mut page).await.starts_with("event: changed\n"));
    // One revalidated here comes back through Redis, once.
    cache::revalidate_tag("floor");
    assert!(said(&mut page).await.starts_with("event: changed\n"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(page.next().now_or_never().is_none());

    let mut events = BOOKED
        .events(ClientIp(None))
        .into_response()
        .into_body()
        .into_data_stream();
    assert!(said(&mut events).await.starts_with("retry:"));
    publish(other, "cf:events", r#"["booked","\"there\""]"#).await;
    assert_eq!(said(&mut events).await, "data: \"there\"\n\n");
    BOOKED.send(&"here".to_owned());
    assert_eq!(said(&mut events).await, "data: \"here\"\n\n");
}
