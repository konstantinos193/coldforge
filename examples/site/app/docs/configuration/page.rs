use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;
use crate::highlight::Lang;

pub fn metadata() -> Metadata {
    Metadata::new().title("Configuration · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("config-file", "Configuration file"),
    ("environment", "Environment variables"),
    ("secret", "COLDFORGE_SECRET"),
    ("address", "HOST and PORT"),
    ("state", "Application state"),
];

const VARIABLES: &[(&str, &str, &str)] = &[
    ("HOST", "127.0.0.1", "The address to listen on. Use 0.0.0.0 to accept outside connections."),
    ("PORT", "3000", "The port to listen on."),
    ("COLDFORGE_ENV", "development", "Production mode requires a secret and sets Secure on framework cookies."),
    ("COLDFORGE_SHUTDOWN_TIMEOUT", "30", "Maximum seconds to wait for in-flight requests during shutdown."),
    ("COLDFORGE_REQUEST_TIMEOUT", "60", "Seconds a production request can spend waiting for the app to return a response."),
    ("COLDFORGE_MAX_CONCURRENT_REQUESTS", "64", "Maximum concurrent application handlers per production process."),
    ("COLDFORGE_MAX_UPLOAD_BYTES", "10485760", "Largest upload an action takes, in bytes, all fields together. Larger ones answer 413."),
    ("COLDFORGE_STREAMING", "out-of-order", "How <Await> blocks are sent. in-order writes each in place, in page order, without a script."),
    ("COLDFORGE_ACTION_BURST", "20", "Action posts a visitor may send at once. 0 turns the action limit off."),
    ("COLDFORGE_ACTION_PER_SECOND", "1.0", "Action posts per second a visitor gets back."),
    ("COLDFORGE_HANDLER_BURST", "0", "Requests to route.rs handlers a visitor may send at once. 0, the default, is no limit."),
    ("COLDFORGE_HANDLER_PER_SECOND", "1.0", "Handler requests per second a visitor gets back."),
    ("COLDFORGE_TRUSTED_PROXIES", "unset", "Your proxies' addresses, so that limits and ClientIp see the visitor behind them."),
    ("COLDFORGE_PREFETCH", "moderate", "How early the browser fetches the page behind a link: off, conservative, moderate or eager."),
    ("COLDFORGE_PAGE_TRANSITIONS", "false", "Cross-fade from one page to the next."),
    ("COLDFORGE_URL", "http://HOST:PORT", "The app's own address, which links in emails start with. Required in production with email."),
    ("COLDFORGE_MAIL_FROM", "a local address", "Who emails are from. Required in production with email."),
    ("COLDFORGE_SMTP_URL", "unset", "The server to send email through, as smtps://user:password@host. Only from the environment."),
    ("COLDFORGE_REDIS_URL", "unset", "With the redis feature: share the page cache, shared_cached values and revalidate_tag across instances."),
    ("COLDFORGE_REDIS_PREFIX", "cf:", "What every Redis key starts with, so apps can share one Redis."),
    ("COLDFORGE_PRERENDER", "unset", "A folder: render the static pages into it as HTML files, with every embedded file, then exit."),
    ("COLDFORGE_SECRET", "random in development", "Signs CSRF tokens and encrypts sessions. At least 32 bytes."),
];

const SERVER: &str = r#"[server]
host = "127.0.0.1"
port = 3000
mode = "development"
shutdown_timeout_seconds = 30
request_timeout_seconds = 60
max_concurrent_requests = 64
max_upload_bytes = 10485760
streaming = "out-of-order"   # or "in-order", for readers without JavaScript
# url = "https://example.com"

[rate_limit]
action_burst = 20
action_per_second = 1.0
handler_burst = 0
handler_per_second = 1.0

[links]
prefetch = "moderate"
exclude = []
transitions = false

# [mail]
# from = "My app <hello@example.com>""#;

const SECRET: &str = "# Generate one, then keep it in your secret store
openssl rand -hex 32";

const ADDRESS: &str = "HOST=0.0.0.0 PORT=8080 ./my_app";

const STATE: &str = r#"#[derive(Clone)]
pub struct AppState {
    pub db: Db,
}

coldforge::app!(state = crate::AppState);

// src/main.rs
#[tokio::main]
async fn main() -> std::io::Result<()> {
    let state = AppState { db: Db::connect(&std::env::var("DATABASE_URL").unwrap()).await };
    coldforge::serve(my_app::router().with_state(state)).await
}"#;

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Going to production" title="Configuration" toc={TOC}
            prev={Some((Route::DocsTesting, "Testing"))}
            next={Some((Route::DocsEncryption, "Security and HTTPS"))}>
            <p class="lede">
                "Configure the HTTP server with a file or environment variables. Your application "
                "settings go in application state."
            </p>

            <h2 id="config-file">"Configuration file"</h2>
            <p>
                <code>"coldforge::serve"</code> " looks for " <code>"coldforge.toml"</code>
                " in the working directory. Every field is optional. Environment variables take "
                "precedence over the file. Restart " <code>"coldforge dev"</code> " to apply "
                "changes to the listen address."
            </p>
            <p>
                <code>"[rate_limit]"</code> " counts per visitor (per " <code>"/64"</code>
                " for IPv6). Over the limit, a request answers " <code>"429"</code> " with "
                <code>"Retry-After"</code> " before its body is read. " <code>"route.rs"</code>
                " handlers are not limited unless " <code>"handler_burst"</code> " is above 0. "
                "Each instance counts on its own."
            </p>
            <Code lang={Lang::Plain} file="coldforge.toml" code={SERVER} />

            <h2 id="environment">"Environment variables"</h2>
            <div class="table">
                <table>
                    <thead><tr><th>"Name"</th><th>"Default"</th><th>"Meaning"</th></tr></thead>
                    <tbody>
                        {VARIABLES.iter().map(|(name, default, meaning)| view! {
                            <tr><td><code>{*name}</code></td><td>{*default}</td><td>{*meaning}</td></tr>
                        }).collect::<Vec<_>>()}
                    </tbody>
                </table>
            </div>

            <h2 id="secret">"COLDFORGE_SECRET"</h2>
            <p>
                "Every form carries a CSRF token signed with this secret, and sessions are "
                "encrypted with a key derived from it. Production requires it at startup. Use the same "
                "value on every instance behind a load balancer. Changing it signs everyone out."
            </p>
            <Code lang={Lang::Shell} file="Terminal" code={SECRET} />
            <ul>
                <li>"Development generates a process-local key when the secret is unset. Restarting invalidates existing forms and sessions."</li>
                <li>"A configured secret shorter than 32 bytes prevents startup."</li>
            </ul>

            <h2 id="address">"HOST and PORT"</h2>
            <p>
                <code>"coldforge::serve"</code> " listens on " <code>"HOST:PORT"</code>
                ". The default only accepts connections from the same machine."
            </p>
            <Code lang={Lang::Shell} file="Terminal" code={ADDRESS} />

            <h2 id="state">"Application state"</h2>
            <p>
                "Database pools, API clients and settings go in your own state type. Name it in "
                <code>"app!"</code> ", build it in main, and read it in any page, layout, action "
                "or handler with " <code>"State<AppState>"</code> "."
            </p>
            <Code file="src/lib.rs" code={STATE} />
        </DocPage>
    }
}
