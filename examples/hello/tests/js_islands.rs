//! M6 acceptance, on the server: `/rooms/{id}` renders the Recharts occupancy chart as a
//! `<cf-js-island>` around its fallback table and loads the npm components' loader; the loader
//! and every chunk it imports are served under content hashes; and pages without a `<JsIsland>`
//! load none of it.
//!
//! That the chart mounts in a browser is checked by `tests/browser/chart.mjs`. The bundle is
//! built by esbuild from `node_modules`: run `npm ci` in `examples/hello` first.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::http::{Request, StatusCode, header};
use hello::AppState;
use tower::ServiceExt;

struct Reply {
    status: StatusCode,
    content_type: String,
    cache_control: String,
    body: String,
}

async fn get(path: &str) -> Reply {
    let response = hello::router()
        .with_state(AppState::demo())
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let header = |name| {
        response
            .headers()
            .get(name)
            .map(|value: &header::HeaderValue| value.to_str().unwrap().to_owned())
            .unwrap_or_default()
    };
    let (content_type, cache_control) =
        (header(header::CONTENT_TYPE), header(header::CACHE_CONTROL));
    let status = response.status();
    let body = to_bytes(response.into_body(), 16 << 20).await.unwrap();
    Reply {
        status,
        content_type,
        cache_control,
        body: String::from_utf8(body.to_vec()).unwrap(),
    }
}

/// The URL in `html` that starts with `prefix`, up to its closing quote.
fn url<'a>(html: &'a str, prefix: &str) -> &'a str {
    let start = html
        .find(prefix)
        .unwrap_or_else(|| panic!("no {prefix} in {html}"));
    let end = html[start..].find(['"', '\'']).unwrap();
    &html[start..start + end]
}

#[tokio::test]
async fn the_room_page_renders_the_chart_over_its_fallback_and_loads_the_loader() {
    let page = get("/rooms/1").await;
    assert_eq!(page.status, StatusCode::OK);
    let html = &page.body;
    assert!(
        html.contains(
            "<cf-js-island style=\"display:block\" data-cf-js=\"./js/Occupancy.jsx\" \
             data-props=\"{&quot;room&quot;:&quot;Garden room&quot;,&quot;weeks&quot;:\
             [{&quot;week&quot;:&quot;W1&quot;,&quot;percent&quot;:80},"
        ),
        "{html}"
    );
    assert!(
        html.contains("data-load=\"visible\" class=\"occupancy\"><table>"),
        "{html}"
    );
    assert!(html.contains("<td>W1</td><td>80%</td>"), "{html}");
    // The Rust island that hears the chart's clicks (`on_js_event`) starts with its prompt.
    assert!(html.contains(r#"data-cf="WeekPicked""#), "{html}");
    assert!(html.contains("Click a bar for its week."), "{html}");
    // The loader is a module script in <head>, next to the islands script (the page also has a
    // counter island).
    let loader = url(html, "/_cf/js/islands.");
    let head = &html[..html.find("</head>").unwrap()];
    assert!(
        head.contains(&format!(
            r#"<script type="module" src="{loader}"></script>"#
        )),
        "{head}"
    );
    assert!(head.contains("/_cf/islands."), "{head}");
}

#[tokio::test]
async fn the_loader_and_its_chunks_are_served_under_content_hashes() {
    let page = get("/rooms/2").await;
    let loader_url = url(&page.body, "/_cf/js/islands.").to_owned();
    let loader = get(&loader_url).await;
    assert_eq!(loader.status, StatusCode::OK);
    assert!(
        loader.content_type.starts_with("text/javascript"),
        "{}",
        loader.content_type
    );
    assert_eq!(loader.cache_control, "public, max-age=31536000, immutable");
    assert!(
        loader.body.contains("\"./js/Occupancy.jsx\""),
        "{}",
        loader.body
    );
    assert!(loader.body.contains("cf-js-island"));

    // Every chunk the loader imports, and every chunk those import, is served.
    let mut pending = vec![loader.body];
    let mut seen = Vec::new();
    while let Some(script) = pending.pop() {
        let mut rest = script.as_str();
        while let Some(at) = rest.find("./chunk.") {
            let chunk = url(rest, "./chunk.").trim_start_matches("./").to_owned();
            rest = &rest[at + 2..];
            if seen.contains(&chunk) {
                continue;
            }
            let reply = get(&format!("/_cf/js/{chunk}")).await;
            assert_eq!(reply.status, StatusCode::OK, "{chunk}");
            assert_eq!(reply.cache_control, "public, max-age=31536000, immutable");
            seen.push(chunk);
            pending.push(reply.body);
        }
    }
    // Recharts, its dependencies and Preact, in chunks of their own.
    assert!(seen.len() >= 2, "{seen:?}");
    assert_eq!(
        get("/_cf/js/chunk.NOTREAL.js").await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn pages_without_npm_components_load_no_loader() {
    for path in ["/", "/counter", "/rooms", "/about"] {
        let page = get(path).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        assert!(
            !page.body.contains("/_cf/js/"),
            "{path} loads the loader: {}",
            page.body
        );
    }
}
