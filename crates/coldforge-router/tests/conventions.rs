#![allow(missing_docs, clippy::unwrap_used)]

use std::path::Path;

fn write(root: &Path, name: &str, source: &str) {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, source).unwrap();
}

#[test]
fn discovers_metadata_middleware_and_component_namespaces() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "page.rs",
        "#[page] fn page() {} pub async fn metadata(State(s): State<AppState>) -> Metadata { todo!() }",
    );
    write(
        dir.path(),
        "middleware.rs",
        "pub async fn middleware(request: Request, next: Next) -> Response { todo!() }",
    );
    write(dir.path(), "_components/badge.rs", "pub fn badge() {}");
    write(
        dir.path(),
        "rooms/[id]/_components/card.rs",
        "pub fn card() {}",
    );
    let app = coldforge_router::scan(dir.path()).unwrap();
    assert!(app.middleware.is_some());
    assert_eq!(app.metadata.len(), 1);
    let (_, is_async, count) = app.metadata[0];
    assert!(is_async);
    assert_eq!(count, 1);
    assert_eq!(
        app.components
            .iter()
            .map(|file| file.namespace.clone())
            .collect::<Vec<_>>(),
        [vec!["badge"], vec!["rooms", "id", "card"]]
    );
    assert_eq!(app.pages.len(), 1);
    let output = dir.path().join("generated.rs");
    coldforge_router::generate(dir.path(), &output).unwrap();
    let source = std::fs::read_to_string(output).unwrap();
    assert!(source.contains("pub mod _components"));
    assert!(source.contains("from_fn_with_state"));
    assert!(source.contains("extract_metadata"));
}

#[test]
fn rejects_private_metadata_and_misplaced_or_private_middleware() {
    for (file, source, expected) in [
        (
            "page.rs",
            "#[page] fn page() {} fn metadata() -> Metadata { todo!() }",
            "metadata must be",
        ),
        ("middleware.rs", "fn middleware() {}", "must be `pub`"),
        (
            "rooms/middleware.rs",
            "pub fn middleware() {}",
            "belongs at app/middleware.rs",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), file, source);
        let error = coldforge_router::scan(dir.path()).unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
        assert!(error.contains(file), "{error}");
    }
}

#[test]
fn rejects_component_namespace_collisions() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "page.rs", "#[page] fn page() {}");
    write(dir.path(), "_components/card.rs", "pub fn card() {}");
    write(dir.path(), "_components/card/mod.rs", "pub fn card() {}");
    let error = coldforge_router::generate(dir.path(), &dir.path().join("generated.rs"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("component module collision"), "{error}");
    assert!(
        error.contains("card.rs") && error.contains("mod.rs"),
        "{error}"
    );
}

#[test]
fn embeds_public_files_and_changes_the_etag_when_contents_change() {
    let project = tempfile::tempdir().unwrap();
    write(project.path(), "app/page.rs", "#[page] fn page() {}");
    write(project.path(), "public/a.txt", "first");
    write(project.path(), "public/.secret", "must not be embedded");
    let output = project.path().join("generated.rs");
    coldforge_router::generate(&project.path().join("app"), &output).unwrap();
    let first = std::fs::read_to_string(&output).unwrap();
    assert!(first.contains("include_bytes !"));
    assert!(first.contains("/a.txt"));
    assert!(!first.contains(".secret"));
    write(project.path(), "public/a.txt", "second");
    coldforge_router::generate(&project.path().join("app"), &output).unwrap();
    assert_ne!(first, std::fs::read_to_string(output).unwrap());
}

#[test]
fn secrets_and_backups_in_public_fail_the_build() {
    // The paths scanners ask for most, from 14 days of production proxy logs.
    for file in [
        ".env",
        ".env.production",
        "config/production.env",
        ".git/config",
        "backup.sql",
        "db.sqlite3",
        "wp-config.php.bak",
        "index.html~",
        "certs/server.key",
        "keys/tls.pem",
        "id_rsa",
        ".aws/credentials",
        "credentials.json",
        ".npmrc",
        ".htpasswd",
    ] {
        let project = tempfile::tempdir().unwrap();
        write(project.path(), "app/page.rs", "#[page] fn page() {}");
        write(project.path(), &format!("public/{file}"), "secret");
        let error = coldforge_router::generate(
            &project.path().join("app"),
            &project.path().join("generated.rs"),
        )
        .map(|()| String::new())
        .unwrap_or_else(|error| error.to_string());
        assert!(
            error.contains("served to anyone") && error.contains("Move it out of public/"),
            "public/{file} was accepted: {error:?}"
        );
    }
}

#[test]
fn ordinary_public_files_and_well_known_are_served() {
    let project = tempfile::tempdir().unwrap();
    write(project.path(), "app/page.rs", "#[page] fn page() {}");
    for file in [
        "robots.txt",
        "id_rsa.pub",
        "img/logo.svg",
        "keys.html",
        ".well-known/security.txt",
    ] {
        write(project.path(), &format!("public/{file}"), "ok");
    }
    write(project.path(), "public/.DS_Store", "skipped");
    write(project.path(), "public/img/.well-known/x.txt", "skipped");
    let output = project.path().join("generated.rs");
    coldforge_router::generate(&project.path().join("app"), &output).unwrap();
    let code = std::fs::read_to_string(output).unwrap();
    assert!(code.contains("\"/.well-known/security.txt\""), "{code}");
    assert!(code.contains("\"/id_rsa.pub\""));
    assert!(!code.contains(".DS_Store"));
    // Only the root `.well-known/` is special.
    assert!(!code.contains("/img/.well-known/"));
}

#[test]
fn generated_required_catch_all_documents_the_nonempty_contract() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "docs/[...slug]/page.rs", "#[page] fn page() {}");
    let output = dir.path().join("generated.rs");
    coldforge_router::generate(dir.path(), &output).unwrap();
    let code = std::fs::read_to_string(output).unwrap();
    assert!(code.contains("Supply at least one non-empty segment"));
    assert!(code.contains("does not match this required catch-all"));
}

#[cfg(unix)]
#[test]
fn public_symlinks_cannot_embed_files_outside_the_public_tree() {
    let project = tempfile::tempdir().unwrap();
    write(project.path(), "app/page.rs", "#[page] fn page() {}");
    write(project.path(), "secret.txt", "secret");
    std::fs::create_dir(project.path().join("public")).unwrap();
    std::os::unix::fs::symlink(
        project.path().join("secret.txt"),
        project.path().join("public/link.txt"),
    )
    .unwrap();
    let error = coldforge_router::generate(
        &project.path().join("app"),
        &project.path().join("generated.rs"),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("symlinks are not allowed in public/"));
}
