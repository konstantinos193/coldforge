//! M3 acceptance: a counter island renders on the server inside its `<cf-island>`, the page
//! loads the islands script, and the script and wasm are served under content hashes. In a
//! release build the whole download stays under the 60 KB (gzip) budget.
//!
//! That the island hydrates in a browser is checked by `tests/browser/counter.mjs`.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use coldforge::axum::body::{Body, to_bytes};
use coldforge::axum::http::{Request, StatusCode, header};
use hello::AppState;
use tower::ServiceExt;

struct Reply {
    status: StatusCode,
    content_type: String,
    cache_control: String,
    body: Vec<u8>,
}

async fn get(path: &str, gzip: bool) -> Reply {
    let mut request = Request::get(path);
    if gzip {
        request = request.header(header::ACCEPT_ENCODING, "gzip");
    }
    let response = hello::router()
        .with_state(AppState::demo())
        .oneshot(request.body(Body::empty()).unwrap())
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
        body: body.to_vec(),
    }
}

fn text(reply: &Reply) -> &str {
    std::str::from_utf8(&reply.body).unwrap()
}

/// The quoted URL starting with `prefix`.
fn url<'a>(html: &'a str, prefix: &str) -> &'a str {
    let start = html
        .find(prefix)
        .unwrap_or_else(|| panic!("no {prefix} in {html}"));
    let end = html[start..].find('"').unwrap();
    &html[start..start + end]
}

#[tokio::test]
async fn the_island_renders_on_the_server_with_its_props_and_markers() {
    let page = get("/counter", false).await;
    assert_eq!(page.status, StatusCode::OK);
    let html = text(&page);
    assert!(
        html.contains(
            r#"<cf-island style="display:contents" data-cf="Counter" data-props="{&quot;start&quot;:3,&quot;step&quot;:1}">"#
        ),
        "{html}"
    );
    // The value, wrapped in the markers hydration finds it by; the reset button starts
    // disabled because the count is at its start.
    assert!(
        html.contains("<output><!--[-->3<!--]--></output>"),
        "{html}"
    );
    assert!(html.contains("Doubled: <!--[-->6<!--]-->"), "{html}");
    assert!(
        html.contains(r#"<button type="button" disabled>Reset</button>"#),
        "{html}"
    );
    // Event handlers leave nothing in the HTML.
    assert!(!html.contains("on:click"), "{html}");
    // Markup outside the island has no markers.
    assert!(html.contains("<h1>An island</h1>"), "{html}");
    assert_eq!(html.matches("<!--[-->").count(), 3, "{html}");
}

#[tokio::test]
async fn only_pages_with_islands_load_the_script() {
    let page = get("/counter", false).await;
    let html = text(&page);
    let script = url(html, "/_cf/islands.");
    assert!(
        html.contains(&format!(
            r#"<script type="module" src="{script}"></script></head>"#
        )),
        "{html}"
    );
    let home = get("/", false).await;
    assert!(!text(&home).contains("/_cf/islands."), "{}", text(&home));
}

#[tokio::test]
async fn the_script_and_wasm_are_served_under_content_hashes() {
    let page = get("/counter", false).await;
    let script_url = url(text(&page), "/_cf/islands.").to_owned();
    let script = get(&script_url, false).await;
    assert_eq!(script.status, StatusCode::OK);
    assert_eq!(script.content_type, "text/javascript");
    assert_eq!(script.cache_control, "public, max-age=31536000, immutable");
    let js = text(&script);
    assert!(js.contains(
        "const __cf_islands = { BookingFields: __cf_island_BookingFields, \
         Checklist: __cf_island_Checklist, ClickCounter: __cf_island_ClickCounter, Counter: __cf_island_Counter, \
         Fields: __cf_island_Fields, IconCounter: __cf_island_IconCounter, \
         IdleCounter: __cf_island_IdleCounter, VisibleCounter: __cf_island_VisibleCounter, \
         WeekPicked: __cf_island_WeekPicked };"
    ));

    let wasm_url = url(js, "/_cf/islands.").to_owned();
    assert!(wasm_url.ends_with(".wasm"), "{wasm_url}");
    let wasm = get(&wasm_url, false).await;
    assert_eq!(wasm.status, StatusCode::OK);
    assert_eq!(wasm.content_type, "application/wasm");
    assert_eq!(wasm.cache_control, "public, max-age=31536000, immutable");
    assert!(wasm.body.starts_with(b"\0asm"));
}

/// The budget from the plan: a hello-world island under 60 KB gzipped, script included. Only a
/// release build is representative: a debug app builds its islands without link-time
/// optimization.
#[cfg(not(debug_assertions))]
#[tokio::test]
async fn the_download_stays_under_budget() {
    const BUDGET: usize = 60 * 1024;
    let page = get("/counter", false).await;
    let script_url = url(text(&page), "/_cf/islands.").to_owned();
    let script = get(&script_url, false).await;
    let wasm_url = url(text(&script), "/_cf/islands.").to_owned();
    let script = get(&script_url, true).await;
    let wasm = get(&wasm_url, true).await;
    let total = script.body.len() + wasm.body.len();
    println!(
        "islands download, gzip: script {} B + wasm {} B = {total} B (budget {BUDGET} B)",
        script.body.len(),
        wasm.body.len()
    );
    assert!(total < BUDGET, "{total} B is over the {BUDGET} B budget");
}

#[tokio::test]
async fn a_list_renders_each_row_as_a_part_inside_the_part_that_shows_it() {
    let page = get("/counter/list", false).await;
    assert_eq!(page.status, StatusCode::OK);
    let html = text(&page);
    // The part that shows or hides the list, the list's own part, then one part per row: the
    // browser finds each row by its markers to match it by key.
    assert!(
        html.contains(
            r#"</p><!--[--><ul><!--[--><!--[--><li data-id="1"><input type="checkbox" aria-label="Done"> <!--[-->Make the beds<!--]--> "#
        ),
        "{html}"
    );
    assert!(
        html.contains(
            r#"<button type="button" class="remove">Remove</button></li><!--]--><!--]--></ul><!--]--><form>"#
        ),
        "{html}"
    );
    assert_eq!(html.matches(r#"<li data-id=""#).count(), 3, "{html}");
}

#[tokio::test]
async fn lazy_islands_say_when_to_load() {
    let page = get("/counter/lazy", false).await;
    assert_eq!(page.status, StatusCode::OK);
    let html = text(&page);
    assert!(
        html.contains(
            r#"<cf-island style="display:contents" data-cf="ClickCounter" data-props="{&quot;start&quot;:0}" data-load="interaction">"#
        ),
        "{html}"
    );
    assert!(
        html.contains(
            r#"<cf-island style="display:contents" data-cf="VisibleCounter" data-props="{&quot;start&quot;:10}" data-load="visible">"#
        ),
        "{html}"
    );
    // The page still loads the script; the script decides when to fetch the wasm.
    assert!(html.contains(r#"<script type="module" src="/_cf/islands."#));
    // An island that loads now carries no data-load.
    assert!(!text(&get("/counter", false).await).contains("data-load"));
}
