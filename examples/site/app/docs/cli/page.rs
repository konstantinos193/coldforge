use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;
use crate::highlight::Lang;

pub fn metadata() -> Metadata {
    Metadata::new().title("CLI · Coldforge")
}

const TOC: &[(&str, &str)] = &[("routes", "coldforge routes"), ("planned", "Planned commands")];

const RUN: &str = "# From the repository
cargo run -p coldforge-cli -- routes examples/hello

# From an installed CLI, inside a project
coldforge routes";

const OUTPUT: &str = "METHOD  PATH  SOURCE
GET, HEAD  /  app/page.rs
POST  /_cf/action/3de323734bba96e4  app/rooms/[id]/page.rs
GET, HEAD  /about  app/(marketing)/about/page.rs
GET  /api/health  app/api/health/route.rs
GET, HEAD  /docs/{*slug}  app/docs/[...slug]/page.rs
GET, HEAD  /rooms  app/rooms/page.rs
GET, HEAD  /rooms/{id}  app/rooms/[id]/page.rs";

const PLANNED: [(&str, &str); 4] = [
    ("coldforge new", "Start a project from a template."),
    ("coldforge dev", "Run with live reload. Markup edits show without a recompile."),
    ("coldforge build", "Build the release binary, with every asset embedded."),
    ("coldforge start", "Run the release build."),
];

#[page]
fn page() -> View {
    view! {
        <DocPage section="Reference" title="CLI" toc={TOC}
            prev={Some((Route::DocsDeploying, "Deploying"))}
            next={Some((Route::Roadmap, "Roadmap"))}>
            <p class="lede">
                "The coldforge command line tool reads a project's app/ folder. It is not on "
                "crates.io yet, so run it from the repository with cargo."
            </p>

            <h2 id="routes">"coldforge routes"</h2>
            <p>
                "Prints every URL the app answers: pages, handlers from route.rs, and the stable "
                "URL of each server action, with the file each one comes from. An optional "
                "argument points at another project folder."
            </p>
            <Code lang={Lang::Shell} file="Terminal" code={RUN} />
            <Code lang={Lang::Plain} file="Output" code={OUTPUT} />
            <p>
                "Use it to check what a new folder did, or to find the action URL behind a form "
                "when reading logs."
            </p>

            <h2 id="planned">"Planned commands"</h2>
            <p>"These arrive with the dev loop milestone:"</p>
            <div class="table">
                <table>
                    <thead><tr><th>"Command"</th><th>"What it will do"</th></tr></thead>
                    <tbody>
                        {PLANNED.iter().map(|(command, text)| view! {
                            <tr><td><code>{*command}</code></td><td>{*text}</td></tr>
                        }).collect::<Vec<_>>()}
                    </tbody>
                </table>
            </div>
        </DocPage>
    }
}
