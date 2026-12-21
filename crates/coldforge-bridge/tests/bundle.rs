//! Bundles real components with the esbuild and Preact that `examples/hello` installs. Run
//! `npm ci` in `examples/hello` first.

#![allow(clippy::unwrap_used, clippy::expect_used)] // Tests: panics are failures.

use std::path::{Path, PathBuf};

use coldforge_bridge::build::{INPUTS_FILE, Options, SIZES_FILE, build};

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

    // The size report: the loader, the framework and each component's module, with the chunks
    // it imports. Both Greeting exports share one module; the package is its own.
    let names: Vec<&str> = bundle.sizes.iter().map(|size| size.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "./js/Greeting.jsx, ./js/Greeting.jsx:Shout",
            "framework",
            "loader",
            "preact/hooks:useState"
        ],
        "{:#?}",
        bundle.sizes
    );
    for size in &bundle.sizes {
        assert!(size.gzip > 0 && size.gzip < size.bytes, "{size:?}");
    }
    let report = std::fs::read_to_string(out.path().join(SIZES_FILE)).unwrap();
    assert_eq!(report.lines().count(), 4, "{report}");
    assert!(
        report.starts_with("./js/Greeting.jsx, ./js/Greeting.jsx:Shout\t"),
        "{report}"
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

#[test]
fn a_component_over_the_budget_fails_the_build() {
    let root = project();
    write(root.path(), "app/page.rs", PAGE);
    write(
        root.path(),
        "js/Greeting.jsx",
        &format!(
            "const words = {:?};\n\
             export default () => <p>{{words}}</p>;\nexport const Shout = () => <b>!</b>;\n",
            (0..4000)
                .map(|i| format!("w{i}x{}", i * 7919 % 10007))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    );
    write(root.path(), "coldforge.toml", "[js]\nbudget_kb = 1\n");
    let out = tempfile::tempdir().unwrap();
    let error = build(root.path(), out.path(), &Options::default()).unwrap_err();
    let message = error.to_string();
    assert!(message.contains("over the 1 KB budget"), "{message}");
    assert!(message.contains("./js/Greeting.jsx"), "{message}");
    // The framework and the loader are not held to it.
    assert!(!message.contains("framework"), "{message}");

    write(root.path(), "coldforge.toml", "[js]\nbudget_kb = 500\n");
    build(root.path(), out.path(), &Options::default()).unwrap();
}

/// #110: a tag that names the component by its path is bundled like any other.
#[test]
fn a_qualified_tag_gives_the_same_bundle() {
    let root = project();
    write(
        root.path(),
        "js/Greeting.jsx",
        "export default () => <p>Hello</p>;\n",
    );
    let bundle = |tag: &str| {
        write(
            root.path(),
            "app/page.rs",
            &format!("fn p() -> View {{ view! {{ <{tag} src=\"./js/Greeting.jsx\" /> }} }}"),
        );
        let out = tempfile::tempdir().unwrap();
        let bundle = build(root.path(), out.path(), &Options::default())
            .unwrap()
            .unwrap_or_else(|| panic!("<{tag}> was not found"));
        bundle
            .files
            .into_iter()
            .map(|file| (file.url, file.digest))
            .collect::<Vec<_>>()
    };
    assert_eq!(bundle("JsIsland"), bundle("coldforge::JsIsland"));
}

/// #107: the CSS a component imports, also through a module it loads later, is listed for the
/// loader; components that import the same CSS share a file.
#[test]
fn imported_css_is_listed_for_the_loader() {
    let root = project();
    write(
        root.path(),
        "app/page.rs",
        r#"fn page() -> View { view! {
            <JsIsland src="./js/Plain.jsx" />
            <JsIsland src="./js/Shared.jsx" />
            <JsIsland src="./js/../js/AlsoShared.jsx" />
            <JsIsland src="./js/Special.jsx:Special" />
        } }"#,
    );
    write(root.path(), "js/shared.css", ".card { color: red }\n");
    write(root.path(), "js/special.css", ".card { color: blue }\n");
    write(root.path(), "js/later.css", ".later { color: green }\n");
    write(root.path(), "js/Plain.jsx", "export default () => <p/>;\n");
    for name in ["Shared", "AlsoShared"] {
        write(
            root.path(),
            &format!("js/{name}.jsx"),
            &format!(
                "import \"./shared.css\";\nexport default () => <p class=\"card\">{name}</p>;\n"
            ),
        );
    }
    write(
        root.path(),
        "js/Later.jsx",
        "import \"./later.css\";\nexport default () => <i class=\"later\" />;\n",
    );
    write(
        root.path(),
        "js/Special.jsx",
        "import \"./shared.css\";\nimport \"./special.css\";\n\
         export const Special = () => <p class=\"card\" onClick={() => import(\"./Later.jsx\")} />;\n",
    );
    let out = tempfile::tempdir().unwrap();
    for release in [false, true] {
        let options = Options {
            release,
            ..Options::default()
        };
        let bundle = build(root.path(), out.path(), &options).unwrap().unwrap();
        let loader = bundle
            .files
            .iter()
            .find(|file| file.url == bundle.script)
            .unwrap();
        let source = read(&loader.path);
        assert!(!source.contains("__CF_"), "{source}");
        // `{"of":{"./js/Shared.jsx":["chunk.X.css"],...},"order":[...]}`, as written.
        let start = source.find("{\"of\":").unwrap();
        let css: serde_json::Value = serde_json::Deserializer::from_str(&source[start..])
            .into_iter()
            .next()
            .unwrap()
            .unwrap();
        let of = |src: &str| -> Vec<String> {
            css["of"][src]
                .as_array()
                .into_iter()
                .flatten()
                .map(|file| file.as_str().unwrap().to_owned())
                .collect()
        };
        assert!(of("./js/Plain.jsx").is_empty());
        let shared = of("./js/Shared.jsx");
        assert_eq!(shared.len(), 1);
        assert_eq!(of("./js/../js/AlsoShared.jsx"), shared);
        let special = of("./js/Special.jsx:Special");
        assert_eq!(special.len(), 2, "{css}");
        // The shared rules alone come before the file that overrides them.
        let order: Vec<&str> = css["order"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file.as_str().unwrap())
            .collect();
        assert_eq!(order.len(), 3, "{css}");
        let place = |file: &String| order.iter().position(|other| other == file).unwrap();
        assert!(place(&shared[0]) < place(&special[0]), "{css}");

        // Every stylesheet listed is embedded, and no other: esbuild also writes one with the
        // CSS of all components.
        let mut embedded: Vec<&str> = bundle
            .files
            .iter()
            .filter_map(|file| file.url.strip_prefix("/_cf/js/"))
            .filter(|name| name.ends_with(".css"))
            .collect();
        let mut listed = order.clone();
        embedded.sort_unstable();
        listed.sort_unstable();
        assert_eq!(embedded, listed);

        // The report counts it.
        let size = |name: &str| {
            let found = bundle.sizes.iter().find(|size| size.name == name);
            found
                .unwrap_or_else(|| panic!("{name}: {:?}", bundle.sizes))
                .bytes
        };
        assert!(size("./js/Special.jsx:Special") > size("./js/Shared.jsx"));
    }

    // Editing the CSS alone changes the loader's URL, which is cached for good.
    let before = build(root.path(), out.path(), &Options::default())
        .unwrap()
        .unwrap();
    write(root.path(), "js/shared.css", ".card { color: teal }\n");
    let after = build(root.path(), out.path(), &Options::default())
        .unwrap()
        .unwrap();
    assert_ne!(before.script, after.script);
}

/// #114: what the bundle was built from is written down for `coldforge dev`. #116: the reports
/// of a bundle go when its last component does, or when bundling is skipped.
#[test]
fn reports_follow_the_bundle() {
    let root = project();
    let page = "fn p() -> View { view! { <JsIsland src=\"./widgets/Chart.jsx\" /> } }";
    write(root.path(), "app/page.rs", page);
    write(
        root.path(),
        "widgets/Chart.jsx",
        "import { axis } from \"../lib/axis.js\";\nexport default () => <p>{axis}</p>;\n",
    );
    write(root.path(), "lib/axis.js", "export const axis = \"x\";\n");
    let out = tempfile::tempdir().unwrap();
    let reports = || [SIZES_FILE, INPUTS_FILE].map(|file| out.path().join(file).exists());

    build(root.path(), out.path(), &Options::default()).unwrap();
    assert_eq!(reports(), [true, true]);
    let inputs = std::fs::read_to_string(out.path().join(INPUTS_FILE)).unwrap();
    let mut inputs: Vec<String> = serde_json::from_str(&inputs).unwrap();
    inputs.sort();
    assert_eq!(inputs, ["lib/axis.js", "widgets/Chart.jsx"]);

    // The last component is removed, with the same output folder.
    write(
        root.path(),
        "app/page.rs",
        "fn p() -> View { view! { <p/> } }",
    );
    assert_eq!(
        build(root.path(), out.path(), &Options::default()).unwrap(),
        None
    );
    assert_eq!(reports(), [false, false]);

    write(root.path(), "app/page.rs", page);
    build(root.path(), out.path(), &Options::default()).unwrap();
    assert_eq!(reports(), [true, true]);
    let skip = Options {
        skip: true,
        ..Options::default()
    };
    assert_eq!(build(root.path(), out.path(), &skip).unwrap(), None);
    assert_eq!(reports(), [false, false]);
}
