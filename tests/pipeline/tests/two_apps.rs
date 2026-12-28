//! Two apps in one process (#133): each router exports its own static pages and files, whichever
//! was made last.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use std::path::Path;

use coldforge::cache::export_static;
use coldforge_pipeline_tests::AppState;

fn check(pipeline: &Path, site: &Path) {
    assert!(pipeline.join("signed/Ada/index.html").is_file());
    assert!(pipeline.join("hello.txt").is_file());
    assert!(!pipeline.join("docs").exists());

    assert!(site.join("docs/caching/index.html").is_file());
    assert!(!site.join("signed").exists());
    assert!(!site.join("hello.txt").exists());
}

#[tokio::test]
async fn each_router_exports_its_own_pages_and_files() {
    let state = AppState::new();
    state.guestbook.lock().unwrap().push("Ada".to_owned());
    for site_first in [true, false] {
        let (pipeline, site);
        if site_first {
            site = site::router();
            pipeline = coldforge_pipeline_tests::router().with_state(state.clone());
        } else {
            pipeline = coldforge_pipeline_tests::router().with_state(state.clone());
            site = site::router();
        }
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        export_static(pipeline, a.path()).await.unwrap();
        export_static(site, b.path()).await.unwrap();
        check(a.path(), b.path());
    }
}
