#![allow(missing_docs, clippy::unwrap_used)]

use std::process::Command;

#[test]
fn routes_prints_pages_handlers_boundaries_loading_files_and_stable_action_urls() {
    let project = tempfile::tempdir().unwrap();
    let app = project.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("page.rs"),
        "#[page] fn index() {}\n#[action] fn sign() {}",
    )
    .unwrap();
    std::fs::create_dir(app.join("api")).unwrap();
    std::fs::write(app.join("api/route.rs"), "pub fn get() {} pub fn post() {}").unwrap();
    std::fs::write(app.join("not_found.rs"), "#[page] fn page() {}").unwrap();
    std::fs::create_dir_all(app.join("rooms/[id]")).unwrap();
    std::fs::write(app.join("rooms/[id]/page.rs"), "#[page] fn page() {}").unwrap();
    std::fs::write(app.join("rooms/error.rs"), "#[page] fn page() {}").unwrap();
    std::fs::write(app.join("rooms/[id]/not_found.rs"), "#[page] fn page() {}").unwrap();
    std::fs::write(app.join("rooms/loading.rs"), "#[page] fn loading() {}").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_coldforge"))
        .arg("routes")
        .arg(project.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let table = String::from_utf8(output.stdout).unwrap();
    assert!(table.contains("GET, HEAD  /  app/page.rs"), "{table}");
    assert!(
        table.contains("GET, POST  /api  app/api/route.rs"),
        "{table}"
    );
    assert!(
        table.contains("POST  /_cf/action/d92516ef6ff92286  app/page.rs"),
        "{table}"
    );
    assert!(table.contains("not_found  /*  app/not_found.rs"), "{table}");
    assert!(
        table.contains("error  /rooms/*  app/rooms/error.rs"),
        "{table}"
    );
    assert!(
        table.contains("not_found  /rooms/{id}/*  app/rooms/[id]/not_found.rs"),
        "{table}"
    );
    assert!(
        table.contains("loading  /rooms/*  app/rooms/loading.rs"),
        "{table}"
    );
    let output = Command::new(env!("CARGO_BIN_EXE_coldforge"))
        .arg("routes")
        .current_dir(project.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap(), table);
}

#[test]
fn invalid_projects_and_unknown_commands_fail_without_panicking() {
    let project = tempfile::tempdir().unwrap();
    for args in [
        vec!["routes"],
        vec!["unknown"],
        vec!["routes", ".", "extra"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_coldforge"))
            .args(args)
            .current_dir(project.path())
            .output()
            .unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.starts_with("error:"), "{stderr}");
        assert!(!stderr.contains("panicked"));
    }
}
