//! The site is static: every page renders when it starts, and `coldforge build --prerender`
//! writes it as a folder any static host can serve.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

#[tokio::test]
async fn every_page_is_written_to_a_folder() {
    let dir = tempfile::tempdir().unwrap();
    coldforge::cache::export_static(site::router(), dir.path())
        .await
        .unwrap();
    let docs = [
        "routing",
        "links",
        "route-handlers",
        "components",
        "streaming",
        "live",
        "actions",
        "sessions",
        "accounts",
        "jobs",
        "islands",
        "npm",
        "caching",
        "testing",
        "configuration",
        "encryption",
        "deploying",
        "cli",
    ];
    let pages: Vec<String> = ["index.html", "roadmap/index.html", "docs/index.html"]
        .map(str::to_owned)
        .into_iter()
        .chain(docs.map(|name| format!("docs/{name}/index.html")))
        .collect();
    for page in &pages {
        let html = std::fs::read_to_string(dir.path().join(page))
            .unwrap_or_else(|e| panic!("{page}: {e}"));
        assert!(html.starts_with("<!DOCTYPE html>"), "{page}");
        assert!(!html.contains("cf:nonce"), "{page}");
    }
    for file in ["styles.css", "logo.svg", "favicon.svg"] {
        assert!(dir.path().join(file).is_file(), "{file}");
    }
}
