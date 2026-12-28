use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;
use crate::highlight::Lang;

pub fn metadata() -> Metadata {
    Metadata::new().title("CLI · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("install", "Install"),
    ("new", "coldforge new"),
    ("dev", "coldforge dev"),
    ("build", "coldforge build"),
    ("start", "coldforge start"),
    ("routes", "coldforge routes"),
];

const INSTALL: &str = "cargo install coldforge-cli";

/// Without compiling: one static file, from the GitHub release.
const INSTALL_BINARY: &str = "# Linux: the finished command, into cargo's bin folder
name=coldforge-x86_64-unknown-linux-musl
curl -fsSL https://github.com/konstantinos193/coldforge/releases/latest/download/$name.tar.gz \\
  | tar -xz --strip-components 1 -C ~/.cargo/bin $name/coldforge

# Any system, with cargo-binstall
cargo binstall coldforge-cli";

const NEW: &str = "coldforge new my-app

# Against a local checkout of Coldforge instead of GitHub:
coldforge new my-app --coldforge-path ../coldforge/crates/coldforge

# With a database through sqlx:
coldforge new my-app --db sqlite
coldforge new my-app --db postgres

# And accounts: sign up, sign in, reset a password
coldforge new my-app --db postgres --auth";

const DEV: &str = "coldforge dev
coldforge dev: watching app/, src/ and public/ in /home/me/my-app
coldforge dev: building...
coldforge dev: ready on http://127.0.0.1:3000 in 13.0s
coldforge dev: app/page.rs changed
coldforge dev: building...
coldforge dev: ready on http://127.0.0.1:3000 in 5.5s";

const BUILD: &str = "coldforge build --prerender dist
npm chunk                 size     gzipped
./js/Chart.jsx        451.6 KB    134.4 KB
framework              13.0 KB      5.5 KB
loader                  1.7 KB      1.0 KB
coldforge: built /home/me/my-app/target/release/my-app
coldforge: exported 3 pages and 9 files to /home/me/my-app/dist";

const START: &str = "PORT=8080 coldforge start";

const ROUTES: &str = "coldforge routes
METHOD  PATH  SOURCE
GET, HEAD  /  app/page.rs
not_found  /*  app/not_found.rs
POST  /_cf/action/3de323734bba96e4  app/rooms/[id]/page.rs
GET  /api/health  app/api/health/route.rs
error  /rooms/*  app/rooms/error.rs
GET, HEAD  /rooms/{id}  app/rooms/[id]/page.rs";

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Reference" title="CLI" toc={TOC}
            prev={Some((Route::DocsDeploying, "Deploying"))}
            next={Some((Route::Roadmap, "Roadmap"))}>
            <p class="lede">
                "The " <code>"coldforge"</code> " command creates, runs and builds projects. Every "
                "command except new takes an optional project folder, by default the current one. "
                "Apps listen on " <code>"HOST:PORT"</code> ", by default 127.0.0.1:3000."
            </p>

            <h2 id="install">"Install"</h2>
            <Code lang={Lang::Shell} file="Terminal" code={INSTALL} />
            <p>
                "That compiles it. Each "
                <a href="https://github.com/konstantinos193/coldforge/releases">"release"</a>
                " also has it ready to run for Linux, Windows and macOS, on Intel and ARM (Windows: "
                "Intel only), with a " <code>".sha256"</code> " file next to each:"
            </p>
            <Code lang={Lang::Shell} file="Terminal" code={INSTALL_BINARY} />

            <h2 id="new">"coldforge new"</h2>
            <p>
                "Creates a project in a new folder, named after the folder. The project compiles "
                "and runs as generated. It depends on Coldforge from crates.io at the command's own "
                "version, on the GitHub repository with " <code>"--git"</code> ", or on a local "
                "checkout with " <code>"--coldforge-path"</code> ". It refuses a folder that is not empty."
            </p>
            <p>
                <code>"--db sqlite"</code> " adds sqlx with SQLite: a " <code>"migrations/"</code>
                " folder with one table, applied at startup and embedded in the binary, the "
                "connection pool in application state, a page that reads the table and an action "
                "that writes to it. The database is the file " <code>"data/app.db"</code>
                ", or the one named by " <code>"DATABASE_URL"</code> ". Queries are checked when "
                "they run, so the project builds without a database. " <code>"--db postgres"</code>
                " gives the same project for a PostgreSQL server."
            </p>
            <p>
                <code>"--auth"</code> ", next to either, adds the pages, tables and emails for "
                "accounts. See " <a href={Route::DocsAccounts}>"Accounts and guards"</a> "."
            </p>
            <Code lang={Lang::Shell} file="Terminal" code={NEW} />

            <h2 id="dev">"coldforge dev"</h2>
            <p>
                "Builds and runs the app, then watches app/, src/, public/, Cargo.toml and "
                "build.rs. On save it rebuilds, restarts the server and reloads every open tab."
            </p>
            <p>
                "When a save changes only the HTML inside " <code>"view!"</code> "s of app/ or "
                "src/ (text, tags, static attributes, a component's children), the running app "
                "takes the new HTML without a rebuild and the tab reloads, in a fraction of a "
                "second. Any change to Rust code, a new file, or islands/ rebuilds as before."
            </p>
            <Code lang={Lang::Plain} file="Terminal" code={DEV} />
            <ul>
                <li>"A failed build shows the compiler's errors over the page and keeps the last good version running."</li>
                <li>"Reload works through server-sent events from the dev command itself, so tabs stay connected while the app restarts."</li>
                <li>"The reload script is only added under coldforge dev. Release builds never contain it."</li>
            </ul>

            <h2 id="build">"coldforge build"</h2>
            <p>
                "Builds the release binary and prints its path. Pages, styles and public/ files "
                "are all inside it. See " <a href={Route::DocsDeploying}>"Deploying"</a> ". "
                "With npm components, it prints what each costs a page, gzipped. "
                <code>"--prerender <dir>"</code> " also writes the static pages and files to a "
                "folder; see " <a href={Route::DocsCaching}>"Caching and static pages"</a> "."
            </p>
            <Code lang={Lang::Plain} file="Terminal" code={BUILD} />

            <h2 id="start">"coldforge start"</h2>
            <p>"Builds the release binary if anything changed, then runs it."</p>
            <Code lang={Lang::Shell} file="Terminal" code={START} />

            <h2 id="routes">"coldforge routes"</h2>
            <p>
                "Prints every URL the app answers: pages, handlers from route.rs, and the stable "
                "URL of each server action, with the file each one comes from. The not_found.rs and "
                "error.rs pages are listed too, each with the URLs it covers."
            </p>
            <Code lang={Lang::Plain} file="Terminal" code={ROUTES} />
        </DocPage>
    }
}
