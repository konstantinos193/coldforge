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
    /// Postgres, set up the same way.
    Postgres,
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
            "postgres" => Ok(Self::Postgres),
            other => Err(format!(
                "`{other}` is not a database coldforge new knows; use --db sqlite or --db postgres"
            )),
        }
    }

    /// Its name in texts.
    const fn name(self) -> &'static str {
        match self {
            Self::Sqlite => "SQLite",
            Self::Postgres => "Postgres",
        }
    }

    /// The feature of `coldforge`, and of sqlx.
    const fn feature(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
        }
    }

    const fn pool(self) -> &'static str {
        match self {
            Self::Sqlite => "SqlitePool",
            Self::Postgres => "PgPool",
        }
    }

    /// The sqlx line of a generated `Cargo.toml`. Runtime-checked queries, so no `DATABASE_URL`
    /// is needed to build; `macros` is for `sqlx::migrate!`, which embeds `migrations/` in the
    /// binary. Hosted Postgres asks for TLS.
    const fn sqlx(self) -> &'static str {
        match self {
            Self::Sqlite => {
                r#"sqlx = { version = "=0.9.1", default-features = false, features = ["runtime-tokio", "sqlite", "migrate", "macros"] }"#
            }
            Self::Postgres => {
                r#"sqlx = { version = "=0.9.1", default-features = false, features = ["runtime-tokio", "tls-rustls-ring-webpki", "postgres", "migrate", "macros"] }"#
            }
        }
    }
}

/// What the project starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Template {
    /// Pages, a layout, a stylesheet: no JavaScript at all. The default.
    Basic,
    /// The same, plus an `islands/` crate with a counter island on the home page, compiled to
    /// WebAssembly by the build script.
    Islands,
}

const REPOSITORY: &str = "https://github.com/konstantinos193/coldforge";

/// Create the project at `dir`. The package is named after the folder.
///
/// # Errors
///
/// When the name is not a valid package name, the folder exists and is not empty, or a file
/// cannot be written.
pub fn create(
    dir: &Path,
    source: &Source,
    template: Template,
    database: Option<Database>,
    auth: bool,
    js: bool,
) -> Result<(), String> {
    if auth && database.is_none() {
        return Err(
            "--auth keeps accounts in a database: add --db sqlite or --db postgres".to_owned(),
        );
    }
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
    let dependencies = dependencies(source, template, database.filter(|_| auth))?;
    let lib = name.replace('-', "_");
    let islands = template == Template::Islands;
    // The template's own parts go in first: they hold __NAME__ and __LIB__ too.
    let when_js = |part: &'static str| if js { part } else { "" };
    let fill = |text: &str| {
        text.replace("__README_AUTH__", if auth { README_AUTH } else { "" })
            .replace("__NAV__", if auth { NAV_AUTH } else { "" })
            .replace("__STYLES_AUTH__", if auth { STYLES_AUTH } else { "" })
            .replace("__DOCKER_JS_STAGE__", when_js(DOCKER_JS_STAGE))
            .replace("__DOCKER_JS__", when_js(DOCKER_JS))
            .replace("__README_JS__", when_js(README_JS))
            .replace("__PAGE_JS_VIEW__", when_js(PAGE_JS_VIEW))
            .replace("__STYLES_JS__", when_js(STYLES_JS))
            .replace("__IGNORE_JS__", when_js("/node_modules\n"))
            .replace(
                "__ISLANDS_DEPENDENCY__",
                if islands { ISLANDS_DEPENDENCY } else { "" },
            )
            .replace("__DOCKER_WASM__", if islands { DOCKER_WASM } else { "" })
            .replace(
                "__README_ISLANDS__",
                if islands { README_ISLANDS } else { "" },
            )
            .replace(
                "__STYLES_ISLANDS__",
                if islands { STYLES_ISLANDS } else { "" },
            )
            .replace(
                "__PAGE_ISLANDS_USE__",
                if islands { PAGE_ISLANDS_USE } else { "" },
            )
            .replace(
                "__PAGE_ISLANDS_VIEW__",
                if islands { PAGE_ISLANDS_VIEW } else { "" },
            )
            .replace("__SQLX_DEPENDENCY__", database.map_or("", Database::sqlx))
            .replace("__DATABASE__", database.map_or("", Database::name))
            .replace("__POOL__", database.map_or("", Database::pool))
            .replace("__NAME__", name)
            .replace("__LIB__", &lib)
            .replace("__DEPENDENCY__", &dependencies.app)
            .replace("__BUILD_DEPENDENCY__", &dependencies.build)
            .replace("__ISLAND_DEPENDENCY__", &dependencies.island)
    };
    let mut files = match database {
        None => FILES.to_vec(),
        Some(database) => database_files(database),
    };
    if auth && let Some(database) = database {
        add_auth(&mut files, database);
    }
    if js {
        files.extend(JS_FILES);
    }
    let files = files
        .into_iter()
        .filter_map(|(path, text)| match (path, template, database) {
            // With a database, its page shows the counter too (see DATABASE_PAGE_RS).
            ("app/page.rs", Template::Islands, None) => Some((path, PAGE_RS_ISLANDS)),
            (path, Template::Basic, _) if path.starts_with("islands/") => None,
            _ => Some((path, text)),
        });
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
    // The library is named `name` with `_` for `-`, and src/main.rs calls `<library>::router()`.
    let library = name.replace('-', "_");
    if RUST_KEYWORDS.contains(&library.as_str()) {
        return Err(format!(
            "`{name}` is a Rust keyword, so the generated code could not name the crate; \
             pick another project name"
        ));
    }
    Ok(())
}

/// Every keyword of Rust 2024, strict and reserved. None of them can name a crate in code.
const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
    "pub", "ref", "return", "self", "static", "struct", "super", "trait", "true", "try", "type",
    "unsafe", "use", "where", "while", "abstract", "become", "box", "do", "final", "macro",
    "override", "priv", "typeof", "unsized", "virtual", "yield",
];

/// The `coldforge` entries a new project's manifests hold.
struct Dependencies {
    /// The app's `[dependencies]`.
    app: String,
    /// The app's `[build-dependencies]`: routes, and with islands the WebAssembly build.
    build: String,
    /// The islands crate's `[dependencies]`.
    island: String,
}

/// The `coldforge` entries for each manifest, from `source`.
/// `accounts` is the database that accounts are kept in, with `--auth`.
fn dependencies(
    source: &Source,
    template: Template,
    accounts: Option<Database>,
) -> Result<Dependencies, String> {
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
    let build = match template {
        Template::Basic => "build",
        Template::Islands => "build-islands",
    };
    Ok(Dependencies {
        app: match accounts {
            None => format!("{{ {location} }}"),
            Some(database) => format!(
                "{{ {location}, features = [\"accounts\", \"mail\", \"{}\"] }}",
                database.feature()
            ),
        },
        build: format!("{{ {location}, default-features = false, features = [\"{build}\"] }}"),
        island: format!("{{ {location}, default-features = false, features = [\"island\"] }}"),
    })
}

const FILES: &[(&str, &str)] = &[
    ("Cargo.toml", CARGO_TOML),
    ("coldforge.toml", SERVER_TOML),
    ("Dockerfile", DOCKERFILE),
    (
        ".dockerignore",
        "/target\n/.git\n__IGNORE_JS__.env\n.env.*\n",
    ),
    (".gitignore", "/target\n__IGNORE_JS__.env\n.env.*\n"),
    ("build.rs", BUILD_RS),
    ("src/lib.rs", LIB_RS),
    ("src/main.rs", MAIN_RS),
    ("app/layout.rs", LAYOUT_RS),
    ("app/page.rs", PAGE_RS),
    ("app/not_found.rs", NOT_FOUND_RS),
    ("styles/app.css", STYLES_CSS),
    ("README.md", README_MD),
    ("islands/Cargo.toml", ISLANDS_CARGO_TOML),
    ("islands/src/lib.rs", ISLANDS_LIB_RS),
];

/// The files of a project with a database: the plain project, with these changed or added.
fn database_files(database: Database) -> Vec<(&'static str, &'static str)> {
    let sqlite = database == Database::Sqlite;
    let mut files: Vec<(&'static str, &'static str)> = FILES
        .iter()
        .map(|&(path, template)| match path {
            "Cargo.toml" => (path, DATABASE_CARGO_TOML),
            // SQLite is a file, which the image and git leave out and a volume keeps.
            "Dockerfile" if sqlite => (path, SQLITE_DOCKERFILE),
            ".dockerignore" if sqlite => (
                path,
                "/target
/.git
/data
__IGNORE_JS__.env
.env.*
",
            ),
            ".gitignore" if sqlite => (
                path,
                "/target
/data
__IGNORE_JS__.env
.env.*
",
            ),
            "build.rs" => (path, DATABASE_BUILD_RS),
            "src/lib.rs" => (path, DATABASE_LIB_RS),
            "src/main.rs" => (path, DATABASE_MAIN_RS),
            "app/page.rs" => (path, DATABASE_PAGE_RS),
            "README.md" if sqlite => (path, SQLITE_README_MD),
            "README.md" => (path, POSTGRES_README_MD),
            _ => (path, template),
        })
        .collect();
    let (db, migration) = match database {
        Database::Sqlite => (SQLITE_DB_RS, SQLITE_MIGRATION),
        Database::Postgres => (POSTGRES_DB_RS, POSTGRES_MIGRATION),
    };
    files.push(("src/db.rs", db));
    files.push(("migrations/0001_create_notes.sql", migration));
    files
}

/// Turn a project with a database into one with accounts.
fn add_auth(files: &mut Vec<(&'static str, &'static str)>, database: Database) {
    for (path, text) in files.iter_mut() {
        match *path {
            "src/lib.rs" => *text = AUTH_LIB_RS,
            "src/main.rs" => *text = AUTH_MAIN_RS,
            "coldforge.toml" => *text = AUTH_SERVER_TOML,
            _ => {}
        }
    }
    files.extend(AUTH_FILES);
    files.push((
        "migrations/0002_create_accounts.sql",
        match database {
            Database::Sqlite => include_str!("../templates/auth/accounts_sqlite.sql"),
            Database::Postgres => include_str!("../templates/auth/accounts_postgres.sql"),
        },
    ));
}

/// What `--auth` adds. Its queries use `$1`, which SQLite and Postgres both read.
const AUTH_FILES: [(&str, &str); 7] = [
    (
        "src/accounts.rs",
        include_str!("../templates/auth/accounts.rs"),
    ),
    (
        "app/sign-up/page.rs",
        include_str!("../templates/auth/sign_up.rs"),
    ),
    (
        "app/sign-in/page.rs",
        include_str!("../templates/auth/sign_in.rs"),
    ),
    (
        "app/forgot-password/page.rs",
        include_str!("../templates/auth/forgot_password.rs"),
    ),
    (
        "app/choose-password/[token]/page.rs",
        include_str!("../templates/auth/choose_password.rs"),
    ),
    (
        "app/account/guard.rs",
        include_str!("../templates/auth/guard.rs"),
    ),
    (
        "app/account/page.rs",
        include_str!("../templates/auth/account.rs"),
    ),
];

const AUTH_LIB_RS: &str = include_str!("../templates/auth/lib.rs");
const AUTH_MAIN_RS: &str = include_str!("../templates/auth/main.rs");
const README_AUTH: &str = include_str!("../templates/auth/README.part.md");
const POSTGRES_DB_RS: &str = include_str!("../templates/postgres/db.rs");
const POSTGRES_MIGRATION: &str = include_str!("../templates/postgres/create_notes.sql");

/// The header's link to the account, which sends visitors who are not signed in to sign in.
const NAV_AUTH: &str = r#" <a class="account" href={Route::Account}>"Account"</a>"#;

const STYLES_AUTH: &str = r#"
.account { float: right; }
label { display: block; margin: 16px 0; }
input { display: block; width: 100%; max-width: 360px; padding: 8px 12px; border: 1px solid #c9ccd1; border-radius: 8px; background: none; color: inherit; font: inherit; }
button { margin: 8px 0; padding: 8px 16px; border: 1px solid #c9ccd1; border-radius: 8px; background: none; color: inherit; font: inherit; cursor: pointer; }
"#;

/// The plain settings, with who the app's emails are from.
const AUTH_SERVER_TOML: &str = r#"[server]
host = "127.0.0.1"
port = 3000
mode = "development"
shutdown_timeout_seconds = 30
request_timeout_seconds = 60
max_concurrent_requests = 64
# The app's own address, which links in emails start with. Production needs it, here or as
# COLDFORGE_URL.
# url = "https://example.com"

[mail]
# Who emails are from. Production needs it, here or as COLDFORGE_MAIL_FROM, and
# COLDFORGE_SMTP_URL (smtps://user:password@smtp.example.com), which holds a password and so is
# only read from the environment.
# from = "__NAME__ <hello@example.com>"
"#;

const CARGO_TOML: &str = r#"[package]
name = "__NAME__"
version = "0.1.0"
edition = "2024"
rust-version = "1.100"
publish = false

[dependencies]
coldforge = __DEPENDENCY__
__ISLANDS_DEPENDENCY__tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
tracing-subscriber = { version = "0.3", default-features = false, features = ["env-filter", "fmt"] }

[build-dependencies]
coldforge = __BUILD_DEPENDENCY__

# Less debug information to write and link, so a rebuild after a save is about a third shorter.
# Backtraces still name your files and lines. To see variables in a debugger, delete both.
[profile.dev]
debug = "line-tables-only"

[profile.dev.package."*"]
debug = false

# This project is its own workspace, even when created inside another one.
[workspace]
"#;

const DATABASE_CARGO_TOML: &str = r#"[package]
name = "__NAME__"
version = "0.1.0"
edition = "2024"
rust-version = "1.100"
publish = false

[dependencies]
coldforge = __DEPENDENCY__
serde = { version = "1", features = ["derive"] }
__SQLX_DEPENDENCY__
__ISLANDS_DEPENDENCY__tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
tracing-subscriber = { version = "0.3", default-features = false, features = ["env-filter", "fmt"] }

[build-dependencies]
coldforge = __BUILD_DEPENDENCY__

# Less debug information to write and link, so a rebuild after a save is about a third shorter.
# Backtraces still name your files and lines. To see variables in a debugger, delete both.
[profile.dev]
debug = "line-tables-only"

[profile.dev.package."*"]
debug = false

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

const DOCKERFILE: &str = r#"__DOCKER_JS_STAGE__FROM rust:1-trixie AS build
__DOCKER_WASM__WORKDIR /src
ENV CARGO_TARGET_DIR=/build
COPY . .
__DOCKER_JS__RUN cargo build --locked --release --bin __NAME__

FROM gcr.io/distroless/cc-debian13:nonroot
WORKDIR /app
COPY --from=build /build/release/__NAME__ /app/server
COPY --from=build /src/coldforge.toml /app/coldforge.toml
# Behind a proxy, run with COLDFORGE_TRUSTED_PROXIES set to its address, or every visitor
# shares one rate limit.
ENV HOST=0.0.0.0 PORT=8080 COLDFORGE_ENV=production
EXPOSE 8080
ENTRYPOINT ["/app/server"]
"#;

/// Like the plain Dockerfile, plus a `/data` folder the non-root user can write, for SQLite.
const SQLITE_DOCKERFILE: &str = r#"__DOCKER_JS_STAGE__FROM rust:1-trixie AS build
__DOCKER_WASM__WORKDIR /src
ENV CARGO_TARGET_DIR=/build
COPY . .
__DOCKER_JS__RUN cargo build --locked --release --bin __NAME__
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
# Behind a proxy, run with COLDFORGE_TRUSTED_PROXIES set to its address, or every visitor
# shares one rate limit.
ENV HOST=0.0.0.0 PORT=8080 COLDFORGE_ENV=production DATABASE_URL=sqlite:///data/app.db
EXPOSE 8080
ENTRYPOINT ["/app/server"]
"#;

const BUILD_RS: &str = r#"//! Turns app/ into routes at build time.

fn main() {
    coldforge::build();
}
"#;

/// `sqlx::migrate!()` embeds `migrations/`, so a new or changed migration must rebuild the app.
const DATABASE_BUILD_RS: &str = r#"//! Turns app/ into routes at build time.

fn main() {
    // `sqlx::migrate!()` embeds these files: a new or changed migration rebuilds the app.
    println!("cargo:rerun-if-changed=migrations");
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
                <header><a href={Route::Home}>"__NAME__"</a>__NAV__</header>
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
        __PAGE_JS_VIEW__}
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
__STYLES_ISLANDS____STYLES_JS____STYLES_AUTH__"#;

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
__README_ISLANDS____README_JS__
## Deploy

Generate and commit `Cargo.lock` with `cargo generate-lockfile`. Build with
`cargo build --locked --release`, or run `docker build -t __NAME__ .` with the generated
Dockerfile. If you used `--coldforge-path`, put the dependency in the build context and
update the manifest to a container-visible path, or switch to the Git dependency.

Set `COLDFORGE_ENV=production` and supply `COLDFORGE_SECRET` through your runtime's secret
configuration. Use the same secret on each instance and terminate TLS at a reverse proxy.
Set `COLDFORGE_TRUSTED_PROXIES` to the proxy's address, or every visitor shares one rate limit.
The container defaults to production mode and port 8080. Point your liveness probe at
`GET /_cf/health`. Add a separate readiness check if your app depends on external services.
"#;

const DATABASE_LIB_RS: &str = r#"//! __NAME__: a Coldforge app. Pages live in app/.

pub mod db;

/// What every page and action can ask for with `State<AppState>`.
#[derive(Clone)]
pub struct AppState {
    /// The __DATABASE__ connection pool.
    pub db: sqlx::__POOL__,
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

const SQLITE_MIGRATION: &str = r#"-- Migrations run at startup, in file name order, each one once. Add the next change as a new
-- file with the next number; never edit a file that has been applied.
CREATE TABLE notes (
    id INTEGER PRIMARY KEY,
    body TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
"#;

const DATABASE_MAIN_RS: &str = r#"//! Opens the database, then serves the app on HOST:PORT, by default 127.0.0.1:3000.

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

const DATABASE_PAGE_RS: &str = r#"use coldforge::prelude::*;
__PAGE_ISLANDS_USE__
use crate::AppState;

/// Reads the notes from the database and shows a form that adds one. The list is live: every
/// open page gets the new one when an action revalidates the `notes` tag.
#[page]
async fn page(State(state): State<AppState>, form: FormState<add_note>) -> Result<View> {
    let notes: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, body FROM notes ORDER BY id DESC LIMIT 50")
            .fetch_all(&state.db)
            .await?;
    Ok(view! {
        <h1>"Welcome to __NAME__"</h1>
        <p>"These notes are rows in __DATABASE__. The page reads them in " <code>"app/page.rs"</code> ", and the form below writes one."</p>
        <ActionForm action={add_note}>
            {form.message().map(|message| view! { <p>{message}</p> })}
            <label>"Note " <input name="body" value={form.old("body")} /></label>
            {form.error("body").map(|error| view! { <p>{error}</p> })}
            <button>"Add"</button>
        </ActionForm>
        __PAGE_ISLANDS_VIEW____PAGE_JS_VIEW__<Live tags=["notes"]>
            <ul>
                {notes.into_iter().map(|(_, body)| view! { <li>{body}</li> }).collect::<Vec<_>>()}
            </ul>
        </Live>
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
    sqlx::query("INSERT INTO notes (body) VALUES ($1)")
        .bind(body)
        .execute(&state.db)
        .await?;
    revalidate_tag("notes");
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
__README_ISLANDS____README_JS__
## Database

- `src/db.rs` opens the pool and applies the migrations. `src/main.rs` calls it before the
  server starts, and the pool lives in `AppState`, which pages and actions take as
  `State<AppState>`.
- The database is the file `data/app.db`, created on first start and ignored by git. Set
  `DATABASE_URL` (for example `sqlite://other.db`) to use another file.
- `migrations/` holds the schema as numbered `.sql` files, applied once each at startup and
  embedded in the binary. Add a change as a new file with the next number, and never edit
  one that has run.
- `app/page.rs` shows the loop: the page reads rows and an `#[action]` writes one. Queries use
  `sqlx::query` and `query_as` with `.bind`, which are checked when they run, so the project
  builds without a database. Always pass values with `.bind`; never put them into the SQL text
  with `format!`.
__README_AUTH__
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

const POSTGRES_README_MD: &str = r#"# __NAME__

A [Coldforge](https://github.com/konstantinos193/coldforge) app with Postgres through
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
__README_ISLANDS____README_JS__
## Database

- The app connects to `DATABASE_URL`, by default
  `postgres://postgres:postgres@localhost:5432/postgres`. A server to develop with:
  `docker run -e POSTGRES_PASSWORD=postgres -p 127.0.0.1:5432:5432 postgres:18`.
- `src/db.rs` opens the pool and applies the migrations. `src/main.rs` calls it before the
  server starts, and the pool lives in `AppState`, which pages and actions take as
  `State<AppState>`.
- `migrations/` holds the schema as numbered `.sql` files, applied once each at startup and
  embedded in the binary. Add a change as a new file with the next number, and never edit
  one that has run.
- `app/page.rs` shows the loop: the page reads rows and an `#[action]` writes one. Queries use
  `sqlx::query` and `query_as` with `.bind`, which are checked when they run, so the project
  builds without a database. Always pass values with `.bind`; never put them into the SQL text
  with `format!`.
__README_AUTH__
## Deploy

Generate and commit `Cargo.lock` with `cargo generate-lockfile`. Build with
`cargo build --locked --release`, or run `docker build -t __NAME__ .` with the generated
Dockerfile. If you used `--coldforge-path`, put the dependency in the build context and
update the manifest to a container-visible path, or switch to the Git dependency.

Set `DATABASE_URL` (add `?sslmode=verify-full` when the database is on another machine),
`COLDFORGE_ENV=production` and `COLDFORGE_SECRET` through your runtime's secret configuration.
Use the same secret on each instance, and terminate TLS at a reverse proxy. The container
defaults to production mode and port 8080. Point your liveness probe at `GET /_cf/health`.
"#;

/// The app's dependency on its islands crate, in `[dependencies]`.
const ISLANDS_DEPENDENCY: &str = "__NAME__-islands = { path = \"islands\" }\n";

/// The Dockerfile's build stage needs the WebAssembly target for the islands.
const DOCKER_WASM: &str = "RUN rustup target add wasm32-unknown-unknown\n";

const ISLANDS_CARGO_TOML: &str = r#"[package]
name = "__NAME__-islands"
version = "0.1.0"
edition = "2024"
rust-version = "1.100"
publish = false

[dependencies]
coldforge = __ISLAND_DEPENDENCY__
"#;

const ISLANDS_LIB_RS: &str = r#"//! __NAME__'s islands: components that also run in the browser.
//!
//! The server renders them into pages like any component. The app's build script compiles
//! this crate to WebAssembly, and the browser hydrates each island from the server's HTML.
//! This crate cannot reach the app's code, so nothing from the server leaks into the browser.

use coldforge::prelude::*;

/// A counter: the server renders the starting value, the browser makes the buttons work.
#[island]
pub fn Counter(start: i32) -> View {
    let count = signal(start);
    view! {
        <div class="counter">
            <button type="button" on:click={move |_| count.update(|n| *n -= 1)}>"−"</button>
            <output>{count}</output>
            <button type="button" on:click={move |_| count.update(|n| *n += 1)}>"+"</button>
        </div>
    }
}
"#;

const PAGE_RS_ISLANDS: &str = r#"use coldforge::prelude::*;
use __LIB___islands::{Counter, CounterProps};

#[page]
fn page() -> View {
    view! {
        <h1>"Welcome to __NAME__"</h1>
        <p>"This counter is an island. The server rendered it, then the browser made the buttons work from a small WebAssembly file. Change it in " <code>"islands/src/lib.rs"</code> "."</p>
        <Counter start={0} />
        <p>"The rest of the page is plain HTML. Edit " <code>"app/page.rs"</code> " and save: " <code>"coldforge dev"</code> " rebuilds and reloads it."</p>
        __PAGE_JS_VIEW__}
}
"#;

/// With a database and islands, the notes page imports the counter...
const PAGE_ISLANDS_USE: &str = "use __LIB___islands::{Counter, CounterProps};
";

/// ...and shows it under the form.
const PAGE_ISLANDS_VIEW: &str = "<Counter start={0} />
        ";

const STYLES_ISLANDS: &str = r#"
.counter { display: flex; align-items: center; gap: 12px; margin: 24px 0; }
.counter output { min-width: 3ch; font-size: 24px; text-align: center; }
.counter button { width: 40px; height: 40px; border: 1px solid #c9ccd1; border-radius: 8px; background: none; color: inherit; font-size: 20px; cursor: pointer; }
"#;

const README_ISLANDS: &str = r#"
## Islands

`islands/` holds the parts that run in the browser. Each `#[island]` there renders on the
server like any component, and the build script compiles the crate to WebAssembly so the
browser can make it interactive. Pages without islands still ship no JavaScript. The
WebAssembly build needs its target once:

```sh
rustup target add wasm32-unknown-unknown
```

Set `COLDFORGE_SKIP_ISLANDS=1` to build without it: islands then render but do not react.
"#;

/// The files `--js` adds: the npm packages and a component of the app's own.
const JS_FILES: [(&str, &str); 2] = [("package.json", PACKAGE_JSON), ("js/Hello.jsx", HELLO_JSX)];

/// Exact versions, so a build months from now bundles the same code. `npm install` writes the
/// lockfile, which the Dockerfile's `npm ci` needs.
const PACKAGE_JSON: &str = r#"{
  "name": "__NAME__",
  "private": true,
  "description": "npm components for <JsIsland>. Node is needed to build only; the server never runs it.",
  "type": "module",
  "dependencies": {
    "preact": "11.3.0"
  },
  "devDependencies": {
    "esbuild": "0.28.2"
  }
}
"#;

const HELLO_JSX: &str = r#"// A Preact component, mounted by <JsIsland src="./js/Hello.jsx"> in app/page.rs. The server
// sends `name`; the button works once the component is mounted. React components work too:
// `react` is bundled as Preact's compatibility layer.
import { useState } from "preact/hooks";

export default function Hello({ name }) {
  const [waves, setWaves] = useState(0);
  return (
    <p class="hello">
      Hello from npm, {name}!{" "}
      <button type="button" onClick={() => setWaves(waves + 1)}>
        Wave back ({waves})
      </button>
    </p>
  );
}
"#;

/// `npm ci` in a stage of its own: the build stage takes `node_modules` from it, and the final
/// image has no Node.
const DOCKER_JS_STAGE: &str = r#"FROM node:26-trixie-slim AS js
WORKDIR /src
COPY package.json package-lock.json ./
RUN npm ci

"#;

const DOCKER_JS: &str = "COPY --from=js /src/node_modules node_modules\n";

const PAGE_JS_VIEW: &str = r#"<JsIsland src="./js/Hello.jsx" props={std::collections::BTreeMap::from([("name", "__NAME__")])}>
            <p class="hello">"Hello from npm, __NAME__!"</p>
        </JsIsland>
    "#;

const STYLES_JS: &str = r#"
.hello button { margin-left: 8px; padding: 4px 12px; border: 1px solid #c9ccd1; border-radius: 8px; background: none; color: inherit; font: inherit; cursor: pointer; }
"#;

const README_JS: &str = r#"
## npm components

`<JsIsland src="./js/Hello.jsx" props={...}>` mounts a Preact or React component in the
browser, over the fallback the server rendered inside the tag. `src` can also name a package
from `package.json`, as `"package:Export"`. The build bundles every one it finds in `app/` and
`src/` with esbuild, so install the packages once, and after changing `package.json`:

```sh
npm install
```

Node is needed to build only: the binary embeds the bundle and never runs Node. Commit
`package-lock.json`; the Dockerfile installs from it with `npm ci`. Set `COLDFORGE_SKIP_JS=1`
to build without the components: pages then show their fallbacks.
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
    fn rust_keywords_are_refused_as_names() {
        for keyword in ["gen", "async", "fn", "match", "try", "yield", "dyn"] {
            let error = check_name(keyword).unwrap_err();
            assert!(error.contains("Rust keyword"), "{keyword}: {error}");
        }
        // `-` becomes `_` in the library name, so these are fine.
        assert!(check_name("gen-site").is_ok());
        assert!(check_name("async-app").is_ok());
        assert!(check_name("generate").is_ok());
    }

    #[test]
    fn registry_source_matches_this_command_line() {
        let dependencies = dependencies(&Source::Registry, Template::Basic, None).unwrap();
        assert_eq!(
            dependencies.app,
            format!("{{ version = \"{}\" }}", env!("CARGO_PKG_VERSION"))
        );
        assert!(
            dependencies
                .build
                .ends_with("default-features = false, features = [\"build\"] }")
        );
    }

    #[test]
    fn git_source_points_at_the_repository() {
        let dependencies = dependencies(&Source::Git, Template::Basic, None).unwrap();
        assert_eq!(dependencies.app, format!("{{ git = \"{REPOSITORY}\" }}"));
        assert!(
            dependencies
                .build
                .ends_with("default-features = false, features = [\"build\"] }")
        );
    }

    #[test]
    fn islands_build_the_wasm_and_use_the_island_feature() {
        let dependencies = dependencies(&Source::Registry, Template::Islands, None).unwrap();
        let version = format!("version = \"{}\"", env!("CARGO_PKG_VERSION"));
        assert_eq!(
            dependencies.build,
            format!("{{ {version}, default-features = false, features = [\"build-islands\"] }}")
        );
        assert_eq!(
            dependencies.island,
            format!("{{ {version}, default-features = false, features = [\"island\"] }}")
        );
    }
}
