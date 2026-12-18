//! Bundles real components with the esbuild and Preact that `examples/hello` installs. Run
//! `npm ci` in `examples/hello` first.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Tests: panics are failures.

use std::path::{Path, PathBuf};

use coldforge_bridge::build::{Options, build};

/// A project folder inside `examples/hello`, so esbuild and packages resolve from its
/// `node_modules`.
fn project() -> tempfile::TempDir {
    let hello = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/hello");
    assert!(
        hello.join("node_modules/preact").is_dir() && hello.join("node_modules/esbuild").is_dir(),
        "run `npm ci` in examples/hello: these tests bundle with its esbuild and Preact"
    );
    tempfile::Builder::new()
        .prefix(".bridge-test-")
        .tempdir_in(hello)
        .unwrap()
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read(path: &PathBuf) -> String {
    std::fs::read_to_string(path).unwrap()
}

const PAGE: &str = r#"
fn page() -> View {
    view! {
        <JsIsland src="./js/Greeting.jsx" props={greeting} />
        <JsIsland src="./js/Greeting.jsx:Shout" load="visible" />
        <JsIsland src="preact/hooks:useState" />
    }
}
"#;

#[test]
fn bundles_each_component_into_its_own_chunk_with_a_hashed_loader() {
    let root = project();
    write(root.path(), "app/page.rs", PAGE);
    write(
        root.path(),
        "js/Greeting.jsx",
        "import { useState } from \"react\";\n\
         export default function Greeting({ name }) { const [n] = useState(1); return <p>Hello {name} {n}</p>; }\n\
         export const Shout = ({ name }) => <b>{name.toUpperCase()}</b>;\n",
    );
    let out = tempfile::tempdir().unwrap();
    let bundle = build(root.path(), out.path(), &Options::default())
        .unwrap()
        .unwrap();

    assert!(
        bundle.script.starts_with("/_cf/js/islands."),
        "{}",
        bundle.script
    );
    assert!(
        bundle
            .files
            .iter()
            .all(|f| f.url.starts_with("/_cf/js/") && f.url.ends_with(".js"))
    );
    let loader = bundle
        .files
        .iter()
        .find(|f| f.url == bundle.script)
        .unwrap();
    let loader_js = read(&loader.path);
    // The loader names every src and imports the chunks lazily, by relative URL.
    for src in [
        "./js/Greeting.jsx",
        "./js/Greeting.jsx:Shout",
        "preact/hooks:useState",
    ] {
        assert!(
            loader_js.contains(&format!("\"{src}\"")),
            "{src} in {loader_js}"
        );
    }
    assert!(loader_js.contains("import(\"./chunk."), "{loader_js}");
    assert!(loader_js.contains("cf-js-island"));
    // Preact is not in the loader: it comes with the first component.
    assert!(!loader_js.contains("__H"), "{loader_js}");

    // `react` was aliased to Preact: React itself is not in the bundle.
    let all: String = bundle.files.iter().map(|f| read(&f.path)).collect();
    assert!(!all.contains("react.development"), "React was bundled");
    assert!(all.contains("Hello"));

    // Inputs: the app's own file and the package manifest, not node_modules.
    assert!(bundle.inputs.contains(&root.path().join("js/Greeting.jsx")));
    assert!(
        bundle
            .inputs
            .iter()
            .all(|p| !p.to_string_lossy().contains("node_modules"))
    );

    // Building again with nothing changed gives the same files, untouched.
    let modified = std::fs::metadata(&loader.path).unwrap().modified().unwrap();
    let again = build(root.path(), out.path(), &Options::default())
        .unwrap()
        .unwrap();
    assert_eq!(again, bundle);
    assert_eq!(
        std::fs::metadata(&loader.path).unwrap().modified().unwrap(),
        modified
    );

    // An edit changes the loader's URL (the chunk's hash moves) and drops the old files.
    write(
        root.path(),
        "js/Greeting.jsx",
        "export default ({ name }) => <p>Hi {name}</p>;\nexport const Shout = () => <b>!</b>;\n",
    );
    let edited = build(root.path(), out.path(), &Options::default())
        .unwrap()
        .unwrap();
    assert_ne!(edited.script, bundle.script);
    assert!(!loader.path.exists(), "the old loader was left behind");
}

#[test]
fn release_builds_are_minified() {
    let root = project();
    write(root.path(), "app/page.rs", PAGE);
    write(
        root.path(),
        "js/Greeting.jsx",
        "export default function Greeting({ name }) { return <p>Hello {name}</p>; }\n\
         export const Shout = () => <b>!</b>;\n",
    );
    let out = tempfile::tempdir().unwrap();
    let debug = build(root.path(), out.path(), &Options::default())
        .unwrap()
        .unwrap();
    let debug_size: usize = debug.files.iter().map(|f| read(&f.path).len()).sum();
    let release = Options {
        release: true,
        ..Options::default()
    };
    let release = build(root.path(), out.path(), &release).unwrap().unwrap();
    let release_size: usize = release.files.iter().map(|f| read(&f.path).len()).sum();
    assert!(release_size < debug_size, "{release_size} >= {debug_size}");
}

#[test]
fn a_missing_package_or_file_fails_with_esbuilds_message() {
    let root = project();
    write(
        root.path(),
        "app/page.rs",
        "fn p() -> View { view! { <JsIsland src=\"no-such-package-cf:Thing\" /> } }",
    );
    let out = tempfile::tempdir().unwrap();
    let error = build(root.path(), out.path(), &Options::default())
        .unwrap_err()
        .to_string();
    assert!(error.contains("npm ci"), "{error}");
    assert!(error.contains("no-such-package-cf"), "{error}");

    write(
        root.path(),
        "app/page.rs",
        "fn p() -> View { view! { <JsIsland src=\"./js/Missing.jsx\" /> } }",
    );
    let error = build(root.path(), out.path(), &Options::default())
        .unwrap_err()
        .to_string();
    assert!(error.contains("Missing.jsx"), "{error}");
}
