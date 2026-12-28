//! `coldforge new --auth`, attacked: the generated app runs `tests/security/accounts/attacks.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use std::path::Path;
use std::process::Command;

/// Makes an empty schema for the Postgres run, as a test of the generated app, which has sqlx.
const MAKE_SCHEMA: &str = r#"
#[tokio::test]
async fn make_schema() {
    let pool = sqlx::PgPool::connect(&std::env::var("DATABASE_URL").unwrap()).await.unwrap();
    for statement in ["DROP SCHEMA IF EXISTS cf_auth_test CASCADE", "CREATE SCHEMA cf_auth_test"] {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
}
"#;

fn attack(database: &str, url: Option<&str>) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("demo");
    let output = Command::new(env!("CARGO_BIN_EXE_coldforge"))
        .arg("new")
        .arg(&project)
        .args(["--db", database, "--auth", "--coldforge-path"])
        .arg(root.join("crates/coldforge"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // Nothing of the template is left unfilled, and values never go into the SQL text.
    for file in ["Cargo.toml", "src/lib.rs", "src/main.rs", "src/accounts.rs"] {
        let text = std::fs::read_to_string(project.join(file)).unwrap();
        assert!(!text.contains("__"), "{file}: {text}");
        assert!(!text.contains("format!"), "{file}: {text}");
    }

    std::fs::create_dir(project.join("tests")).unwrap();
    std::fs::copy(
        root.join("tests/security/accounts/attacks.rs"),
        project.join("tests/attacks.rs"),
    )
    .unwrap();
    let manifest = project.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    let dev = "[dev-dependencies]\ntower = { version = \"0.5\", features = [\"util\"] }\n\
               tokio = { version = \"1\", features = [\"macros\", \"rt\", \"sync\"] }\n\n[build-dependencies]";
    std::fs::write(&manifest, text.replace("[build-dependencies]", dev)).unwrap();

    if let Some(url) = url {
        std::fs::write(project.join("tests/schema.rs"), MAKE_SCHEMA).unwrap();
        run(&project, "schema", Some(url));
    }
    let output = run(&project, "attacks", url);
    assert!(output.contains("11 passed"), "{output}");
}

/// Run one test file of the project, which has to pass.
fn run(project: &Path, name: &str, url: Option<&str>) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut test = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    test.args(["test", "--quiet", "--test", name])
        .current_dir(project)
        // The two databases share what they can, and wait for each other.
        .env(
            "CARGO_TARGET_DIR",
            root.join("target/coldforge-new-auth-test"),
        )
        .env("CARGO_PROFILE_DEV_DEBUG", "0")
        .env("CARGO_INCREMENTAL", "0")
        // Argon2 without optimisation takes a second per password.
        .env("CARGO_PROFILE_DEV_PACKAGE_ARGON2_OPT_LEVEL", "3")
        .env("CARGO_PROFILE_DEV_PACKAGE_BLAKE2_OPT_LEVEL", "3")
        .env("RUSTFLAGS", "-D warnings")
        .env_remove("DATABASE_URL");
    if let Some(url) = url {
        test.env("DATABASE_URL", url);
    }
    let output = test.output().unwrap();
    assert!(
        output.status.success(),
        "{name}:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn accounts_in_sqlite_withstand_the_attacks() {
    attack("sqlite", None);
}

/// Needs `COLDFORGE_TEST_POSTGRES_URL`, a server where the test may make a database.
/// `COLDFORGE_REQUIRE_POSTGRES` fails the test without one, as CI does.
#[test]
fn accounts_in_postgres_withstand_the_attacks() {
    let Ok(server) = std::env::var("COLDFORGE_TEST_POSTGRES_URL") else {
        assert!(
            std::env::var_os("COLDFORGE_REQUIRE_POSTGRES").is_none(),
            "COLDFORGE_TEST_POSTGRES_URL is not set"
        );
        return;
    };
    let url = format!("{server}/postgres?options=-c%20search_path%3Dcf_auth_test");
    attack("postgres", Some(&url));
}

#[test]
fn auth_needs_a_database() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("demo");
    let output = Command::new(env!("CARGO_BIN_EXE_coldforge"))
        .arg("new")
        .arg(&project)
        .arg("--auth")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--db sqlite or --db postgres"));
    assert!(!project.exists());
}
