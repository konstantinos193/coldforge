use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;
use crate::highlight::Lang;

pub fn metadata() -> Metadata {
    Metadata::new().title("Streaming and loading · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("await", "Slow parts with Await"),
    ("order", "In order, without JavaScript"),
    ("loading", "loading.rs"),
    ("deadline", "Deadlines"),
];

const AWAIT: &str = r#"#[page]
async fn page(State(state): State<AppState>, Path(id): Path<u32>) -> View {
    let room = state.room(id).await?;
    view! {
        <h1>{&room.name}</h1>
        <Await future={availability(state.clone(), id)}>
            <p>"Checking availability..."</p>
        </Await>
    }
}

async fn availability(state: AppState, id: u32) -> View {
    let free = state.free_nights(id).await; // slow
    view! { <p>{free} " nights free this month"</p> }
}"#;

const ORDER: &str = r#"[server]
streaming = "in-order"   # "out-of-order" by default"#;

const LOADING: &str = r#"// app/report/loading.rs
#[page(static)]
fn loading() -> View {
    view! { <p class="loading">"Adding up the month..."</p> }
}"#;

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Building your app" title="Streaming and loading" toc={TOC}
            prev={Some((Route::DocsComponents, "Components"))}
            next={Some((Route::DocsActions, "Actions and forms"))}>
            <p class="lede">
                "A page does not wait for its slowest part. The rest is sent at once, and the "
                "slow parts follow in the same response as they finish: no second request, no "
                "loading spinners written by hand."
            </p>

            <h2 id="await">"Slow parts with Await"</h2>
            <p>
                <code>"<Await future={...}>"</code> " runs a future that returns a view. Its "
                "children are the fallback, shown until the view arrives. Blocks run together, "
                "and each is written as soon as it is ready, in whatever order they finish; a "
                "few lines of script move it into place."
            </p>
            <Code code={AWAIT} />

            <h2 id="order">"In order, without JavaScript"</h2>
            <p>
                "With " <code>"streaming = \"in-order\""</code> " the page is written top to "
                "bottom instead, each block in its place as it resolves, while they still run "
                "together. Readers without JavaScript, and crawlers, see every block; the page "
                "waits for the first slow block before the HTML after it."
            </p>
            <Code lang={Lang::Toml} file="coldforge.toml" code={ORDER} />

            <h2 id="loading">"loading.rs"</h2>
            <p>
                "A " <code>"loading.rs"</code> " next to a page is shown in its place, inside "
                "the layouts above it, while the page itself still renders. The page follows in "
                "the same response and replaces it."
            </p>
            <Code file="app/report/loading.rs" code={LOADING} />

            <h2 id="deadline">"Deadlines"</h2>
            <p>
                "In production a request has " <code>"request_timeout_seconds"</code>
                " (60 by default). A block still running then is dropped, and its fallback stays. "
                "A cached page is rendered whole, blocks in place, so every later visitor gets "
                "it at once; see " <a href={Route::DocsCaching}>"Caching"</a> "."
            </p>
        </DocPage>
    }
}
