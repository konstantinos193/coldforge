//! Scans the `app/` folder at build time and generates typed routes.
//!
//! Internal to Coldforge: apps depend on the `coldforge` crate, and only that crate's API is
//! covered by its stability promise.
//!
//! Call [`build`] from `build.rs` (through `coldforge::build()`). It writes
//! `OUT_DIR/coldforge_routes.rs`, which `coldforge::app!()` includes. The generated file holds:
//!
//! - one `mod` per `page.rs`, `layout.rs` and `route.rs`, pulled in with `#[path]`;
//! - `enum Route`, one variant per page with a field per URL parameter, `Display` giving the URL;
//! - `fn router()`, the Axum router with every page, handler and action mounted;
//! - `mod actions`, re-exporting every `#[action]` by name, when there are any.
//!
//! Files: `page.rs`, `layout.rs`, `route.rs` for plain handlers, `actions.rs` for actions
//! (which may also live in the other three), and `not_found.rs` and `error.rs`, pages shown in
//! place of a failed one from their folder down.
//!
//! Folder conventions:
//!
//! | Folder | URL |
//! |---|---|
//! | `rooms` | `/rooms` |
//! | `[id]` | one parameter, `/{id}` |
//! | `[...slug]` | one or more segments, `/{*slug}` |
//! | `[[...slug]]` | zero or more segments |
//! | `(group)` | nothing: groups pages under a shared layout |
//! | `_private` | ignored, never a route |

use std::fmt;
use std::path::{Path, PathBuf};

mod codegen;
mod conventions;
mod islands;
mod scan;

pub use conventions::ComponentFile;

pub use scan::{
    ActionRoute, App, Boundary, BoundaryKind, Fallbacks, HandlerRoute, Loading, PageRoute, Segment,
};

/// A problem with the `app/` folder, naming the files involved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouterError {
    message: String,
}

impl RouterError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The error message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for RouterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RouterError {}

/// The size report of the npm components, written to the app's `OUT_DIR` by the build script
/// (`name<TAB>bytes<TAB>gzip` per line), which `coldforge build` prints.
pub const JS_SIZES_FILE: &str = coldforge_bridge::build::SIZES_FILE;

/// The app's own files the npm components were bundled from, written to the app's `OUT_DIR` by
/// the build script (a JSON array of paths relative to the app), which `coldforge dev` watches.
pub const JS_INPUTS_FILE: &str = coldforge_bridge::build::INPUTS_FILE;

/// The package manifest and the lockfiles that rebuild the npm components when they change.
pub const JS_PACKAGE_FILES: [&str; 7] = coldforge_bridge::build::PACKAGE_FILES;

/// The files the `<JsIsland>`s of the app at `root` name, relative to it, from reading its
/// source: what is known of the components before (or without) a build that works.
#[must_use]
pub fn js_components(root: &Path) -> Vec<PathBuf> {
    coldforge_bridge::build::find(root)
        .unwrap_or_default()
        .into_iter()
        .filter(|found| found.spec.is_file())
        .map(|found| PathBuf::from(found.spec.module))
        .collect()
}

/// Whether the app at `root` has a Tailwind stylesheet, whose classes come from scanning the
/// app's source during a build.
#[must_use]
pub fn uses_tailwind(root: &Path) -> bool {
    conventions::uses_tailwind(&root.join("styles"))
}

/// The variable `coldforge dev`, `build` and `start` set to [`layout`] when they run cargo.
///
/// Cargo treats a watched path that does not exist as changed on every build, so the build
/// script only watches the optional folders and files that exist. This variable is how it
/// learns that one was created: its value changes, and cargo runs the build script again.
pub const LAYOUT_ENV: &str = "COLDFORGE_LAYOUT";

/// Optional inputs of the build, relative to the project: when one appears or goes, the build
/// script must run again.
const OPTIONAL_INPUTS: [&str; 5] = [
    "public",
    "styles",
    "islands/Cargo.toml",
    "migrations",
    "coldforge.toml",
];

/// Which of the build's optional inputs exist in the project at `root`, such as
/// `public,styles,coldforge.toml`. The value for [`LAYOUT_ENV`].
#[must_use]
pub fn layout(root: &Path) -> String {
    OPTIONAL_INPUTS
        .iter()
        .chain(&JS_PACKAGE_FILES)
        .filter(|input| root.join(input).exists())
        .copied()
        .collect::<Vec<_>>()
        .join(",")
}

/// The `cargo:` lines that declare the build script's inputs for the project at `root`.
///
/// A folder or file that does not exist is not watched: cargo would rerun the build script on
/// every build. Its creation is seen through [`LAYOUT_ENV`] instead.
fn inputs(root: &Path, tailwind: bool) -> Vec<String> {
    let mut lines = vec![
        "cargo:rerun-if-changed=app".to_owned(),
        format!("cargo:rerun-if-env-changed={LAYOUT_ENV}"),
        "cargo:rerun-if-env-changed=COLDFORGE_SKIP_JS".to_owned(),
        "cargo:rerun-if-env-changed=COLDFORGE_ESBUILD".to_owned(),
    ];
    let mut watch = |path: &str| {
        if root.join(path).exists() {
            lines.push(format!("cargo:rerun-if-changed={path}"));
        }
    };
    watch("public");
    watch("styles");
    // An app with npm components may render them from `src/` too, and its lockfile says when
    // the packages changed.
    if root.join("package.json").exists() {
        watch("src");
        watch("package.json");
        watch("coldforge.toml");
    }
    if tailwind {
        // Tailwind scans the whole project for classes, and the CLI is found through these.
        watch("src");
        watch("coldforge.toml");
        lines.push("cargo:rerun-if-env-changed=COLDFORGE_TAILWIND".to_owned());
        lines.push("cargo:rerun-if-env-changed=PATH".to_owned());
    }
    lines
}

/// Generate the routes for the crate being built. Call this from `build.rs`.
///
/// Reads `app/` next to `Cargo.toml` and writes `OUT_DIR/coldforge_routes.rs`. On a problem
/// (two pages on one URL, a bad folder name) it prints the error and fails the build.
///
/// When the app has an `islands/` crate next to `app/`, it is also compiled to WebAssembly and
/// embedded (with the `islands` feature; see the `islands` module), and pages that render an
/// island load it.
///
/// `public/`, `styles/` and `coldforge.toml` are watched when they exist. Creating one for the
/// first time is seen by `coldforge dev`, `build` and `start` (see [`LAYOUT_ENV`]); under plain
/// `cargo build`, save any file in `app/` once afterwards.
pub fn build() {
    let (Some(manifest_dir), Some(out_dir)) = (
        std::env::var_os("CARGO_MANIFEST_DIR"),
        std::env::var_os("OUT_DIR"),
    ) else {
        eprintln!("error: coldforge::build() must be called from a build script");
        std::process::exit(1);
    };
    let root = PathBuf::from(manifest_dir);
    for line in inputs(&root, conventions::uses_tailwind(&root.join("styles"))) {
        println!("{line}");
    }
    let app_dir = root.join("app");
    let out_dir = PathBuf::from(out_dir);
    let out_file = out_dir.join("coldforge_routes.rs");
    let generated = islands::build(&root, &out_dir).and_then(|islands| {
        let js = js_islands(&root, &out_dir)?;
        generate_with(&app_dir, &out_file, islands, js)
    });
    if let Err(error) = generated {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

/// Scan `app_dir` and write the generated routes to `out_file`. Islands are not built: that
/// is [`build`]'s job.
///
/// The file is only rewritten when its content changes, so an unchanged `app/` does not trigger
/// a recompile.
///
/// # Errors
///
/// Fails on an invalid `app/` folder (see [`scan`]) or if `out_file` cannot be written.
pub fn generate(app_dir: &Path, out_file: &Path) -> Result<(), RouterError> {
    generate_with(app_dir, out_file, None, None)
}

/// Bundle the app's `<JsIsland>` components with esbuild, and tell cargo what they were built
/// from. `None` when the app has none (or `COLDFORGE_SKIP_JS` is set).
fn js_islands(
    root: &Path,
    out_dir: &Path,
) -> Result<Option<coldforge_bridge::build::Bundle>, RouterError> {
    let options = coldforge_bridge::build::Options::from_env();
    let bundle = coldforge_bridge::build::build(root, out_dir, &options)
        .map_err(|error| RouterError::new(error.to_string()))?;
    match &bundle {
        Some(bundle) => {
            for input in &bundle.inputs {
                println!("cargo:rerun-if-changed={}", input.display());
            }
        }
        None if options.skip => println!(
            "cargo:warning=COLDFORGE_SKIP_JS is set: <JsIsland> components are not bundled, \
             and pages show their fallbacks"
        ),
        None => {}
    }
    Ok(bundle)
}

fn generate_with(
    app_dir: &Path,
    out_file: &Path,
    islands: Option<islands::Bundle>,
    js: Option<coldforge_bridge::build::Bundle>,
) -> Result<(), RouterError> {
    let app = scan(app_dir)?;
    let root = app_dir.parent().unwrap_or(app_dir);
    let mut assets = conventions::assets(&root.join("public"))?;
    let out_dir = out_file.parent().unwrap_or(Path::new("."));
    let stylesheet = match conventions::stylesheet(
        &root.join("styles"),
        out_dir,
        &conventions::Tools::from_env(),
    )? {
        Some((asset, url)) => {
            assets.push(asset);
            Some(url)
        }
        None => None,
    };
    let script = match islands {
        Some(bundle) => {
            assets.extend(bundle.assets);
            Some(bundle.script)
        }
        None => None,
    };
    let js_script = js.map(|bundle| {
        assets.extend(
            bundle
                .files
                .iter()
                .map(|file| islands::asset(&file.url, &file.path, &file.digest)),
        );
        bundle.script
    });
    let assets = quote::quote! { &[#(#assets),*] };
    let code = codegen::generate(
        &app,
        assets,
        stylesheet.as_deref(),
        script.as_deref(),
        js_script.as_deref(),
    )?
    .to_string();
    let header = "// @generated by coldforge-router from app/. Do not edit.\n";
    let contents = format!("{header}{code}\n");
    if std::fs::read_to_string(out_file).is_ok_and(|existing| existing == contents) {
        return Ok(());
    }
    std::fs::write(out_file, contents)
        .map_err(|error| RouterError::new(format!("cannot write {}: {error}", out_file.display())))
}

/// Scan `app_dir` into its routes without generating code.
///
/// # Errors
///
/// Fails when the folder is missing or unreadable, a folder name is not a valid URL segment or
/// parameter, two pages resolve to one URL, a folder has both `page.rs` and `route.rs`, a page,
/// layout, handler or actions file is missing the function it must define, or two actions share
/// a name.
pub fn scan(app_dir: &Path) -> Result<App, RouterError> {
    scan::scan(app_dir)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests: panics are failures.

    use super::*;

    #[test]
    fn missing_optional_folders_are_not_watched() {
        // Cargo reruns the build script on every build for a watched path that is missing.
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join("app")).unwrap();
        let lines = inputs(project.path(), false);
        assert_eq!(
            lines,
            [
                "cargo:rerun-if-changed=app",
                "cargo:rerun-if-env-changed=COLDFORGE_LAYOUT",
                "cargo:rerun-if-env-changed=COLDFORGE_SKIP_JS",
                "cargo:rerun-if-env-changed=COLDFORGE_ESBUILD",
            ]
        );
        assert_eq!(layout(project.path()), "");

        std::fs::create_dir(project.path().join("public")).unwrap();
        assert!(
            inputs(project.path(), false).contains(&"cargo:rerun-if-changed=public".to_owned())
        );
        assert_eq!(layout(project.path()), "public");
    }

    #[test]
    fn a_package_json_watches_src_and_itself() {
        // npm components can be rendered from `src/` too, and an `npm install` changes the
        // manifest: both must rebuild the bundle.
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(project.path().join("src")).unwrap();
        let before = layout(project.path());
        assert!(!inputs(project.path(), false).contains(&"cargo:rerun-if-changed=src".to_owned()));

        std::fs::write(project.path().join("package.json"), "{}").unwrap();
        assert_ne!(layout(project.path()), before);
        let watched = inputs(project.path(), false);
        assert!(
            watched.contains(&"cargo:rerun-if-changed=src".to_owned()),
            "{watched:?}"
        );
        assert!(watched.contains(&"cargo:rerun-if-changed=package.json".to_owned()));

        // Moving to another package manager only adds its lockfile.
        let before = layout(project.path());
        std::fs::write(project.path().join("yarn.lock"), "").unwrap();
        assert_ne!(layout(project.path()), before);
    }

    #[test]
    fn components_named_by_a_path_are_known_without_a_build() {
        let project = tempfile::tempdir().unwrap();
        assert!(js_components(project.path()).is_empty());
        std::fs::create_dir(project.path().join("app")).unwrap();
        std::fs::write(
            project.path().join("app/page.rs"),
            "fn p() -> View { view! { <JsIsland src=\"./widgets/Chart.jsx:Bar\" />\n\
             <JsIsland src=\"recharts:LineChart\" /><JsIsland src=\"../shared/Map.tsx\" /> } }",
        )
        .unwrap();
        assert_eq!(
            js_components(project.path()),
            [
                PathBuf::from("./widgets/Chart.jsx"),
                PathBuf::from("../shared/Map.tsx")
            ]
        );
    }

    #[test]
    fn creating_coldforge_toml_changes_the_layout() {
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(project.path().join("styles")).unwrap();
        let before = layout(project.path());
        let watched = inputs(project.path(), true);
        assert!(!watched.iter().any(|line| line.contains("coldforge.toml")));
        assert!(watched.contains(&"cargo:rerun-if-env-changed=PATH".to_owned()));

        std::fs::write(project.path().join("coldforge.toml"), "[styles]\n").unwrap();
        assert_ne!(layout(project.path()), before);
        assert_eq!(layout(project.path()), "styles,coldforge.toml");
        assert!(
            inputs(project.path(), true)
                .contains(&"cargo:rerun-if-changed=coldforge.toml".to_owned())
        );
        // Removing it again is a change too.
        std::fs::remove_file(project.path().join("coldforge.toml")).unwrap();
        assert_eq!(layout(project.path()), before);
    }
}
