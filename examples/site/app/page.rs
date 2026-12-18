use coldforge::prelude::*;

use crate::_components::ui::*;
use crate::{GITHUB, Route};

const PAGE: &str = r#"use coldforge::prelude::*;

use crate::{AppState, Route};

#[page(static)]
async fn page(
    Path(id): Path<u32>,
    State(state): State<AppState>,
) -> Result<View> {
    let room = state.room(id).ok_or_else(Error::not_found)?;
    Ok(view! {
        <h1>{&room.name}</h1>
        <p>{&room.description}</p>
        <a href={Route::Rooms}>"All rooms"</a>
    })
}"#;

const ROUTING_TREE: &[TreeRow] = &[
    (0, "app", true, false),
    (1, "layout.rs", false, false),
    (1, "rooms", true, false),
    (2, "[id]", true, false),
    (3, "page.rs", false, true),
];

/// Smaller features: title, one line, and where to read more.
fn features() -> [(&'static str, &'static str, String); 5] {
    [
        (
            "Parallel layouts",
            "Every layout and the page of a route load at the same time. No request waterfalls.",
            format!("{}#layouts", Route::DocsRouting),
        ),
        (
            "Metadata",
            "Titles, descriptions and Open Graph tags merge from the outer layout down to the page.",
            format!("{}#metadata", Route::DocsRouting),
        ),
        (
            "Middleware",
            "Reject, redirect or rewrite any request before it reaches a route, in plain Axum.",
            format!("{}#middleware", Route::DocsRouting),
        ),
        (
            "Typed components",
            "Components are functions with props. A missing or unknown prop fails to compile.",
            Route::DocsComponents.href(),
        ),
        (
            "Escaped by default",
            "Everything in view! is HTML-escaped unless you explicitly mark it as trusted.",
            Route::DocsComponents.href(),
        ),
    ]
}

const FOUNDATION: [(&str, &str, &str, &str); 3] = [
    (
        "Ax",
        "Axum",
        "The router underneath. Pages, layouts and actions take Axum extractors as they are.",
        "https://docs.rs/axum",
    ),
    (
        "Tk",
        "Tokio",
        "The async runtime. The layouts and page of a route run concurrently on it.",
        "https://tokio.rs",
    ),
    (
        "Sd",
        "serde",
        "Form input and action arguments are plain serde types, validated in plain Rust.",
        "https://serde.rs",
    ),
];

#[page(static)]
fn page() -> View {
    view! {
        <main class="home">
            <section class="hero">
                <img class="hero-mark" src="/mark.svg" alt="" />
                <h1>"The Rust framework for" <br /> "server-first web apps"</h1>
                <p class="hero-lede">
                    "Coldforge turns an app/ folder into typed routes, renders every page to HTML "
                    "on the server, and handles forms with server actions. "
                    <strong>"No Node in production"</strong> " and "
                    <strong>"no JavaScript"</strong> " unless you ask for it."
                </p>
                <div class="hero-actions">
                    <a class="button light" href={Route::Docs}>"Get started"</a>
                    <Command command="coldforge new my-app" />
                </div>
            </section>

            <section class="section">
                <h2 class="section-title">"Everything you need for" <br /> "server-rendered apps"</h2>

                <div class="cards">
                    <a class="card" href={Route::DocsRouting}>
                        <div class="card-visual">
                            <FileTree rows={ROUTING_TREE} url="/rooms/1" />
                        </div>
                        <h3>"File-system routing"</h3>
                        <p>"Folders become URLs. Dynamic segments, catch-alls, route groups and nested layouts, all from app/."</p>
                    </a>
                    <a class="card" href={format!("{}#typed-links", Route::DocsRouting)}>
                        <div class="card-visual">
                            <div class="mini-code">
                                <code>
                                    <span class="tok-tag">"<a"</span> " href={" <span class="tok-type">"Route"</span>
                                    "::" <span class="tok-type">"RoomsId"</span> " { " <span class="squiggle">"idd"</span> ": "
                                    <span class="tok-num">"1"</span> " }}>"
                                </code>
                                <div class="mini-error">
                                    <strong>"error[E0559]"</strong>
                                    ": variant `Route::RoomsId` has no field named `idd`"
                                </div>
                            </div>
                        </div>
                        <h3>"Typed links"</h3>
                        <p>"Every page gets a Route variant. A broken link or a missing parameter is a compile error, not a 404."</p>
                    </a>
                    <a class="card" href={Route::DocsActions}>
                        <div class="card-visual">
                            <div class="flow">
                                <div class="flow-step"><span class="tok-tag">"<form"</span> " method=" <span class="tok-str">"\"post\""</span> ">"</div>
                                <span class="flow-line"></span>
                                <div class="flow-step accent">"POST /_cf/action/42adbdff"</div>
                                <span class="flow-line"></span>
                                <div class="flow-step">"303 See Other"</div>
                            </div>
                        </div>
                        <h3>"Server actions"</h3>
                        <p>"Forms post to #[action] functions with CSRF protection, field errors and redirects. JavaScript optional."</p>
                    </a>
                </div>

                <div class="features">
                    {features().into_iter().map(|(title, text, href)| view! {
                        <a class="feature" href={href}>
                            <h3>{title}</h3>
                            <p>{text}</p>
                        </a>
                    }).collect::<Vec<_>>()}
                    <a class="feature highlight" href={Route::DocsCli}>
                        <h3 class="big">"coldforge dev"</h3>
                        <p>"Rebuild on save, live reload, and compiler errors right in the browser."</p>
                    </a>
                </div>
            </section>

            <section class="section split">
                <div class="split-text">
                    <h2 class="section-title">"A page is an" <br /> "async function"</h2>
                    <p>
                        "Arguments are Axum extractors. The folder rooms/[id] and the "
                        <code>"Path<u32>"</code> " extractor give you "
                        <code>"Route::RoomsId { id: u32 }"</code> ", checked everywhere you link to it."
                    </p>
                    <p>
                        "The layouts around it render at the same time, then everything streams out "
                        "as plain HTML."
                    </p>
                    <a class="text-link" href={Route::DocsRouting}>"Learn about routing"</a>
                </div>
                <Code file="app/rooms/[id]/page.rs" code={PAGE} />
            </section>

            <section class="section">
                <h2 class="section-title">"Built on crates" <br /> "you already know"</h2>
                <div class="foundation">
                    {FOUNDATION.iter().map(|(mono, name, text, href)| view! {
                        <a class="card plain" href={*href}>
                            <span class="mono">{*mono}</span>
                            <h3>{*name}</h3>
                            <p>{*text}</p>
                        </a>
                    }).collect::<Vec<_>>()}
                </div>
            </section>

            <section class="closing">
                <h2>"Start forging."</h2>
                <p>"Install the CLI, create a project, and watch your first page reload as you save."</p>
                <div class="hero-actions">
                    <a class="button light" href={Route::Docs}>"Get started"</a>
                    <a class="button dark" href={GITHUB}>"Star on GitHub"</a>
                </div>
            </section>
        </main>
    }
}
