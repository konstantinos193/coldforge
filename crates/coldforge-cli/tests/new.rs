#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

fn coldforge_crate() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../coldforge")
}

fn new(path: &Path, extra: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_coldforge"))
        .arg("new")
        .arg(path)
        .args(extra)
        .output()
        .unwrap()
}

#[test]
fn new_project_compiles_as_generated() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("my-app");
    let coldforge = coldforge_crate();
    let output = new(&project, &["--coldforge-path", coldforge.to_str().unwrap()]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for file in [
        "Cargo.toml",
        "coldforge.toml",
        "Dockerfile",
        ".dockerignore",
        ".gitignore",
        "build.rs",
        "src/lib.rs",
        "src/main.rs",
        "app/layout.rs",
        "app/page.rs",
        "app/not_found.rs",
        "styles/app.css",
        "README.md",
    ] {
        assert!(project.join(file).is_file(), "{file} is missing");
    }
    let main = std::fs::read_to_string(project.join("src/main.rs")).unwrap();
    assert!(main.contains("my_app::router()"), "{main}");
    let dockerfile = std::fs::read_to_string(project.join("Dockerfile")).unwrap();
    assert!(dockerfile.contains("cargo build --locked --release --bin my-app"));
    assert!(dockerfile.contains("/build/release/my-app /app/server"));

    // Share one target folder between runs so only the first one compiles the dependencies.
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/coldforge-new-test");
    let check = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(["check", "--quiet"])
        .current_dir(&project)
        .env("CARGO_TARGET_DIR", target)
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "the generated project does not compile:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );

    let routes = Command::new(env!("CARGO_BIN_EXE_coldforge"))
        .arg("routes")
        .arg(&project)
        .output()
        .unwrap();
    let table = String::from_utf8(routes.stdout).unwrap();
    assert!(table.contains("GET, HEAD  /  app/page.rs"), "{table}");
}

#[test]
fn new_with_sqlite_compiles_as_generated() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("notes-app");
    let coldforge = coldforge_crate();
    let output = new(
        &project,
        &[
            "--coldforge-path",
            coldforge.to_str().unwrap(),
            "--db",
            "sqlite",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for file in [
        "src/db.rs",
        "migrations/0001_create_notes.sql",
        "app/page.rs",
        "Dockerfile",
    ] {
        assert!(project.join(file).is_file(), "{file} is missing");
    }
    let read = |file: &str| std::fs::read_to_string(project.join(file)).unwrap();
    let manifest = read("Cargo.toml");
    assert!(
        manifest.contains(r#"sqlx = { version = "=0.9.1""#),
        "{manifest}"
    );
    assert!(manifest.contains("default-features = false"), "{manifest}");
    assert!(!manifest.contains("__"), "{manifest}");
    assert!(read(".gitignore").contains("/data"));
    assert!(read(".dockerignore").contains("/data"));
    assert!(read("Dockerfile").contains("VOLUME /data"));
    // Values reach the database as bound parameters, never through format!.
    let page = read("app/page.rs");
    assert!(page.contains(".bind(body)"), "{page}");
    assert!(!page.contains("format!"), "{page}");

    // Its own target folder: the default features differ from the plain project's.
    let target =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/coldforge-new-sqlite-test");
    let check = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(["check", "--quiet"])
        .current_dir(&project)
        .env("CARGO_TARGET_DIR", target)
        .env_remove("DATABASE_URL")
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "the generated project does not compile:
{}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn new_with_postgres_compiles_as_generated() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("notes-app");
    let coldforge = coldforge_crate();
    let path = coldforge.to_str().unwrap();
    let output = new(&project, &["--db", "postgres", "--coldforge-path", path]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let read = |file: &str| std::fs::read_to_string(project.join(file)).unwrap();
    for file in ["Cargo.toml", "README.md", "src/lib.rs", "app/page.rs"] {
        assert!(!read(file).contains("__"), "{file}: {}", read(file));
    }
    assert!(read("src/lib.rs").contains("sqlx::PgPool"));
    assert!(read("migrations/0001_create_notes.sql").contains("GENERATED"));
    assert!(read("app/page.rs").contains(".bind(body)"));
    // Nothing is kept in a file next to the app.
    assert!(!read("Dockerfile").contains("VOLUME"));
    assert!(!read(".gitignore").contains("/data"));
    assert!(!project.join("src/accounts.rs").exists());

    let target =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/coldforge-new-sqlite-test");
    let check = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(["check", "--quiet"])
        .current_dir(&project)
        .env("CARGO_TARGET_DIR", target)
        .env_remove("DATABASE_URL")
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "the generated project does not compile:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn accounts_go_with_islands_and_npm_components() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("all");
    let options = ["--db", "sqlite", "--auth", "--islands", "--js"];
    assert!(new(&project, &options).status.success());
    let read = |file: &str| std::fs::read_to_string(project.join(file)).unwrap();
    assert!(read("src/lib.rs").contains("pub mod accounts"));
    assert!(read("app/layout.rs").contains("Route::Account"));
    let manifest = read("Cargo.toml");
    assert!(
        manifest.contains(r#"features = ["accounts", "mail", "sqlite"]"#),
        "{manifest}"
    );
    for file in ["Cargo.toml", "README.md", "src/main.rs", "coldforge.toml"] {
        assert!(!read(file).contains("__"), "{file}: {}", read(file));
    }
}

#[test]
fn new_without_db_has_no_database_files() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("plain");
    assert!(new(&project, &[]).status.success());
    assert!(!project.join("migrations").exists());
    assert!(!project.join("src/db.rs").exists());
    let manifest = std::fs::read_to_string(project.join("Cargo.toml")).unwrap();
    assert!(!manifest.contains("sqlx"), "{manifest}");
}

#[test]
fn new_refuses_an_unknown_database() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("site");
    let output = new(&project, &["--db", "oracle"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("not a database"));
    assert!(!project.exists());
    assert!(!new(&project, &["--db"]).status.success());
}

#[test]
fn new_depends_on_crates_io_at_its_own_version_by_default() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("site");
    assert!(new(&project, &[]).status.success());
    let manifest = std::fs::read_to_string(project.join("Cargo.toml")).unwrap();
    let dependency = format!(
        "coldforge = {{ version = \"{}\" }}",
        env!("CARGO_PKG_VERSION")
    );
    assert!(manifest.contains(&dependency), "{manifest}");
    assert!(manifest.contains("[workspace]"), "{manifest}");
}

/// Both kinds of project rebuild with less debug information: the linker's share of the wait.
#[test]
fn new_projects_rebuild_with_less_debug_information() {
    let parent = tempfile::tempdir().unwrap();
    for (name, flags) in [("plain", &[][..]), ("data", &["--db", "sqlite"][..])] {
        let project = parent.path().join(name);
        assert!(new(&project, flags).status.success());
        let manifest = std::fs::read_to_string(project.join("Cargo.toml")).unwrap();
        assert!(
            manifest.contains("[profile.dev]\ndebug = \"line-tables-only\""),
            "{manifest}"
        );
        assert!(
            manifest.contains("[profile.dev.package.\"*\"]\ndebug = false"),
            "{manifest}"
        );
    }
}

#[test]
fn new_with_git_depends_on_the_repository() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("site");
    assert!(new(&project, &["--git"]).status.success());
    let manifest = std::fs::read_to_string(project.join("Cargo.toml")).unwrap();
    assert!(
        manifest
            .contains(r#"coldforge = { git = "https://github.com/konstantinos193/coldforge" }"#),
        "{manifest}"
    );
}

#[test]
fn new_refuses_bad_names_and_full_folders() {
    let parent = tempfile::tempdir().unwrap();

    let output = new(&parent.path().join("My App"), &[]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("not a valid project name"));

    let full = parent.path().join("full");
    std::fs::create_dir(&full).unwrap();
    std::fs::write(full.join("keep.txt"), "mine").unwrap();
    let output = new(&full, &[]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("not empty"));
    assert_eq!(
        std::fs::read_to_string(full.join("keep.txt")).unwrap(),
        "mine"
    );
}

#[test]
fn unknown_commands_and_extra_arguments_fail() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_coldforge"))
            .args(args)
            .output()
            .unwrap()
    };
    assert!(!run(&["deploy"]).status.success());
    assert!(!run(&["build", "a", "b"]).status.success());
    let help = run(&["--help"]);
    assert!(help.status.success());
    let help = String::from_utf8(help.stdout).unwrap();
    for command in ["new", "dev", "build", "start", "routes"] {
        assert!(help.contains(&format!("  {command} ")), "{help}");
    }
}

#[test]
fn every_command_prints_its_help_without_touching_a_project() {
    // An empty folder: no app/, no Cargo.toml. Help must not look for either.
    let empty = tempfile::tempdir().unwrap();
    for command in ["new", "dev", "build", "start", "routes"] {
        for flag in ["--help", "-h"] {
            let output = Command::new(env!("CARGO_BIN_EXE_coldforge"))
                .args([command, flag])
                .current_dir(empty.path())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{command} {flag}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let help = String::from_utf8(output.stdout).unwrap();
            assert!(
                help.starts_with(&format!("Usage: coldforge {command}")),
                "{command} {flag}: {help}"
            );
        }
    }
    // `new my-app --help` prints help too, and creates nothing.
    let output = new(&empty.path().join("my-app"), &["--help"]);
    assert!(output.status.success());
    assert_eq!(std::fs::read_dir(empty.path()).unwrap().count(), 0);
}

#[test]
fn new_refuses_git_and_a_local_path_together_in_either_order() {
    let parent = tempfile::tempdir().unwrap();
    let coldforge = coldforge_crate();
    let local = coldforge.to_str().unwrap();
    for (index, flags) in [
        ["--git", "--coldforge-path", local],
        ["--coldforge-path", local, "--git"],
    ]
    .iter()
    .enumerate()
    {
        let project = parent.path().join(format!("source-{index}"));
        let output = new(&project, flags);
        assert!(!output.status.success(), "{flags:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("--git and --coldforge-path"), "{stderr}");
        assert!(!project.exists(), "{flags:?} wrote {}", project.display());
    }
}

#[test]
fn new_refuses_rust_keywords_before_writing() {
    let parent = tempfile::tempdir().unwrap();
    for name in ["gen", "async", "fn"] {
        let project = parent.path().join(name);
        let output = new(&project, &[]);
        assert!(!output.status.success(), "{name}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("Rust keyword"), "{name}: {stderr}");
        assert!(!project.exists(), "{name}");
    }
}

#[test]
fn sqlite_build_script_tracks_migrations() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("notes");
    assert!(new(&project, &["--db", "sqlite"]).status.success());
    let build = std::fs::read_to_string(project.join("build.rs")).unwrap();
    assert!(
        build.contains(r#"println!("cargo:rerun-if-changed=migrations");"#),
        "{build}"
    );
    assert!(build.contains("coldforge::build();"), "{build}");
    // Without a database there are no migrations to track.
    let plain = parent.path().join("plain");
    assert!(new(&plain, &[]).status.success());
    let build = std::fs::read_to_string(plain.join("build.rs")).unwrap();
    assert!(!build.contains("migrations"), "{build}");
}

#[test]
fn new_with_islands_compiles_as_generated() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("my-app");
    let coldforge = coldforge_crate();
    let output = new(
        &project,
        &["--islands", "--coldforge-path", coldforge.to_str().unwrap()],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let told = String::from_utf8_lossy(&output.stdout);
    assert!(
        told.contains("rustup target add wasm32-unknown-unknown"),
        "{told}"
    );

    let read = |file: &str| std::fs::read_to_string(project.join(file)).unwrap();
    let manifest = read("Cargo.toml");
    assert!(
        manifest.contains("my-app-islands = { path = \"islands\" }"),
        "{manifest}"
    );
    assert!(
        manifest.contains("features = [\"build-islands\"]"),
        "{manifest}"
    );
    let islands = read("islands/Cargo.toml");
    assert!(islands.contains("name = \"my-app-islands\""), "{islands}");
    assert!(
        islands.contains("default-features = false, features = [\"island\"]"),
        "{islands}"
    );
    assert!(read("islands/src/lib.rs").contains("#[island]\npub fn Counter"));
    assert!(read("app/page.rs").contains("<Counter start={0} />"));
    assert!(read("Dockerfile").contains("RUN rustup target add wasm32-unknown-unknown\n"));
    assert!(read("README.md").contains("## Islands"));
    assert!(read("styles/app.css").contains(".counter"));
    for file in ["Cargo.toml", "app/page.rs", "Dockerfile", "README.md"] {
        assert!(!read(file).contains("__"), "{file} has a placeholder left");
    }

    // The islands' WebAssembly build is checked in CI's islands job, which has the target and
    // a browser. Here the app and its islands crate must compile for the server.
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/coldforge-new-test");
    let check = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(["check", "--quiet"])
        .current_dir(&project)
        .env("CARGO_TARGET_DIR", target)
        .env("COLDFORGE_SKIP_ISLANDS", "1")
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "the generated islands project does not compile:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn new_with_islands_and_sqlite_compiles_as_generated() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("both-app");
    let coldforge = coldforge_crate();
    let output = new(
        &project,
        &[
            "--islands",
            "--db",
            "sqlite",
            "--coldforge-path",
            coldforge.to_str().unwrap(),
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let read = |file: &str| std::fs::read_to_string(project.join(file)).unwrap();
    let manifest = read("Cargo.toml");
    assert!(manifest.contains("both-app-islands = { path = \"islands\" }"));
    assert!(manifest.contains("sqlx = "), "{manifest}");
    assert!(manifest.contains("features = [\"build-islands\"]"));
    let page = read("app/page.rs");
    assert!(
        page.contains("use both_app_islands::{Counter, CounterProps};"),
        "{page}"
    );
    assert!(page.contains("<Counter start={0} />"), "{page}");
    assert!(page.contains(".bind(body)"), "{page}");
    let dockerfile = read("Dockerfile");
    assert!(dockerfile.contains("rustup target add wasm32-unknown-unknown"));
    assert!(dockerfile.contains("VOLUME /data"));
    let readme = read("README.md");
    assert!(readme.contains("## Islands") && readme.contains("## Database"));
    assert!(project.join("islands/src/lib.rs").is_file());
    assert!(project.join("src/db.rs").is_file());
    for file in ["Cargo.toml", "app/page.rs", "Dockerfile", "README.md"] {
        assert!(!read(file).contains("__"), "{file} has a placeholder left");
    }

    // Shares the sqlite test's target folder, so sqlx and SQLite are compiled once.
    let target =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/coldforge-new-sqlite-test");
    let check = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(["check", "--quiet"])
        .current_dir(&project)
        .env("CARGO_TARGET_DIR", target)
        .env("COLDFORGE_SKIP_ISLANDS", "1")
        .env_remove("DATABASE_URL")
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "the generated islands and sqlite project does not compile:
{}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn new_without_islands_has_none() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("plain");
    let output = new(&project, &[]);
    assert!(output.status.success());
    assert!(!project.join("islands").exists());
    let read = |file: &str| std::fs::read_to_string(project.join(file)).unwrap();
    assert!(read("Cargo.toml").contains("features = [\"build\"]"));
    assert!(!read("Dockerfile").contains("wasm32"));
    assert!(!read("README.md").contains("## Islands"));
    for file in [
        "Cargo.toml",
        "app/page.rs",
        "Dockerfile",
        "README.md",
        "styles/app.css",
    ] {
        assert!(!read(file).contains("__"), "{file} has a placeholder left");
    }
    let told = String::from_utf8_lossy(&output.stdout);
    assert!(!told.contains("wasm32"), "{told}");
    // Nor any npm.
    assert!(!project.join("package.json").exists());
    assert!(!project.join("js").exists());
    assert!(!read(".gitignore").contains("node_modules"));
    assert!(!read("Dockerfile").contains("node"));
    assert!(!read("app/page.rs").contains("JsIsland"));
    assert!(!told.contains("npm"), "{told}");
}

#[test]
fn new_with_js_bundles_its_component_as_generated() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("js-app");
    let coldforge = coldforge_crate();
    let output = new(
        &project,
        &["--js", "--coldforge-path", coldforge.to_str().unwrap()],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let told = String::from_utf8_lossy(&output.stdout);
    assert!(told.contains("npm install"), "{told}");

    let read = |file: &str| std::fs::read_to_string(project.join(file)).unwrap();
    let package = read("package.json");
    assert!(package.contains("\"name\": \"js-app\""), "{package}");
    assert!(package.contains("\"preact\": \"11.3.0\""), "{package}");
    assert!(package.contains("\"esbuild\": \"0.28.2\""), "{package}");
    assert!(read("js/Hello.jsx").contains("export default function Hello"));
    let page = read("app/page.rs");
    assert!(page.contains("<JsIsland src=\"./js/Hello.jsx\""), "{page}");
    assert!(page.contains("(\"name\", \"js-app\")"), "{page}");
    for ignore in [".gitignore", ".dockerignore"] {
        assert!(read(ignore).contains("/node_modules\n"), "{ignore}");
    }
    let dockerfile = read("Dockerfile");
    assert!(
        dockerfile.starts_with("FROM node:26-trixie-slim AS js\n"),
        "{dockerfile}"
    );
    assert!(dockerfile.contains("RUN npm ci\n"), "{dockerfile}");
    assert!(
        dockerfile.contains("COPY . .\nCOPY --from=js /src/node_modules node_modules\n"),
        "{dockerfile}"
    );
    assert!(read("README.md").contains("## npm components"));
    assert!(read("styles/app.css").contains(".hello"));
    for file in [
        "Cargo.toml",
        "app/page.rs",
        "Dockerfile",
        "README.md",
        "package.json",
        "styles/app.css",
        ".gitignore",
    ] {
        assert!(!read(file).contains("__"), "{file} has a placeholder left");
    }

    // The build script bundles the component with esbuild and Preact: those `examples/hello`
    // installs (run `npm ci` there), linked in where `npm install` would put them. Where links
    // need privileges (Windows), the build skips the bundle and only the Rust is checked.
    let hello_modules =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/hello/node_modules");
    #[cfg(unix)]
    let skip = {
        assert!(
            hello_modules.join("esbuild").is_dir(),
            "run `npm ci` in examples/hello: this test bundles with its esbuild"
        );
        std::os::unix::fs::symlink(&hello_modules, project.join("node_modules")).unwrap();
        "0"
    };
    #[cfg(not(unix))]
    let skip = {
        let _ = hello_modules;
        "1"
    };
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/coldforge-new-test");
    let check = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(["check", "--quiet"])
        .current_dir(&project)
        .env("CARGO_TARGET_DIR", target)
        .env("COLDFORGE_SKIP_JS", skip)
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "the generated js project does not build:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn new_with_js_islands_and_sqlite_has_every_part() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("all-app");
    let output = new(&project, &["--js", "--islands", "--db", "sqlite"]);
    assert!(output.status.success());
    let read = |file: &str| std::fs::read_to_string(project.join(file)).unwrap();
    let page = read("app/page.rs");
    assert!(page.contains("<Counter start={0} />"), "{page}");
    assert!(page.contains("<JsIsland src=\"./js/Hello.jsx\""), "{page}");
    assert!(page.contains(".bind(body)"), "{page}");
    let ignore = read(".gitignore");
    assert!(
        ignore.contains("/data") && ignore.contains("/node_modules"),
        "{ignore}"
    );
    let dockerfile = read("Dockerfile");
    assert!(dockerfile.contains("RUN npm ci"), "{dockerfile}");
    assert!(
        dockerfile.contains("wasm32-unknown-unknown"),
        "{dockerfile}"
    );
    assert!(dockerfile.contains("VOLUME /data"), "{dockerfile}");
    let readme = read("README.md");
    for section in ["## Islands", "## npm components", "## Database"] {
        assert!(readme.contains(section), "{section}");
    }
    for file in [
        "Cargo.toml",
        "app/page.rs",
        "Dockerfile",
        "README.md",
        ".gitignore",
        ".dockerignore",
    ] {
        assert!(!read(file).contains("__"), "{file} has a placeholder left");
    }
}
