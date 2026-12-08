//! What crates.io shows for each published crate: a homepage that leads to the website and a
//! documentation link. Without them the crate page offers only the repository.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use std::fs;
use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The manifests under `crates/` that publish to crates.io (those that do not inherit the
/// workspace's `publish = false`).
fn published_manifests() -> Vec<(String, String)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(workspace_root().join("crates")).expect("read crates/") {
        let manifest = entry.expect("dir entry").path().join("Cargo.toml");
        let Ok(text) = fs::read_to_string(&manifest) else {
            continue;
        };
        if text
            .lines()
            .any(|line| line.trim() == "publish.workspace = true")
        {
            continue;
        }
        let name = manifest
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        found.push((name, text));
    }
    found.sort();
    found
}

#[test]
fn the_workspace_homepage_is_the_website() {
    let root = fs::read_to_string(workspace_root().join("Cargo.toml")).expect("read Cargo.toml");
    assert!(
        root.lines()
            .any(|line| line.trim() == r#"homepage = "https://coldforge.app""#),
        "[workspace.package] should set homepage = \"https://coldforge.app\""
    );
}

#[test]
fn every_published_crate_has_a_homepage_and_documentation() {
    let manifests = published_manifests();
    assert!(
        manifests.len() >= 7,
        "expected the seven published crates, found {:?}",
        manifests.iter().map(|(name, _)| name).collect::<Vec<_>>()
    );
    for (name, text) in manifests {
        assert!(
            text.lines()
                .any(|line| line.trim() == "homepage.workspace = true"),
            "{name}: add `homepage.workspace = true`"
        );
        assert!(
            text.lines()
                .any(|line| line.trim().starts_with(r#"documentation = "https://"#)),
            "{name}: add a `documentation = \"https://...\"` link"
        );
    }
}
