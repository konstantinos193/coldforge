//! The site is static: every page renders when it starts, and `coldforge build --prerender`
//! writes it as a folder any static host can serve.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

#[tokio::test]
async fn every_page_is_written_to_a_folder() {
    let dir = tempfile::tempdir().unwrap();
    coldforge::cache::export_static(site::router(), dir.path())
        .await
        .unwrap();
    let pages: Vec<_> = ["index.html", "roadmap/index.html", "docs/index.html"]
        .into_iter()
        .chain(
            [
                "routing", "route-handlers", "components", "streaming", "actions", "sessions",
                "islands", "npm", "caching", "testing", "configuration", "encryption",
                "deploying", "cli",
            ]
            .map(|name| Box::leak(format!("docs/{name}/index.html").into_boxed_str()) as &str),
        )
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
