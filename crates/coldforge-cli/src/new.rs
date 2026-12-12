//! `coldforge new`: write a project that builds and runs as it is.

use std::path::{Path, PathBuf};

/// Where the new project gets Coldforge from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// crates.io, at the version of this command line, so the two always match. The default.
    Registry,
    /// The GitHub repository's default branch, for changes not released yet.
    Git,
    /// A local checkout, given as the path of its `crates/coldforge` folder.
    Path(PathBuf),
}

/// A database the new project is set up with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Database {
    /// SQLite through sqlx, with migrations run at startup and the pool in application state.
    Sqlite,
}

impl Database {
    /// The database named on the command line after `--db`.
    ///
    /// # Errors
    ///
    /// When the name is not one the command knows.
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "sqlite" => Ok(Self::Sqlite),
            other => Err(format!(
                "`{other}` is not a database coldforge new knows; use --db sqlite"
            )),
        }
    }
}

const REPOSITORY: &str = "https://github.com/konstantinos193/coldforge";

/// Create the project at `dir`. The package is named after the folder.
///
/// # Errors
///
/// When the name is not a valid package name, the folder exists and is not empty, or a file
/// cannot be written.
pub fn create(dir: &Path, source: &Source, database: Option<Database>) -> Result<(), String> {
    let name = dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("{} does not end in a usable folder name", dir.display()))?;
    check_name(name)?;
    if dir.exists() {
        let mut entries = std::fs::read_dir(dir)
            .map_err(|error| format!("cannot read {}: {error}", dir.display()))?;
        if entries.next().is_some() {
            return Err(format!("{} already exists and is not empty", dir.display()));
        }
    }
    let (dependency, build_dependency) = dependencies(source)?;
    let lib = name.replace('-', "_");
    let fill = |template: &str| {
        template
            .replace("__SQLX_DEPENDENCY__", SQLX_DEPENDENCY)
            .replace("__NAME__", name)
            .replace("__LIB__", &lib)
            .replace("__DEPENDENCY__", &dependency)
            .replace("__BUILD_DEPENDENCY__", &build_dependency)
    };
    let files = match database {
        None => FILES.to_vec(),
        Some(Database::Sqlite) => sqlite_files(),
    };
    for (path, template) in files {
        let path = dir.join(path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        std::fs::write(&path, fill(template))
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    }
    Ok(())
}

/// Cargo's rules for a package name, plus a letter first so the library name is a valid
/// identifier.
fn check_name(name: &str) -> Result<(), String> {
    let valid = name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    let reserved = [
        "test",
        "build",
        "deps",
        "examples",
        "coldforge",
        "self",
        "crate",
        "super",
    ];
    if !valid {
        return Err(format!(
            "`{name}` is not a valid project name: use lowercase letters, digits, - and _, \
             starting with a letter"
        ));
    }
    if reserved.contains(&name) {
        return Err(format!("`{name}` is reserved; pick another project name"));
    }
    Ok(())
}

/// The `coldforge` entries for `[dependencies]` and `[build-dependencies]`.
fn dependencies(source: &Source) -> Result<(String, String), String> {
    let location = match source {
        Source::Registry => format!("version = \"{}\"", env!("CARGO_PKG_VERSION")),
        Source::Git => format!("git = \"{REPOSITORY}\""),
        Source::Path(path) => {
            let path = crate::absolute(path)?;
            if !path.join("Cargo.toml").is_file() {
                return Err(format!(
                    "{} is not the coldforge crate: point --coldforge-path at crates/coldforge",
                    path.display()
                ));
            }
            // A TOML literal string takes the path as it is, backslashes included, but cannot
            // hold a single quote.
            let path = path.to_string_lossy();
            if path.contains('\'') {
                return Err(format!(
                    "{path} contains a quote, which Cargo.toml cannot hold here"
                ));
            }
            format!("path = '{path}'")
        }
    };
    Ok((
        format!("{{ {location} }}"),
        format!("{{ {location}, default-features = false, features = [\"build\"] }}"),
    ))
}

const FILES: &[(&str, &str)] = &[
    ("Cargo.toml", CARGO_TOML),
    ("coldforge.toml", SERVER_TOML),
    ("Dockerfile", DOCKERFILE),
    (".dockerignore", "/target\n/.git\n.env\n.env.*\n"),
    (".gitignore", "/target\n.env\n.env.*\n"),
    ("build.rs", BUILD_RS),
    ("src/lib.rs", LIB_RS),
    ("src/main.rs", MAIN_RS),
    ("app/layout.rs", LAYOUT_RS),
    ("app/page.rs", PAGE_RS),
    ("app/not_found.rs", NOT_FOUND_RS),
    ("styles/app.css", STYLES_CSS),
    ("README.md", README_MD),
];

/// The files of a project with SQLite: the plain project, with these changed or added.
fn sqlite_files() -> Vec<(&'static str, &'static str)> {
    let mut files: Vec<(&'static str, &'static str)> = FILES
        .iter()
        .map(|&(path, template)| match path {
            "Cargo.toml" => (path, SQLITE_CARGO_TOML),
            "Dockerfile" => (path, SQLITE_DOCKERFILE),
            ".dockerignore" => (
                path,
                "/target
/.git
/data
.env
.env.*
",
            ),
            ".gitignore" => (
                path,
                "/target
/data
.env
.env.*
",
            ),
            "src/lib.rs" => (path, SQLITE_LIB_RS),
            "src/main.rs" => (path, SQLITE_MAIN_RS),
            "app/page.rs" => (path, SQLITE_PAGE_RS),
            "README.md" => (path, SQLITE_README_MD),
            _ => (path, template),
        })
        .collect();
    files.push(("src/db.rs", SQLITE_DB_RS));
    files.push(("migrations/0001_create_notes.sql", SQLITE_MIGRATION));
    files
}

/// The sqlx line of a generated `Cargo.toml`. Runtime-checked queries, so no `DATABASE_URL` is
/// needed to build; `macros` is for `sqlx::migrate!`, which embeds `migrations/` in the binary.
const SQLX_DEPENDENCY: &str = r#"sqlx = { version = "=0.9.1", default-features = false, features = ["runtime-tokio", "sqlite", "migrate", "macros"] }"#;

const CARGO_TOML: &str = r#"[package]
name = "__NAME__"
version = "0.1.0"
edition = "2024"
rust-version = "1.91"
publish = false

[dependencies]
coldforge = __DEPENDENCY__
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
tracing-subscriber = { version = "0.3", default-features = false, features = ["env-filter", "fmt"] }

[build-dependencies]
coldforge = __BUILD_DEPENDENCY__

# This project is its own workspace, even when created inside another one.
[workspace]
"#;

const SQLITE_CARGO_TOML: &str = r#"[package]
name = "__NAME__"
version = "0.1.0"
edition = "2024"
rust-version = "1.91"
publish = false

[dependencies]
coldforge = __DEPENDENCY__
serde = { version = "1", features = ["derive"] }
__SQLX_DEPENDENCY__
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
tracing-subscriber = { version = "0.3", default-features = false, features = ["env-filter", "fmt"] }

[build-dependencies]
coldforge = __BUILD_DEPENDENCY__

# This project is its own workspace, even when created inside another one.
[workspace]
"#;

const SERVER_TOML: &str = r#"[server]
host = "127.0.0.1"
port = 3000
mode = "development"
shutdown_timeout_seconds = 30
request_timeout_seconds = 60
max_concurrent_requests = 64
"#;

const DOCKERFILE: &str = r#"FROM rust:1-trixie AS build
WORKDIR /src
ENV CARGO_TARGET_DIR=/build
COPY . .
RUN cargo build --locked --release --bin __NAME__

FROM gcr.io/distroless/cc-debian13:nonroot
WORKDIR /app
COPY --from=build /build/release/__NAME__ /app/server
COPY --from=build /src/coldforge.toml /app/coldforge.toml
ENV HOST=0.0.0.0 PORT=8080 COLDFORGE_ENV=production
EXPOSE 8080
ENTRYPOINT ["/app/server"]
"#;

/// Like the plain Dockerfile, plus a `/data` folder the non-root user can write, for SQLite.
const SQLITE_DOCKERFILE: &str = r#"FROM rust:1-trixie AS build
WORKDIR /src
ENV CARGO_TARGET_DIR=/build
COPY . .
RUN cargo build --locked --release --bin __NAME__
# Distroless has no shell, so the data folder is made here and copied over.
RUN mkdir /data

FROM gcr.io/distroless/cc-debian13:nonroot
WORKDIR /app
COPY --from=build /build/release/__NAME__ /app/server
COPY --from=build /src/coldforge.toml /app/coldforge.toml
COPY --from=build --chown=nonroot:nonroot /data /data
# The database file lives in /data. Mount a volume there to keep it between containers:
# docker run -v __NAME__-data:/data ...
VOLUME /data
ENV HOST=0.0.0.0 PORT=8080 COLDFORGE_ENV=production DATABASE_URL=sqlite:///data/app.db
EXPOSE 8080
ENTRYPOINT ["/app/server"]
"#;

const BUILD_RS: &str = r#"//! Turns app/ into routes at build time.

fn main() {
    coldforge::build();
}
"#;

const LIB_RS: &str = r#"//! __NAME__: a Coldforge app. Pages live in app/.

coldforge::app!();
"#;

const MAIN_RS: &str = r#"//! Serves the app on HOST:PORT, by default 127.0.0.1:3000.

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();
    coldforge::serve(__LIB__::router()).await
}
"#;

const LAYOUT_RS: &str = r#"use coldforge::prelude::*;

use crate::Route;

pub fn metadata() -> Metadata {
    Metadata::new().title("__NAME__")
}

#[layout]
async fn layout(children: Children) -> View {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <Head />
            </head>
            <body>
                <header><a href={Route::Home}>"__NAME__"</a></header>
                <main>{children}</main>
            </body>
        </html>
    }
}
"#;

const PAGE_RS: &str = r#"use coldforge::prelude::*;

#[page]
fn page() -> View {
    view! {
        <h1>"Welcome to __NAME__"</h1>
        <p>"Edit " <code>"app/page.rs"</code> " and save. " <code>"coldforge dev"</code> " rebuilds and reloads this page."</p>
        <p>"Add a page by making a folder: " <code>"app/about/page.rs"</code> " answers " <code>"/about"</code> "."</p>
    }
}
"#;

const NOT_FOUND_RS: &str = r#"//! Shown inside the layout, with status 404, for any URL that matches no page.

use coldforge::prelude::*;

use crate::Route;

pub fn metadata() -> Metadata {
    Metadata::new().title("Not found")
}

#[page]
fn page() -> View {
    view! {
        <h1>"Page not found"</h1>
        <p>"Nothing lives at this address. " <a href={Route::Home}>"Go home"</a></p>
    }
}
"#;

const STYLES_CSS: &str = r#"* { box-sizing: border-box; }

body {
  margin: 0;
  font: 16px/1.6 system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
  color: #1b1f24;
  background: #fff;
}

header, main { max-width: 720px; margin: 0 auto; padding: 24px; }
header a { color: inherit; font-weight: 600; text-decoration: none; }
h1 { margin: 48px 0 16px; font-size: 40px; letter-spacing: -0.02em; }

code {
  padding: 2px 6px;
  border-radius: 4px;
  background: #f2f3f5;
  font: 0.9em ui-monospace, Menlo, Consolas, monospace;
}

@media (prefers-color-scheme: dark) {
  body { color: #ededed; background: #0a0a0a; }
  code { background: #1c1c1c; }
}
"#;

const README_MD: &str = r#"# __NAME__

A [Coldforge](https://github.com/konstantinos193/coldforge) app.

```sh
coldforge dev      # run, rebuild on save, reload the browser
coldforge build    # release binary with every asset inside
coldforge start    # build, then run the release binary
coldforge routes   # list the URLs the app answers
```

Pages live in `app/`: each folder is a URL segment and `page.rs` renders it. `not_found.rs`
is shown for URLs that match no page, and an `error.rs` would show errors. CSS in `styles/`
is bundled into one file that every page links through `<Head />`. Static files in `public/`
are served from the root URL.

## Deploy

Generate and commit `Cargo.lock` with `cargo generate-lockfile`. Build with
`cargo build --locked --release`, or run `docker build -t __NAME__ .` with the generated
Dockerfile. If you used `--coldforge-path`, put the dependency in the build context and
update the manifest to a container-visible path, or switch to the Git dependency.

Set `COLDFORGE_ENV=production` and supply `COLDFORGE_SECRET` through your runtime's secret
configuration. Use the same secret on each instance and terminate TLS at a reverse proxy.
The container defaults to production mode and port 8080. Point your liveness probe at
`GET /_cf/health`. Add a separate readiness check if your app depends on external services.
"#;

const SQLITE_LIB_RS: &str = r#"//! __NAME__: a Coldforge app. Pages live in app/.

pub mod db;

/// What every page and action can ask for with `State<AppState>`.
#[derive(Clone)]
pub struct AppState {
    /// The SQLite connection pool.
    pub db: sqlx::SqlitePool,
}

coldforge::app!(state = crate::AppState);
"#;

const SQLITE_DB_RS: &str = r#"//! The database: where the file lives, and opening it with its migrations applied.

use std::error::Error;
use std::str::FromStr;

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

/// Used when `DATABASE_URL` is not set. The file is created on first start.
const DEFAULT_URL: &str = "sqlite://data/app.db";

/// Open the database named by `DATABASE_URL` (by default `data/app.db`, created when missing),
/// then apply every file in `migrations/` that has not run yet.
///
/// The migrations are embedded in the binary at build time, so a deployed app needs no
/// `migrations/` folder next to it.
///
/// # Errors
///
/// When the URL is invalid, the file cannot be opened or a migration fails. The app should not
/// start then.
pub async fn connect() -> Result<SqlitePool, Box<dyn Error + Send + Sync>> {
    let url = std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_URL.to_owned());
    let options = SqliteConnectOptions::from_str(&url)?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true);
    if let Some(folder) = options.get_filename().parent()
        && !folder.as_os_str().is_empty()
    {
        std::fs::create_dir_all(folder)?;
    }
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?;
    sqlx::migrate!().run(&pool).await?;
    Ok(pool)
}
"#;

const SQLITE_MIGRATION: &str = r#"-- Migrations run at startup, in file name order, each one once. Add the next change as
-- 0002_something.sql; never edit a file that has been applied.
CREATE TABLE notes (
    id INTEGER PRIMARY KEY,
    body TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
"#;

const SQLITE_MAIN_RS: &str = r#"//! Opens the database, then serves the app on HOST:PORT, by default 127.0.0.1:3000.

use __LIB__::{AppState, db};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();
    let state = AppState { db: db::connect().await? };
    coldforge::serve(__LIB__::router().with_state(state)).await?;
    Ok(())
}
"#;

const SQLITE_PAGE_RS: &str = r#"use coldforge::prelude::*;

use crate::AppState;

/// Reads the notes from the database and shows a form that adds one.
#[page]
async fn page(State(state): State<AppState>, form: FormState<add_note>) -> Result<View> {
    let notes: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, body FROM notes ORDER BY id DESC LIMIT 50")
            .fetch_all(&state.db)
            .await?;
    Ok(view! {
        <h1>"Welcome to __NAME__"</h1>
        <p>"These notes are rows in SQLite. The page reads them in " <code>"app/page.rs"</code> ", and the form below writes one."</p>
        <ActionForm action={add_note}>
            {form.message().map(|message| view! { <p>{message}</p> })}
            <label>"Note " <input name="body" value={form.old("body")} /></label>
            {form.error("body").map(|error| view! { <p>{error}</p> })}
            <button>"Add"</button>
        </ActionForm>
        <ul>
            {notes.into_iter().map(|(_, body)| view! { <li>{body}</li> }).collect::<Vec<_>>()}
        </ul>
    })
}

#[derive(serde::Deserialize)]
struct NoteForm {
    body: String,
}

/// Inserts the note and shows the page again. The value goes in as a bound parameter, never
/// into the SQL text.
#[action]
async fn add_note(State(state): State<AppState>, Form(form): Form<NoteForm>) -> Result<Redirect> {
    let body = form.body.trim();
    if body.is_empty() {
        let mut invalid = Invalid::new();
        invalid.add("body", "Write something first");
        return Err(invalid.into());
    }
    sqlx::query("INSERT INTO notes (body) VALUES (?)")
        .bind(body)
        .execute(&state.db)
        .await?;
    Ok(Redirect::back())
}
"#;

const SQLITE_README_MD: &str = r#"# __NAME__

A [Coldforge](https://github.com/konstantinos193/coldforge) app with SQLite through
[sqlx](https://github.com/launchbadge/sqlx).

```sh
coldforge dev      # run, rebuild on save, reload the browser
coldforge build    # release binary with every asset inside
coldforge start    # build, then run the release binary
coldforge routes   # list the URLs the app answers
```

Pages live in `app/`: each folder is a URL segment and `page.rs` renders it. `not_found.rs`
is shown for URLs that match no page, and an `error.rs` would show errors. CSS in `styles/`
is bundled into one file that every page links through `<Head />`. Static files in `public/`
are served from the root URL.

## Database

- `src/db.rs` opens the pool and applies the migrations. `src/main.rs` calls it before the
  server starts, and the pool lives in `AppState`, which pages and actions take as
  `State<AppState>`.
- The database is the file `data/app.db`, created on first start and ignored by git. Set
  `DATABASE_URL` (for example `sqlite://other.db`) to use another file.
- `migrations/` holds the schema as numbered `.sql` files, applied once each at startup and
  embedded in the binary. Add a change as a new file, such as `0002_add_title.sql`, and never
  edit one that has run.
- `app/page.rs` shows the loop: the page reads rows and an `#[action]` writes one. Queries use
  `sqlx::query` and `query_as` with `.bind`, which are checked when they run, so the project
  builds without a database. Always pass values with `.bind`; never put them into the SQL text
  with `format!`.

## Deploy

Generate and commit `Cargo.lock` with `cargo generate-lockfile`. Build with
`cargo build --locked --release`, or run `docker build -t __NAME__ .` with the generated
Dockerfile. If you used `--coldforge-path`, put the dependency in the build context and
update the manifest to a container-visible path, or switch to the Git dependency.

The container keeps the database at `/data/app.db`. Mount a volume on `/data` (for example
`docker run -v __NAME__-data:/data ...`) or the data is lost with the container. SQLite
needs one writer, so run one instance of the app per database file.

Set `COLDFORGE_ENV=production` and supply `COLDFORGE_SECRET` through your runtime's secret
configuration. Terminate TLS at a reverse proxy. The container defaults to production mode and
port 8080. Point your liveness probe at `GET /_cf/health`.
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_cargo_rules() {
        assert!(check_name("my-app").is_ok());
        assert!(check_name("app_2").is_ok());
        assert!(check_name("My-App").is_err());
        assert!(check_name("2app").is_err());
        assert!(check_name("my app").is_err());
        assert!(check_name("test").is_err());
    }

    #[test]
    fn registry_source_matches_this_command_line() {
        let (dependency, build) = dependencies(&Source::Registry).unwrap_or_default();
        assert_eq!(
            dependency,
            format!("{{ version = \"{}\" }}", env!("CARGO_PKG_VERSION"))
        );
        assert!(build.ends_with("default-features = false, features = [\"build\"] }"));
    }

    #[test]
    fn git_source_points_at_the_repository() {
        let (dependency, build) = dependencies(&Source::Git).unwrap_or_default();
        assert_eq!(dependency, format!("{{ git = \"{REPOSITORY}\" }}"));
        assert!(build.ends_with("default-features = false, features = [\"build\"] }"));
    }
}
