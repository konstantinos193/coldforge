use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;
use crate::highlight::Lang;

pub fn metadata() -> Metadata {
    Metadata::new().title("Deploying · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("build", "Build a release"),
    ("run", "Run it"),
    ("https", "HTTPS and proxies"),
    ("shutdown", "Restarts and shutdown"),
    ("logs", "Logs and tracing"),
    ("checklist", "Checklist"),
];

const BUILD: &str = "coldforge build
# The whole app, public/ included, is in one file:
# coldforge: built /home/me/my-app/target/release/my-app";

const RUN: &str = "COLDFORGE_SECRET=<your secret> HOST=0.0.0.0 PORT=8080 ./my_app";

const PROXY: &str = "location / {
    proxy_pass http://127.0.0.1:8080;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-Proto $scheme;
}";

const TRACING: &str = r#"// Cargo.toml: tracing-subscriber = "0.3"
#[tokio::main]
async fn main() -> std::io::Result<()> {
    tracing_subscriber::fmt::init();
    coldforge::serve(my_app::router()).await
}"#;

#[page]
fn page() -> View {
    view! {
        <DocPage section="Going to production" title="Deploying" toc={TOC}
            prev={Some((Route::DocsConfiguration, "Configuration"))}
            next={Some((Route::DocsCli, "CLI"))}>
            <p class="lede">
                "A Coldforge app builds into a single executable. There is no Node and no asset "
                "folder to copy: pages, styles and files from public/ are all inside it."
            </p>

            <h2 id="build">"Build a release"</h2>
            <Code lang={Lang::Shell} file="Terminal" code={BUILD} />
            <p>
                "Build on the same operating system and CPU type as the server, or cross-compile "
                "for it. " <code>"coldforge build"</code> " runs " <code>"cargo build --release"</code>
                ", so a plain cargo build works too. A generated Dockerfile is planned for v0.1."
            </p>

            <h2 id="run">"Run it"</h2>
            <p>"Copy the file to the server and start it with its configuration:"</p>
            <Code lang={Lang::Shell} file="Terminal" code={RUN} />
            <p>
                "Run it under your usual process manager, such as systemd or a container "
                "runtime, so it starts on boot and restarts if it stops."
            </p>

            <h2 id="https">"HTTPS and proxies"</h2>
            <p>
                "Put a reverse proxy or load balancer in front for TLS. Have it pass "
                <code>"X-Forwarded-Proto"</code> " or " <code>"Forwarded"</code>
                ", so Coldforge knows the visitor used HTTPS and marks its cookies "
                <code>"Secure"</code> "."
            </p>
            <Code lang={Lang::Plain} file="nginx" code={PROXY} />

            <h2 id="shutdown">"Restarts and shutdown"</h2>
            <p>
                "On Ctrl+C, and on SIGTERM on Unix, the server stops accepting connections and "
                "finishes the requests already running before it exits. With "
                <code>"COLDFORGE_SECRET"</code> " set, forms that visitors opened before a restart "
                "still work after it."
            </p>

            <h2 id="logs">"Logs and tracing"</h2>
            <p>
                "Every request gets an " <code>"x-request-id"</code> " header and an "
                <code>"http.request"</code> " tracing span named after its route template, never "
                "the raw URL. Install a tracing subscriber in main to collect them:"
            </p>
            <Code file="src/main.rs" code={TRACING} />
            <p>
                "Responses are gzip-compressed when the browser accepts it, except responses that "
                "set cookies or are private."
            </p>

            <h2 id="checklist">"Checklist"</h2>
            <ul>
                <li>"Build with " <code>"--release"</code> "."</li>
                <li>"Set " <code>"COLDFORGE_SECRET"</code> " to 32 or more random characters, the same on every instance."</li>
                <li>"Set " <code>"HOST"</code> " and " <code>"PORT"</code> " for your setup."</li>
                <li>"Terminate TLS in front and forward the protocol header."</li>
                <li>"Install a tracing subscriber so errors reach your logs."</li>
            </ul>
        </DocPage>
    }
}
