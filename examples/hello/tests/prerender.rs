//! M7: `coldforge build --prerender` writes the static pages, `/about` and the guides the docs
//! page lists, with every embedded file, to a folder a static host can serve.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use hello::AppState;

#[tokio::test]
async fn static_pages_and_files_are_written_to_a_folder() {
    let router = hello::router().with_state(AppState::demo());
    let dir = tempfile::tempdir().unwrap();
    coldforge::cache::export_static(router, dir.path())
        .await
        .unwrap();
    let read = |file: &str| {
        std::fs::read_to_string(dir.path().join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
    };

    let about = read("about/index.html");
    assert!(about.contains("<h1>About</h1>"), "{about}");
    // Each file is a whole page, inside the layout, with no nonce left for a visitor.
    assert!(about.starts_with("<!DOCTYPE html>"), "{about}");
    assert!(!about.contains("cf:nonce"), "{about}");
    for guide in ["getting-started", "deploying"] {
        let page = read(&format!("docs/guide/{guide}/index.html"));
        assert!(
            page.contains(&format!("<code>guide/{guide}</code>")),
            "{page}"
        );
    }
    // Dynamic pages are not written.
    assert!(!dir.path().join("rooms").exists());
    assert!(!dir.path().join("index.html").exists());

    // The stylesheet each page links is there too, at the URL it is linked by.
    let stylesheet = about
        .split(r#"rel="stylesheet" href="/"#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("a stylesheet link");
    assert!(dir.path().join(stylesheet).is_file(), "{stylesheet}");
    assert!(dir.path().join("notes.css").is_file());
}
