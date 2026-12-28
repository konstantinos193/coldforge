use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;
use crate::highlight::Lang;

pub fn metadata() -> Metadata {
    Metadata::new().title("Route handlers · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("handlers", "Writing a handler"),
    ("methods", "HTTP methods"),
    ("pages-or-handlers", "Pages or handlers"),
    ("webhooks", "Webhooks and other callers"),
];

const TREE: &[TreeRow] = &[
    (0, "app", true, false),
    (1, "api", true, false),
    (2, "health", true, false),
    (3, "route.rs", false, true),
];

const HEALTH: &str = r#"/// Liveness check: no layouts, no HTML.
pub async fn get() -> &'static str {
    "ok"
}"#;

const ROOMS: &str = r#"use coldforge::prelude::*;

use crate::AppState;

pub async fn get(State(state): State<AppState>) -> String {
    state.room_names().join("\n")
}

pub async fn delete(State(state): State<AppState>) -> StatusCode {
    state.clear_rooms();
    StatusCode::NO_CONTENT
}"#;

const ROUTES: &str = "METHOD  PATH  SOURCE
GET, HEAD  /  app/page.rs
GET  /api/health  app/api/health/route.rs";

const METHODS: [&str; 7] = ["get", "post", "put", "patch", "delete", "head", "options"];

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Building your app" title="Route handlers" toc={TOC}
            prev={Some((Route::DocsLinks, "Faster links"))}
            next={Some((Route::DocsComponents, "Components"))}>
            <p class="lede">
                "A " <code>"route.rs"</code> " answers a URL with plain handler functions instead of "
                "a page: no layouts and no HTML around it. Use it for APIs, health checks, feeds "
                "and webhooks."
            </p>

            <h2 id="handlers">"Writing a handler"</h2>
            <p>
                "Put a " <code>"route.rs"</code> " in a folder under app/ and give it a public "
                "function named after an HTTP method. The folder decides the URL, exactly as it "
                "does for pages."
            </p>
            <FileTree rows={TREE} url="/api/health" />
            <Code file="app/api/health/route.rs" code={HEALTH} />
            <p>
                "Handlers are ordinary Axum handlers. Arguments are extractors and the return "
                "value is anything that turns into a response, such as a string, a status code "
                "or a full " <code>"Response"</code> "."
            </p>
            <Code file="app/api/rooms/route.rs" code={ROOMS} />
            <p>
                "To answer with JSON, add axum to your Cargo.toml with its " <code>"json"</code>
                " feature and return " <code>"axum::Json"</code> "."
            </p>

            <h2 id="methods">"HTTP methods"</h2>
            <p>"A route.rs can define any of these functions. Each one becomes a method on the URL:"</p>
            <ul class="inline-list">
                {METHODS.iter().map(|method| view! { <li><code>{*method}</code></li> }).collect::<Vec<_>>()}
            </ul>
            <p>
                "A file with none of them fails the build and says which names it expected. "
                "Run " <code>"coldforge routes"</code> " to see what each file answers:"
            </p>
            <Code lang={Lang::Plain} file="coldforge routes" code={ROUTES} />

            <h2 id="pages-or-handlers">"Pages or handlers"</h2>
            <p>
                "A URL is either a page or a handler. A folder with both " <code>"page.rs"</code>
                " and " <code>"route.rs"</code> " fails the build. Pages answer GET and HEAD with "
                "HTML inside their layouts; handlers answer exactly the methods they define."
            </p>

            <h2 id="webhooks">"Webhooks and other callers"</h2>
            <p>
                "Server actions only accept posts from your own pages, because every action checks "
                "a CSRF token. Calls from other sites, such as payment webhooks, belong in a "
                "route.rs, where you verify them yourself, for example with the provider's signature."
            </p>
            <Note>
                <p>
                    <strong>"Good to know: "</strong>
                    "app/middleware.rs runs before handlers too, so authentication or rate limits "
                    "written there also cover your API."
                </p>
            </Note>
        </DocPage>
    }
}
