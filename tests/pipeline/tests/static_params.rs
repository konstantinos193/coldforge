//! A static page's `params` function reads the app's state and may fail (#119): the generated
//! router hands it the state, behind the app's middleware, and an export says why it failed.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use coldforge::cache::export_static;
use coldforge_pipeline_tests::{AppState, router};

// One test: what is prerendered is noted once per process.
#[tokio::test]
async fn params_come_from_the_state_and_their_failure_is_reported() {
    let state = AppState::new();
    let dir = tempfile::tempdir().unwrap();
    let error = export_static(router().with_state(state.clone()), dir.path())
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("the `params` function of /signed/{name} failed")
            && error.contains("nobody signed the guestbook"),
        "{error}"
    );
    assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());

    state
        .guestbook
        .lock()
        .unwrap()
        .extend(["Ada".to_owned(), "Grace H".to_owned()]);
    export_static(router().with_state(state.clone()), dir.path())
        .await
        .unwrap();
    for name in ["Ada", "Grace H"] {
        let page = dir.path().join("signed").join(name).join("index.html");
        let html = std::fs::read_to_string(&page).unwrap();
        assert!(html.contains(&format!("Signed by {name}")), "{html}");
    }

    // A name that is gone takes its page along (#111).
    state.guestbook.lock().unwrap().remove(0);
    export_static(router().with_state(state), dir.path())
        .await
        .unwrap();
    assert!(!dir.path().join("signed/Ada").exists());
    assert!(dir.path().join("signed/Grace H/index.html").exists());
}
