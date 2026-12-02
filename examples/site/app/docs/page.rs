use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;
use crate::highlight::Lang;

pub fn metadata() -> Metadata {
    Metadata::new().title("Installation · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("requirements", "Requirements"),
    ("run-the-example", "Run the example"),
    ("project-structure", "Project structure"),
    ("start-an-app", "Start an app"),
    ("your-first-page", "Your first page"),
];

const RUN: &str = "git clone https://github.com/konstantinos193/coldforge
cd coldforge
cargo run -p hello";

const STRUCTURE: &[TreeRow] = &[
    (0, "my-app", true, false),
    (1, "app", true, false),
    (2, "layout.rs", false, false),
    (2, "page.rs", false, true),
    (1, "public", true, false),
    (1, "src", true, false),
    (2, "lib.rs", false, false),
    (2, "main.rs", false, false),
    (1, "build.rs", false, false),
    (1, "Cargo.toml", false, false),
];

const CARGO: &str = r#"[dependencies]
coldforge = { path = "../../crates/coldforge" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }

[build-dependencies]
coldforge = { path = "../../crates/coldforge", default-features = false, features = ["build"] }"#;

const BUILD: &str = "fn main() {
    coldforge::build();
}";

const LIB: &str = "coldforge::app!();";

const MAIN: &str = "#[tokio::main]
async fn main() -> std::io::Result<()> {
    coldforge::serve(my_app::router()).await
}";

const PAGE: &str = r#"use coldforge::prelude::*;

#[page]
fn page() -> View {
    view! {
        <h1>"Hello"</h1>
        <p>"Rendered on the server."</p>
    }
}"#;

#[page]
fn page() -> View {
    view! {
        <DocPage section="Getting started" title="Installation" toc={TOC}
            next={Some((Route::DocsRouting, "Routing"))}>
            <p class="lede">
                "Coldforge is pre-alpha and not on crates.io yet. The " <code>"coldforge new"</code>
                " and " <code>"coldforge dev"</code> " commands arrive with the dev loop milestone, "
                "so for now an app lives inside the repository's workspace."
            </p>

            <h2 id="requirements">"Requirements"</h2>
            <ul>
                <li>"Rust 1.85 or newer (edition 2024)."</li>
                <li>"Linux, macOS or Windows. CI runs on all three."</li>
            </ul>

            <h2 id="run-the-example">"Run the example"</h2>
            <Code lang={Lang::Shell} file="Terminal" code={RUN} />
            <p>
                "Open " <code>"http://127.0.0.1:3000/rooms/1"</code> " and send the booking form. Set "
                <code>"HOST"</code> " and " <code>"PORT"</code> " to listen somewhere else."
            </p>

            <h2 id="project-structure">"Project structure"</h2>
            <p>"An app is a normal Cargo package with an app/ folder next to src/."</p>
            <FileTree rows={STRUCTURE} url="/" />
            <ul>
                <li><code>"app/"</code> " holds the routes. Each folder is a URL segment."</li>
                <li><code>"public/"</code> " holds static files, served from the root URL."</li>
                <li><code>"build.rs"</code> " turns app/ into Rust code at build time."</li>
            </ul>

            <h2 id="start-an-app">"Start an app"</h2>
            <p>"Make a folder under examples/. The workspace picks it up automatically."</p>
            <Code lang={Lang::Toml} file="Cargo.toml" code={CARGO} />
            <Code file="build.rs" code={BUILD} />
            <p>
                "The build script scans app/ and writes the routes. " <code>"app!()"</code>
                " includes them and defines " <code>"router()"</code> " and the "
                <code>"Route"</code> " enum. With shared state, write "
                <code>"app!(state = crate::AppState)"</code> "."
            </p>
            <Code file="src/lib.rs" code={LIB} />
            <Code file="src/main.rs" code={MAIN} />

            <h2 id="your-first-page">"Your first page"</h2>
            <Code file="app/page.rs" code={PAGE} />
            <p>
                "Text inside " <code>"view!"</code> " goes in string literals, so spaces and "
                "punctuation come out exactly as written. Everything is HTML-escaped."
            </p>
            <Note>
                <p>
                    <strong>"Good to know: "</strong>
                    "there is no live reload yet. Stop the server and run it again after a change. "
                    "Files in public/ are embedded at build time, so they need a rebuild too."
                </p>
            </Note>
        </DocPage>
    }
}
