use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;

pub fn metadata() -> Metadata {
    Metadata::new().title("Routing · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("creating-a-page", "Creating a page"),
    ("dynamic-segments", "Dynamic segments"),
    ("layouts", "Layouts"),
    ("typed-links", "Typed links and redirects"),
    ("conventions", "File conventions"),
    ("errors", "Error and not-found pages"),
    ("metadata", "Metadata"),
    ("middleware", "Middleware and public files"),
];

const ERROR_TREE: &[TreeRow] = &[
    (0, "app", true, false),
    (1, "layout.rs", false, false),
    (1, "not_found.rs", false, true),
    (1, "error.rs", false, true),
    (1, "rooms", true, false),
    (2, "layout.rs", false, false),
    (2, "not_found.rs", false, true),
    (2, "[id]", true, false),
    (3, "page.rs", false, false),
];

const ERROR_PAGE: &str = r#"#[page]
async fn page(error: PageError) -> View {
    view! {
        <h1>"Something went wrong"</h1>
        <p>{error.status().as_u16()} " " {error.message()}</p>
    }
}"#;

const HOME_TREE: &[TreeRow] = &[(0, "app", true, false), (1, "page.rs", false, true)];

const NESTED_TREE: &[TreeRow] = &[
    (0, "app", true, false),
    (1, "page.rs", false, false),
    (1, "rooms", true, false),
    (2, "page.rs", false, true),
];

const DYNAMIC_TREE: &[TreeRow] = &[
    (0, "app", true, false),
    (1, "rooms", true, false),
    (2, "[id]", true, false),
    (3, "page.rs", false, true),
];

const LAYOUT_TREE: &[TreeRow] = &[
    (0, "app", true, false),
    (1, "layout.rs", false, true),
    (1, "page.rs", false, false),
    (1, "rooms", true, false),
    (2, "layout.rs", false, true),
    (2, "page.rs", false, false),
];

const PAGE: &str = r#"use coldforge::prelude::*;

#[page(static)]
fn page() -> View {
    view! { <h1>"Hello, Coldforge"</h1> }
}"#;

const DYNAMIC: &str = r#"#[page]
async fn page(Path(id): Path<u32>) -> View {
    view! { <h1>"Room " {id}</h1> }
}"#;

const LAYOUT: &str = r#"#[layout]
async fn layout(children: Children) -> View {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head><Head /></head>
            <body>
                <nav><a href={Route::Home}>"Home"</a></nav>
                <main>{children}</main>
            </body>
        </html>
    }
}"#;

const LINKS: &str = r#"<a href={Route::RoomsId { id: 1 }}>"Garden room"</a>

// In an action:
Ok(Redirect::to(Route::Rooms))"#;

const CONVENTIONS: [(&str, &str); 13] = [
    ("page.rs", "A page at the folder's URL. Needs a #[page] function."),
    ("layout.rs", "Wraps every page below it. Needs a #[layout] function that takes Children."),
    ("not_found.rs", "Shown for a 404 from this folder down, and for unknown URLs under it."),
    ("error.rs", "Shown for any other 4xx or 5xx from this folder down."),
    ("route.rs", "Plain handlers named get, post, put and so on. Cannot sit next to page.rs."),
    ("guard.rs", "Decides who gets into this folder and the ones below. Needs a #[guard] function."),
    ("middleware.rs", "At the root of app/. Runs before every request."),
    ("[id]", "A dynamic segment. Its type comes from the page's Path<T> extractor."),
    ("[...slug]", "A catch-all for one or more segments."),
    ("[[...slug]]", "An optional catch-all that also matches the empty path."),
    ("(group)", "Groups folders without adding a URL segment."),
    ("_private", "Not routed. _components folders become modules under crate::_components."),
    ("public/", "Next to app/. Files are served at the root URL and embedded at build time."),
];

const METADATA: &str = r#"pub fn metadata() -> Metadata {
    Metadata::new()
        .title("Rooms")
        .description("Find your room")
        .canonical("/rooms")
}"#;

const ASSET: &str = r#"<img src={coldforge::asset!("/images/card.png")} alt="" />
// src="/images/card.3f9a0c41d2b87e65.png""#;

const MIDDLEWARE: &str = r#"use coldforge::axum::{extract::Request, middleware::Next, response::Response};

pub async fn middleware(request: Request, next: Next) -> Response {
    next.run(request).await
}"#;

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Building your app" title="Routing" toc={TOC}
            prev={Some((Route::Docs, "Installation"))}
            next={Some((Route::DocsLinks, "Faster links"))}>
            <p class="lede">
                "Coldforge uses file-system routing: folders and files in app/ define the URLs. "
                "A build script reads the folder and generates an Axum router and a "
                <code>"Route"</code> " enum with one variant per page."
            </p>

            <h2 id="creating-a-page">"Creating a page"</h2>
            <p>
                "A page is HTML rendered for one URL. Add a " <code>"page.rs"</code>
                " with a " <code>"#[page]"</code> " function to a folder. For the index page:"
            </p>
            <FileTree rows={HOME_TREE} url="/" />
            <Code file="app/page.rs" code={PAGE} />
            <p>"Nested folders become nested URLs:"</p>
            <FileTree rows={NESTED_TREE} url="/rooms" />

            <h2 id="dynamic-segments">"Dynamic segments"</h2>
            <p>
                "Wrap a folder name in square brackets to match any value there. The page reads it "
                "with an Axum " <code>"Path"</code> " extractor, and that type decides the type of "
                "the route's field."
            </p>
            <FileTree rows={DYNAMIC_TREE} url="/rooms/1" />
            <Code file="app/rooms/[id]/page.rs" code={DYNAMIC} />

            <h2 id="layouts">"Layouts"</h2>
            <p>
                "A " <code>"layout.rs"</code> " wraps every page below it. Layouts nest from app/ "
                "down to the page. Every layout and the page of a route run at the same time, then "
                "compose from the inside out, so a slow layout never delays the page's own data."
            </p>
            <FileTree rows={LAYOUT_TREE} url="/rooms" />
            <Code file="app/layout.rs" code={LAYOUT} />

            <h2 id="typed-links">"Typed links and redirects"</h2>
            <p>
                "rooms/[id] with a " <code>"Path<u32>"</code> " extractor becomes "
                <code>"Route::RoomsId { id: u32 }"</code> ". Links and redirects take a Route, so a "
                "typo or a missing parameter does not compile."
            </p>
            <Code code={LINKS} />
            <p>
                "Run " <code>"cargo run -p coldforge-cli -- routes examples/hello"</code>
                " to print the route table, with handlers and action URLs."
            </p>

            <h2 id="conventions">"File conventions"</h2>
            <div class="table">
                <table>
                    <thead><tr><th>"Name"</th><th>"Meaning"</th></tr></thead>
                    <tbody>
                        {CONVENTIONS.iter().map(|(name, meaning)| view! {
                            <tr><td><code>{*name}</code></td><td>{*meaning}</td></tr>
                        }).collect::<Vec<_>>()}
                    </tbody>
                </table>
            </div>
            <p>
                "Mistakes fail the build and name the files involved: two pages on one URL, "
                "different parameter names at one position, a bad folder name or a missing "
                <code>"#[page]"</code> "."
            </p>

            <h2 id="errors">"Error and not-found pages"</h2>
            <p>
                <code>"not_found.rs"</code> " and " <code>"error.rs"</code> " are pages shown in "
                "place of one that failed, from their folder down. A 404, like "
                <code>"Error::not_found()"</code> ", shows the nearest not_found.rs; any other "
                "error shows the nearest error.rs. It renders inside the layouts above it and "
                "keeps the failure's status. A URL that matches nothing shows the not_found.rs of "
                "the deepest folder it falls under."
            </p>
            <FileTree rows={ERROR_TREE} url="/rooms/999" />
            <Code file="app/error.rs" code={ERROR_PAGE} />
            <p>
                "Here /rooms/999 shows rooms/not_found.rs inside both layouts, while /nope shows "
                "the root one. A failing layout falls back to a boundary above its own folder, "
                "since the boundary renders inside that layout. Redirects and form errors pass "
                "through untouched."
            </p>
            <Note>
                <p>
                    <strong>"Good to know: "</strong>
                    "a 5xx never shows its cause. " <code>"error.message()"</code>
                    " is the message given to " <code>"Error::new"</code> " for a 4xx, and the "
                    "status's reason otherwise."
                </p>
            </Note>

            <h2 id="metadata">"Metadata"</h2>
            <p>
                "Put " <code>"<Head />"</code> " in the root layout's head. A page or layout can "
                "export a " <code>"metadata()"</code> " function. Values merge from the outermost "
                "layout down to the page: the child replaces a title or tag with the same key and "
                "inherits the rest. Metadata functions can be async and take extractors."
            </p>
            <Code code={METADATA} />

            <h2 id="middleware">"Middleware and public files"</h2>
            <p>
                <code>"app/middleware.rs"</code> " runs before matching every request, including "
                "actions, public files and 404s. It can reject, redirect, rewrite the URI, or call "
                "the next handler and change the response."
            </p>
            <Code file="app/middleware.rs" code={MIDDLEWARE} />
            <p>
                "Files in public/ get content types, ETags and conditional requests. Routes win "
                "over files with the same path. Hidden files are skipped and symlinks rejected."
            </p>
            <p>
                <code>"asset!"</code> " gives a file's URL with a hash of its contents in the "
                "name. Browsers keep that URL for a year without asking again, and a changed file "
                "gets a new one. The plain URL stays served and revalidates. A missing file is a "
                "compile error."
            </p>
            <Code code={ASSET} />
            <Note>
                <p>
                    <strong>"Good to know: "</strong>
                    "files in public/ are embedded in the binary, so changing one needs a rebuild."
                </p>
            </Note>
        </DocPage>
    }
}
