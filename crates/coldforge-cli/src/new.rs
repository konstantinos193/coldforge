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
pub fn create(dir: &Path, source: &Source, template: Template) -> Result<(), String> {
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
    let dependencies = dependencies(source, template)?;
    let lib = name.replace('-', "_");
    let islands = template == Template::Islands;
    // The template's own parts go in first: they hold __NAME__ and __LIB__ too.
    let fill = |text: &str| {
        text.replace(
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
        .replace("__NAME__", name)
        .replace("__LIB__", &lib)
        .replace("__DEPENDENCY__", &dependencies.app)
        .replace("__BUILD_DEPENDENCY__", &dependencies.build)
        .replace("__ISLAND_DEPENDENCY__", &dependencies.island)
    };
    let files = FILES
        .iter()
        .filter_map(|&(path, text)| match (path, template) {
            ("app/page.rs", Template::Islands) => Some((path, PAGE_RS_ISLANDS)),
            (path, Template::Basic) if path.starts_with("islands/") => None,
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
    Ok(())
}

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
fn dependencies(source: &Source, template: Template) -> Result<Dependencies, String> {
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
        app: format!("{{ {location} }}"),
        build: format!("{{ {location}, default-features = false, features = [\"{build}\"] }}"),
        island: format!("{{ {location}, default-features = false, features = [\"island\"] }}"),
    })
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
    ("islands/Cargo.toml", ISLANDS_CARGO_TOML),
    ("islands/src/lib.rs", ISLANDS_LIB_RS),
];

const CARGO_TOML: &str = r#"[package]
name = "__NAME__"
version = "0.1.0"
edition = "2024"
rust-version = "1.91"
publish = false

[dependencies]
coldforge = __DEPENDENCY__
__ISLANDS_DEPENDENCY__tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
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
__DOCKER_WASM__WORKDIR /src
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
__STYLES_ISLANDS__"#;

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
__README_ISLANDS__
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

/// The app's dependency on its islands crate, in `[dependencies]`.
const ISLANDS_DEPENDENCY: &str = "__NAME__-islands = { path = \"islands\" }\n";

/// The Dockerfile's build stage needs the WebAssembly target for the islands.
const DOCKER_WASM: &str = "RUN rustup target add wasm32-unknown-unknown\n";

const ISLANDS_CARGO_TOML: &str = r#"[package]
name = "__NAME__-islands"
version = "0.1.0"
edition = "2024"
rust-version = "1.91"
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
    }
}
"#;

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
        let dependencies = dependencies(&Source::Registry, Template::Basic).unwrap();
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
        let dependencies = dependencies(&Source::Git, Template::Basic).unwrap();
        assert_eq!(dependencies.app, format!("{{ git = \"{REPOSITORY}\" }}"));
        assert!(
            dependencies
                .build
                .ends_with("default-features = false, features = [\"build\"] }")
        );
    }

    #[test]
    fn islands_build_the_wasm_and_use_the_island_feature() {
        let dependencies = dependencies(&Source::Registry, Template::Islands).unwrap();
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
