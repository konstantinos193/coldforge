use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;
use crate::highlight::Lang;

pub fn metadata() -> Metadata {
    Metadata::new().title("Configuration · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("environment", "Environment variables"),
    ("secret", "COLDFORGE_SECRET"),
    ("address", "HOST and PORT"),
    ("state", "Application state"),
];

const VARIABLES: [(&str, &str, &str); 3] = [
    ("HOST", "127.0.0.1", "The address to listen on. Use 0.0.0.0 to accept outside connections."),
    ("PORT", "3000", "The port to listen on."),
    ("COLDFORGE_SECRET", "random per process", "Signs CSRF tokens and encrypts sessions. At least 32 characters."),
];

const SECRET: &str = "# Generate one, then keep it in your secret store
openssl rand -hex 32

COLDFORGE_SECRET=<64 hex characters> ./my_app";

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

#[page]
fn page() -> View {
    view! {
        <DocPage section="Going to production" title="Configuration" toc={TOC}
            prev={Some((Route::DocsTesting, "Testing"))}
            next={Some((Route::DocsDeploying, "Deploying"))}>
            <p class="lede">
                "Coldforge reads three environment variables. Everything else is your own code, "
                "passed in as application state."
            </p>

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
                "encrypted with a key derived from it. Set it in production, and use the same "
                "value on every instance behind a load balancer. Changing it signs everyone out."
            </p>
            <Code lang={Lang::Shell} file="Terminal" code={SECRET} />
            <ul>
                <li>"Not set: a random key is made when the server starts. Forms rendered before a restart, or by another instance, are refused, and sessions are lost on restart."</li>
                <li>"Shorter than 32 characters: it is ignored with an error in the logs, and a random key is used instead."</li>
                <li>"No randomness available from the system: every action is refused. Protection fails closed, never open."</li>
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
