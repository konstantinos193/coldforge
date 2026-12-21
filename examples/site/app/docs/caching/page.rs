use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;
use crate::highlight::Lang;

pub fn metadata() -> Metadata {
    Metadata::new().title("Caching and static pages · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("pages", "Cached pages"),
    ("data", "Cached data"),
    ("revalidate", "Revalidating"),
    ("static", "Static pages"),
    ("export", "A folder of HTML"),
    ("instances", "Several instances"),
];

const PAGES: &str = r#"#[page(cache(revalidate = "60s", tags = ["rooms"]))]
async fn page(State(db): State<Db>) -> View {
    let rooms = db.rooms().await;
    view! { <ul>{rooms.iter().map(|r| view! { <li>{&r.name}</li> }).collect::<Vec<_>>()}</ul> }
}"#;

const DATA: &str = r#"let free = cached(&format!("free:{id}"), &["rooms"], Duration::from_secs(30), || async {
    db.free_nights(id).await
})
.await;"#;

const REVALIDATE: &str = r#"#[action]
async fn add_room(State(db): State<Db>, Form(room): Form<NewRoom>) -> Result<Redirect> {
    db.insert(room).await?;
    revalidate_tag("rooms");
    Ok(Redirect::to(Route::Rooms))
}"#;

const STATIC: &str = r#"// app/guides/[slug]/page.rs
#[page(static(tags = ["guides"], params = guides))]
async fn page(Path(slug): Path<String>) -> View {
    view! { <h1>{slug}</h1> }
}

async fn guides() -> Vec<crate::Route> {
    ["install", "deploy"]
        .map(|slug| crate::Route::GuidesSlug { slug: slug.to_owned() })
        .into()
}"#;

const PARAMS: &str = r#"async fn products(State(db): State<Db>) -> Result<Vec<crate::Route>> {
    let slugs = db.product_slugs().await?;
    Ok(slugs.into_iter().map(|slug| crate::Route::ProductsSlug { slug }).collect())
}"#;

const EXPORT: &str = "coldforge build --prerender dist
coldforge: built /home/me/my-app/target/release/my-app
coldforge: exported 3 pages and 9 files to /home/me/my-app/dist";

const REDIS: &str = r#"# Cargo.toml
coldforge = { version = "0.0.9", features = ["redis"] }

# every instance
COLDFORGE_REDIS_URL=redis://cache.internal:6379"#;

const SHARED: &str = r#"let report = shared_cached("report", &["bookings"], Duration::from_secs(300), || async {
    db.monthly_report().await // a slow query, now run once for every instance
})
.await;"#;

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Building your app" title="Caching and static pages" toc={TOC}
            prev={Some((Route::DocsNpm, "npm components"))}
            next={Some((Route::DocsTesting, "Testing"))}>
            <p class="lede">
                "A page or a value can be kept in memory and served again, until it is old "
                "enough to render again or an action says what it shows has changed. Pages that "
                "never change render when the server starts, or at build time into plain files."
            </p>

            <h2 id="pages">"Cached pages"</h2>
            <p>
                "A cached page renders once, then is served from memory. After "
                <code>"revalidate"</code> " the old copy is still served while one fresh render "
                "runs in the background. Forms keep working: every visitor gets their own CSRF "
                "token and nonce in the copy. Responses that set a cookie, are private, or show "
                "a signed-in visitor's session are never kept."
            </p>
            <Code file="app/rooms/page.rs" code={PAGES} />

            <h2 id="data">"Cached data"</h2>
            <p>
                <code>"cached"</code> " keeps a value for its time to live; requests that miss "
                "together wait for one load. " <code>"try_cached"</code> " keeps only "
                <code>"Ok"</code> " values."
            </p>
            <Code code={DATA} />

            <h2 id="revalidate">"Revalidating"</h2>
            <p>
                <code>"revalidate_tag"</code> " drops every page and value with the tag; a load "
                "already running is not kept. Call it from the action that changed the data."
            </p>
            <Code code={REVALIDATE} />

            <h2 id="static">"Static pages"</h2>
            <p>
                <code>"#[page(static)]"</code> " keeps a page until a tag drops it. Without "
                "parameters it renders when the server starts, before the first request. With "
                "parameters, " <code>"params"</code> " names an async function listing the URLs "
                "to render at start (any list of " <code>"Route"</code> "s or strings); other "
                "URLs render on their first visit and are kept too."
            </p>
            <Code file="app/guides/[slug]/page.rs" code={STATIC} />
            <p>
                "The list can come from the database the pages read: " <code>"params"</code>
                " may take " <code>"State"</code> ", as a page does, and return a "
                <code>"Result"</code> ". If it fails, the server logs why and starts all the same, "
                "with those pages rendered on their first visit; an export stops and says so."
            </p>
            <Code code={PARAMS} />

            <h2 id="export">"A folder of HTML"</h2>
            <p>
                <code>"coldforge build --prerender <dir>"</code> " writes every static page as "
                <code>"index.html"</code> " in its folder, with every embedded file (styles, "
                "public/, islands, npm chunks) at its URL: a folder any CDN or static host "
                "serves. A page with a form is left out, since its token and action need the "
                "server. Tests can call " <code>"coldforge::cache::export_static"</code> "."
            </p>
            <p>
                "Exporting into the same folder again replaces the last export: pages and files "
                "that are gone from the app go from the folder too. The export lists what it "
                "wrote in " <code>".coldforge-export.json"</code> " there, so files you added "
                "yourself stay. A page and a public file that would land on the same path stop "
                "the export before it writes anything, naming both."
            </p>
            <Code lang={Lang::Plain} file="Terminal" code={EXPORT} />

            <h2 id="instances">"Several instances"</h2>
            <p>
                "Each instance has its own cache. With the " <code>"redis"</code> " feature and "
                <code>"COLDFORGE_REDIS_URL"</code> ", they share it: a page one instance renders "
                "is served by all, and " <code>"revalidate_tag"</code> " reaches every one. Each "
                "keeps its in-memory copies in front of Redis; a revalidation bumps the tag's "
                "version in Redis and is published to the others, and a copy stored under an "
                "older version is never served."
            </p>
            <p>
                "Pages are shared between instances of the same build only. A new release renders "
                "its own, with its own stylesheet and scripts, while the instances it replaces "
                "keep serving theirs. Values, sessions and revalidations carry over."
            </p>
            <Code lang={Lang::Shell} code={REDIS} />
            <p>
                <code>"cached"</code> " values stay in each instance, since they need not "
                "serialize. For values worth computing once for all, "
                <code>"shared_cached"</code> " keeps them in Redis as JSON; without Redis it is "
                <code>"cached"</code> ". Sessions go to Redis with " <code>"RedisStore"</code>
                " (see " <a href={Route::DocsSessions}>"Sessions"</a> ")."
            </p>
            <Code code={SHARED} />
        </DocPage>
    }
}
