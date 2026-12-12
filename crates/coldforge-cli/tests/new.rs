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
}
