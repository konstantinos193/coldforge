use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;
use crate::highlight::Lang;

pub fn metadata() -> Metadata {
    Metadata::new().title("Installation · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("requirements", "Requirements"),
    ("install", "Install the CLI"),
    ("create", "Create a project"),
    ("project-structure", "Project structure"),
    ("your-first-page", "Your first page"),
    ("example", "A bigger example"),
];

const INSTALL: &str = "cargo install coldforge-cli";

/// Without compiling: one static file, from the GitHub release.
const INSTALL_BINARY: &str = "# Linux: the finished command, into cargo's bin folder
name=coldforge-x86_64-unknown-linux-musl
curl -fsSL https://github.com/konstantinos193/coldforge/releases/latest/download/$name.tar.gz \\
  | tar -xz --strip-components 1 -C ~/.cargo/bin $name/coldforge

# Any system, with cargo-binstall
cargo binstall coldforge-cli";

const CREATE: &str = "coldforge new my-app
cd my-app
coldforge dev";

const STRUCTURE: &[TreeRow] = &[
    (0, "my-app", true, false),
    (1, "app", true, false),
    (2, "layout.rs", false, false),
    (2, "page.rs", false, true),
    (1, "public", true, false),
    (2, "styles.css", false, false),
    (1, "src", true, false),
    (2, "lib.rs", false, false),
    (2, "main.rs", false, false),
    (1, "build.rs", false, false),
    (1, "Cargo.toml", false, false),
];

const LIB: &str = "coldforge::app!();";

const MAIN: &str = "#[tokio::main]
async fn main() -> std::io::Result<()> {
    coldforge::serve(my_app::router()).await
}";

const PAGE: &str = r#"use coldforge::prelude::*;

#[page(static)]
fn page() -> View {
    view! {
        <h1>"Hello"</h1>
        <p>"Rendered on the server."</p>
    }
}"#;

const EXAMPLE: &str = "git clone https://github.com/konstantinos193/coldforge
cd coldforge
cargo run -p hello";

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Getting started" title="Installation" toc={TOC}
            next={Some((Route::DocsRouting, "Routing"))}>
            <p class="lede">
                "Install the " <code>"coldforge"</code> " command, create a project, and run it "
                "with live reload. Every 0.1.x release keeps your app working: a breaking change "
                "waits for 0.2."
            </p>

            <h2 id="requirements">"Requirements"</h2>
            <ul>
                <li>"Rust 1.100 or newer."</li>
                <li>"Linux, macOS or Windows. CI runs on all three."</li>
            </ul>

            <h2 id="install">"Install the CLI"</h2>
            <Code lang={Lang::Shell} file="Terminal" code={INSTALL} />
            <p>
                "That compiles it. Each "
                <a href="https://github.com/konstantinos193/coldforge/releases">"release"</a>
                " also has it ready to run for Linux, Windows and macOS, on Intel and ARM (Windows: "
                "Intel only), with a " <code>".sha256"</code> " file next to each:"
            </p>
            <Code lang={Lang::Shell} file="Terminal" code={INSTALL_BINARY} />

            <h2 id="create">"Create a project"</h2>
            <Code lang={Lang::Shell} file="Terminal" code={CREATE} />
            <p>
                "Open " <code>"http://127.0.0.1:3000"</code> ". Edit " <code>"app/page.rs"</code>
                " and save: " <code>"coldforge dev"</code> " rebuilds, restarts the server and "
                "reloads the browser. If the code does not compile, the errors appear over the page "
                "until you fix them."
            </p>

            <h2 id="project-structure">"Project structure"</h2>
            <p>"A project is a normal Cargo package with an app/ folder next to src/."</p>
            <FileTree rows={STRUCTURE} url="/" />
            <ul>
                <li><code>"app/"</code> " holds the routes. Each folder is a URL segment."</li>
                <li><code>"public/"</code> " holds static files, served from the root URL."</li>
                <li><code>"build.rs"</code> " turns app/ into Rust code at build time."</li>
            </ul>
            <p>
                <code>"app!()"</code> " includes the generated code and defines "
                <code>"router()"</code> " and the " <code>"Route"</code> " enum. With shared "
                "state, write " <code>"app!(state = crate::AppState)"</code> "."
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
                    "a save that changes only the HTML shows without a recompile. Any other change "
                    "to Rust code builds the app again first."
                </p>
            </Note>

            <h2 id="example">"A bigger example"</h2>
            <p>"The repository's hello example has nested layouts, dynamic routes and a form:"</p>
            <Code lang={Lang::Shell} file="Terminal" code={EXAMPLE} />
            <p>"Open " <code>"http://127.0.0.1:3000/rooms/1"</code> " and send the booking form."</p>
        </DocPage>
    }
}
