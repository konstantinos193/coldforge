//! Scans the `app/` folder at build time and generates typed routes.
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
    ActionRoute, App, Boundary, BoundaryKind, Fallbacks, HandlerRoute, PageRoute, Segment,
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

/// Generate the routes for the crate being built. Call this from `build.rs`.
///
/// Reads `app/` next to `Cargo.toml` and writes `OUT_DIR/coldforge_routes.rs`. On a problem
/// (two pages on one URL, a bad folder name) it prints the error and fails the build.
///
/// When the app has an `islands/` crate next to `app/`, it is also compiled to WebAssembly and
/// embedded (with the `islands` feature; see the `islands` module), and pages that render an
/// island load it.
pub fn build() {
    println!("cargo:rerun-if-changed=app");
    println!("cargo:rerun-if-changed=public");
    println!("cargo:rerun-if-changed=styles");
    let (Some(manifest_dir), Some(out_dir)) = (
        std::env::var_os("CARGO_MANIFEST_DIR"),
        std::env::var_os("OUT_DIR"),
    ) else {
        eprintln!("error: coldforge::build() must be called from a build script");
        std::process::exit(1);
    };
    let root = PathBuf::from(manifest_dir);
    if conventions::uses_tailwind(&root.join("styles")) {
        // Tailwind scans the whole project for classes, and the CLI is found through these.
        println!("cargo:rerun-if-changed=src");
        println!("cargo:rerun-if-env-changed=COLDFORGE_TAILWIND");
        println!("cargo:rerun-if-env-changed=PATH");
        if root.join("coldforge.toml").is_file() {
            println!("cargo:rerun-if-changed=coldforge.toml");
        }
    }
    let app_dir = root.join("app");
    let out_dir = PathBuf::from(out_dir);
    let out_file = out_dir.join("coldforge_routes.rs");
    let generated = islands::build(&root, &out_dir)
        .and_then(|islands| generate_with(&app_dir, &out_file, islands));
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
    generate_with(app_dir, out_file, None)
}

fn generate_with(
    app_dir: &Path,
    out_file: &Path,
    islands: Option<islands::Bundle>,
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
    let assets = quote::quote! { &[#(#assets),*] };
    let code =
        codegen::generate(&app, assets, stylesheet.as_deref(), script.as_deref())?.to_string();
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
