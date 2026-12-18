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
    ("container", "Container"),
    ("health", "Liveness"),
    ("https", "HTTPS and proxies"),
    ("shutdown", "Restarts and shutdown"),
    ("logs", "Logs and tracing"),
    ("checklist", "Checklist"),
];

const BUILD: &str = "coldforge build
# The whole app, public/ included, is in one file:
# coldforge: built /home/me/my-app/target/release/my-app";

const RUN: &str = "# Supply COLDFORGE_SECRET through your runtime's secret configuration
COLDFORGE_ENV=production HOST=127.0.0.1 PORT=8080 ./my_app";

const CONTAINER: &str = "cargo generate-lockfile
docker build -t my-app .
docker run --env COLDFORGE_SECRET -p 127.0.0.1:8080:8080 my-app";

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

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Going to production" title="Deploying" toc={TOC}
            prev={Some((Route::DocsEncryption, "Security and HTTPS"))}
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
                ". Use " <code>"cargo build --locked --release"</code> " to build from a committed lockfile."
            </p>

            <h2 id="run">"Run it"</h2>
            <p>"Copy the file to the server and start it with its configuration:"</p>
            <Code lang={Lang::Shell} file="Terminal" code={RUN} />
            <p>
                "Run it under your usual process manager, such as systemd or a container "
                "runtime, so it starts on boot and restarts if it stops."
            </p>

            <h2 id="container">"Container"</h2>
            <p>
                <code>"coldforge new"</code> " generates a multi-stage Dockerfile with a non-root "
                "distroless runtime. The image defaults to production mode and port 8080. Export "
                <code>"COLDFORGE_SECRET"</code> " before running the container. Commit "
                <code>"Cargo.lock"</code> " after generating it."
            </p>
            <Code lang={Lang::Shell} file="Terminal" code={CONTAINER} />

            <h2 id="health">"Liveness"</h2>
            <p>
                "Point liveness probes at " <code>"/_cf/health"</code> ". GET and HEAD respond "
                "with 200 outside application middleware. Add a readiness route for checks that "
                "depend on a database or another service."
            </p>
            <p>
                "The production router returns 503 when all handler slots are occupied and 504 "
                "when a handler exceeds its deadline to produce a response. Liveness remains "
                "available at capacity."
            </p>

            <h2 id="https">"HTTPS and proxies"</h2>
            <p>
                "Terminate TLS at a reverse proxy or load balancer. In production mode, Coldforge "
                "always marks framework cookies " <code>"Secure"</code> "."
            </p>
            <Code lang={Lang::Plain} file="nginx" code={PROXY} />
            <p>
                "Or serve HTTPS directly: build with the " <code>"tls"</code> " feature and set "
                <code>"COLDFORGE_TLS_CERT"</code> " and " <code>"COLDFORGE_TLS_KEY"</code>
                " to PEM files. A renewed certificate is picked up without a restart: the files "
                "are checked every minute, and on SIGHUP. A pair that does not fit is logged and "
                "the current one kept."
            </p>

            <h2 id="shutdown">"Restarts and shutdown"</h2>
            <p>
                "On Ctrl+C, and on SIGTERM on Unix, the server stops accepting connections and "
                "waits up to 30 seconds for in-flight requests by default. Change that with "
                <code>"COLDFORGE_SHUTDOWN_TIMEOUT"</code> ". With "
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
                <li>"Set " <code>"COLDFORGE_ENV=production"</code> " and use the same secret of at least 32 bytes on every instance."</li>
                <li>"Set " <code>"HOST"</code> " and " <code>"PORT"</code> " for your setup."</li>
                <li>"Terminate TLS in front and configure a liveness probe."</li>
                <li>"Install a tracing subscriber so errors reach your logs."</li>
                <li>
                    "Running several instances: enable the " <code>"redis"</code> " feature, set "
                    <code>"COLDFORGE_REDIS_URL"</code> " and keep sessions in a "
                    <code>"RedisStore"</code> ", so caches and sessions are shared. See "
                    <a href={Route::DocsCaching}>"Caching and static pages"</a> "."
                </li>
            </ul>
        </DocPage>
    }
}
