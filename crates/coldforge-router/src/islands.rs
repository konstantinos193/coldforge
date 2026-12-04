//! The app's islands: its `islands/` crate, compiled to WebAssembly and embedded.
//!
//! [`build`] runs a nested `cargo rustc` for `wasm32-unknown-unknown` with its own target
//! directory (so it never waits on the lock of the build that runs this script), passes the
//! result through wasm-bindgen, and writes two files under a content hash:
//!
//! - `/_cf/islands.<hash>.wasm`, the islands;
//! - `/_cf/islands.<hash>.js`, wasm-bindgen's glue plus a few lines that load the wasm and start
//!   every `<cf-island>` on the page.
//!
//! Every source file the wasm was built from is reported with `cargo:rerun-if-changed`, so an
//! edit to an island (or to Coldforge's runtime) rebuilds it, and nothing else does.
//!
//! Set `COLDFORGE_SKIP_ISLANDS=1` to skip the wasm build: pages still render their islands, which
//! stay static. Useful where the wasm target is missing, as in a quick `cargo check`.

use std::path::Path;

use proc_macro2::TokenStream;
#[cfg(any(feature = "islands", test))]
use {
    quote::quote,
    sha2::{Digest, Sha256},
};

use crate::RouterError;

/// The islands of an app, ready to embed.
pub(crate) struct Bundle {
    /// The script and the wasm, as `StaticAsset`s.
    pub assets: Vec<TokenStream>,
    /// The script's URL, which pages with islands load.
    pub script: String,
}

/// Wrap wasm-bindgen's output: hash and write both files to `out_dir`, and add the code that
/// starts the islands to the glue.
#[cfg(any(feature = "islands", test))]
pub(crate) fn package(glue: &str, wasm: &[u8], out_dir: &Path) -> Result<Bundle, RouterError> {
    let wasm_hash = format!("{:x}", Sha256::digest(wasm));
    let wasm_url = format!("/_cf/islands.{}.wasm", &wasm_hash[..16]);
    let js = format!("{glue}\n{}", boot(&wasm_url, &island_names(glue)));
    let js_hash = format!("{:x}", Sha256::digest(js.as_bytes()));
    let js_url = format!("/_cf/islands.{}.js", &js_hash[..16]);

    let js_file = out_dir.join("coldforge_islands.js");
    let wasm_file = out_dir.join("coldforge_islands.wasm");
    write_if_changed(&js_file, js.as_bytes())?;
    write_if_changed(&wasm_file, wasm)?;

    let asset = |url: &str, file: &Path, digest: &str| {
        let source = file.to_string_lossy();
        let etag = format!("W/\"{digest}\"");
        quote! {
            ::coldforge::__private::StaticAsset {
                path: #url,
                bytes: include_bytes!(#source),
                etag: #etag,
                immutable: true,
            }
        }
    };
    Ok(Bundle {
        assets: vec![
            asset(&js_url, &js_file, &js_hash),
            asset(&wasm_url, &wasm_file, &wasm_hash),
        ],
        script: js_url,
    })
}

#[cfg(any(feature = "islands", test))]
fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<(), RouterError> {
    if std::fs::read(path).is_ok_and(|existing| existing == bytes) {
        return Ok(());
    }
    std::fs::write(path, bytes)
        .map_err(|e| RouterError::new(format!("cannot write {}: {e}", path.display())))
}

/// The islands the glue exports, from the `__cf_island_<Name>` functions `#[island]` generates.
#[cfg(any(feature = "islands", test))]
fn island_names(glue: &str) -> Vec<&str> {
    let mut names: Vec<&str> = glue
        .match_indices("export function __cf_island_")
        .filter_map(|(at, prefix)| {
            let rest = &glue[at + prefix.len()..];
            let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))?;
            Some(&rest[..end]).filter(|name| !name.is_empty())
        })
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// Load the wasm, then start every island on the page that is not inside another one (an
/// island inside an island is hydrated by its parent).
#[cfg(any(feature = "islands", test))]
fn boot(wasm_url: &str, names: &[&str]) -> String {
    let table: Vec<String> = names
        .iter()
        .map(|name| format!("{name}: __cf_island_{name}"))
        .collect();
    format!(
        "// Coldforge: start the islands on this page.\n\
         const __cf_islands = {{ {table} }};\n\
         __wbg_init({{ module_or_path: \"{wasm_url}\" }}).then(() => {{\n\
         \x20 for (const element of document.querySelectorAll(\"cf-island\")) {{\n\
         \x20   if (element.parentElement && element.parentElement.closest(\"cf-island\")) continue;\n\
         \x20   const start = __cf_islands[element.dataset.cf];\n\
         \x20   if (start) start(element);\n\
         \x20   else console.error(`coldforge: no island named ${{element.dataset.cf}} in ${{import.meta.url}}`);\n\
         \x20 }}\n\
         }});\n",
        table = table.join(", "),
    )
}

/// Whether the app has an `islands/` crate next to `app/`.
fn manifest(root: &Path) -> Option<std::path::PathBuf> {
    let manifest = root.join("islands").join("Cargo.toml");
    manifest.is_file().then_some(manifest)
}

fn skipped() -> bool {
    println!("cargo:rerun-if-env-changed=COLDFORGE_SKIP_ISLANDS");
    std::env::var_os("COLDFORGE_SKIP_ISLANDS").is_some_and(|value| !value.is_empty())
}

/// Without the `islands` feature: fail clearly if the app has islands to build.
#[cfg(not(feature = "islands"))]
pub(crate) fn build(root: &Path, _out_dir: &Path) -> Result<Option<Bundle>, RouterError> {
    match manifest(root) {
        Some(manifest) if !skipped() => Err(RouterError::new(format!(
            "{} exists, but coldforge was built without islands: in [build-dependencies], use \
             coldforge = {{ ..., features = [\"build-islands\"] }}",
            manifest.display()
        ))),
        _ => Ok(None),
    }
}

/// Build the app's `islands/` crate to WebAssembly, if it has one, and package it.
#[cfg(feature = "islands")]
pub(crate) fn build(root: &Path, out_dir: &Path) -> Result<Option<Bundle>, RouterError> {
    let Some(manifest) = manifest(root) else {
        return Ok(None);
    };
    println!("cargo:rerun-if-changed={}", manifest.display());
    if skipped() {
        println!("cargo:warning=COLDFORGE_SKIP_ISLANDS is set: islands render but do not hydrate");
        return Ok(None);
    }
    let release = std::env::var("PROFILE").is_ok_and(|profile| profile == "release");
    let wasm = wasm::compile(&manifest, &wasm::target_dir(out_dir), release)?;
    let (glue, bytes) = wasm::bindgen(&wasm, release)?;
    package(&glue, &bytes, out_dir).map(Some)
}

#[cfg(feature = "islands")]
mod wasm {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use crate::RouterError;

    /// The custom profile the islands build with, defined through the environment so the app's
    /// own manifest needs none. Apps can tune it with `[profile.cfislands]`.
    const PROFILE: &str = "cfislands";

    /// Where the nested build keeps its files: next to the outer build's (`target/debug`), so
    /// it survives the build script's own output directory changing.
    pub(super) fn target_dir(out_dir: &Path) -> PathBuf {
        out_dir
            .ancestors()
            .find(|dir| dir.file_name().is_some_and(|name| name == "build"))
            .and_then(Path::parent)
            .unwrap_or(out_dir)
            .join("coldforge-islands")
    }

    /// Variables cargo sets for this build script, which would leak into the nested build:
    /// flags for the host target, the outer package's features and cfgs, clippy as a wrapper.
    fn leaks_into_nested_build(name: &str) -> bool {
        const EXACT: [&str; 15] = [
            "CARGO_ENCODED_RUSTFLAGS",
            "RUSTFLAGS",
            "CARGO_BUILD_RUSTFLAGS",
            "CARGO_TARGET_DIR",
            "CARGO_BUILD_TARGET",
            "CARGO_BUILD_TARGET_DIR",
            "RUSTC_WORKSPACE_WRAPPER",
            "CARGO_PRIMARY_PACKAGE",
            "OUT_DIR",
            "TARGET",
            "HOST",
            "PROFILE",
            "OPT_LEVEL",
            "DEBUG",
            "NUM_JOBS",
        ];
        const PREFIXES: [&str; 5] = [
            "CARGO_FEATURE_",
            "CARGO_CFG_",
            "CARGO_PKG_",
            "CARGO_MANIFEST_",
            "DEP_",
        ];
        EXACT.contains(&name) || PREFIXES.iter().any(|prefix| name.starts_with(prefix))
    }

    /// Compile the crate at `manifest` to a `.wasm` and report its sources to cargo.
    pub(super) fn compile(
        manifest: &Path,
        target_dir: &Path,
        release: bool,
    ) -> Result<PathBuf, RouterError> {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
        let mut command = Command::new(cargo);
        command
            .args(["rustc", "--lib", "--crate-type", "cdylib"])
            .args(["--target", "wasm32-unknown-unknown", "--profile", PROFILE])
            .args(["--message-format", "json-render-diagnostics"])
            .arg("--manifest-path")
            .arg(manifest)
            .arg("--target-dir")
            .arg(target_dir);
        for (name, _) in std::env::vars_os() {
            if name.to_str().is_some_and(leaks_into_nested_build) {
                command.env_remove(name);
            }
        }
        let profile = format!("CARGO_PROFILE_{}_", PROFILE.to_uppercase());
        // Small over fast: islands are downloaded. A debug app still builds them optimized (an
        // unoptimized wasm is several megabytes) but without the slow whole-program pass.
        for (key, value) in [
            ("INHERITS", "release"),
            ("OPT_LEVEL", "z"),
            ("PANIC", "abort"),
            ("DEBUG", "false"),
            ("LTO", if release { "fat" } else { "off" }),
            ("CODEGEN_UNITS", if release { "1" } else { "16" }),
            ("INCREMENTAL", if release { "false" } else { "true" }),
        ] {
            command.env(format!("{profile}{key}"), value);
        }
        let output = command
            .stdin(Stdio::null())
            .stderr(Stdio::inherit())
            .output()
            .map_err(|e| RouterError::new(format!("cannot run cargo to build islands: {e}")))?;
        let wasm = String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|message| message["reason"] == "compiler-artifact")
            .flat_map(|message| {
                message["filenames"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|file| file.as_str().map(PathBuf::from))
                    .collect::<Vec<_>>()
            })
            .find(|file| file.extension().is_some_and(|ext| ext == "wasm"));
        if !output.status.success() {
            return Err(RouterError::new(format!(
                "building {} to WebAssembly failed (see above). If the target is missing, run \
                 `rustup target add wasm32-unknown-unknown`",
                manifest.display()
            )));
        }
        let wasm = wasm.ok_or_else(|| {
            RouterError::new(format!("building {} produced no .wasm", manifest.display()))
        })?;
        report_sources(&wasm.with_extension("d"));
        Ok(wasm)
    }

    /// Rebuild when any file the wasm was compiled from changes, per its dep-info file.
    /// Registry and git dependencies never change under a path, so they are left out.
    fn report_sources(dep_info: &Path) {
        let Ok(contents) = std::fs::read_to_string(dep_info) else {
            return;
        };
        let Some(first) = contents.lines().next() else {
            return;
        };
        // `<artifact>: <source> <source> ...`, with spaces in paths escaped. The artifact path
        // can contain a drive letter's colon, never one followed by a space.
        let Some((_, sources)) = first.split_once(": ") else {
            return;
        };
        for source in split_escaped(sources) {
            let normalized = source.replace('\\', "/");
            if normalized.contains("/registry/src/") || normalized.contains("/git/checkouts/") {
                continue;
            }
            println!("cargo:rerun-if-changed={source}");
        }
    }

    fn split_escaped(list: &str) -> Vec<String> {
        let mut items = Vec::new();
        let mut current = String::new();
        let mut chars = list.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' if chars.peek() == Some(&' ') => {
                    current.push(' ');
                    chars.next();
                }
                ' ' => {
                    if !current.is_empty() {
                        items.push(std::mem::take(&mut current));
                    }
                }
                c => current.push(c),
            }
        }
        if !current.is_empty() {
            items.push(current);
        }
        items
    }

    /// Run wasm-bindgen on `wasm`: the JavaScript glue (an ES module) and the final wasm.
    pub(super) fn bindgen(wasm: &Path, release: bool) -> Result<(String, Vec<u8>), RouterError> {
        let failed = |e: &dyn std::fmt::Display| {
            RouterError::new(format!("wasm-bindgen failed on {}: {e:#}", wasm.display()))
        };
        let mut bindgen = wasm_bindgen_cli_support::Bindgen::new();
        bindgen
            .input_path(wasm)
            .out_name("islands")
            .typescript(false)
            .remove_name_section(release)
            .remove_producers_section(true)
            .web(true)
            .map_err(|e| failed(&e))?;
        let mut output = bindgen.generate_output().map_err(|e| failed(&e))?;
        // Every crate gets an entry, usually with no snippets in it.
        let inline_js = output
            .snippets()
            .values()
            .any(|snippets| !snippets.is_empty());
        if inline_js || !output.local_modules().is_empty() {
            return Err(RouterError::new(
                "islands cannot use `#[wasm_bindgen(module = ...)]` or inline JavaScript yet: \
                 the islands script is a single file",
            ));
        }
        let glue = output.js().to_owned();
        let bytes = output.wasm_mut().emit_wasm();
        Ok((glue, bytes))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn dep_info_paths_unescape_spaces() {
            assert_eq!(
                split_escaped(r"C:\a\b.rs C:\my\ app\c.rs  /x/y.rs"),
                [r"C:\a\b.rs", r"C:\my app\c.rs", "/x/y.rs"]
            );
        }

        #[test]
        fn the_nested_build_gets_its_own_target_dir() {
            let out = Path::new("/repo/target/debug/build/app-0123/out");
            assert_eq!(
                target_dir(out),
                Path::new("/repo/target/debug/coldforge-islands")
            );
            assert!(leaks_into_nested_build("CARGO_FEATURE_STD"));
            assert!(leaks_into_nested_build("CARGO_ENCODED_RUSTFLAGS"));
            assert!(!leaks_into_nested_build("CARGO_HOME"));
            assert!(!leaks_into_nested_build("RUSTC"));
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests: panics are failures.

    use super::*;

    const GLUE: &str = "export function __cf_island_Counter(element) {}\n\
                        export function __cf_island_Tabs_2(element) {}\n\
                        export function other() {}\n\
                        async function __wbg_init(module_or_path) {}\n\
                        export default __wbg_init;";

    #[test]
    fn finds_the_islands_the_glue_exports() {
        assert_eq!(island_names(GLUE), ["Counter", "Tabs_2"]);
    }

    #[test]
    fn packages_both_files_under_content_hashes() {
        let out = tempfile::tempdir().unwrap();
        let bundle = package(GLUE, b"\0asm-1", out.path()).unwrap();
        assert!(bundle.script.starts_with("/_cf/islands.") && bundle.script.ends_with(".js"));
        let js = std::fs::read_to_string(out.path().join("coldforge_islands.js")).unwrap();
        assert!(js.starts_with(GLUE));
        assert!(js.contains(
            "const __cf_islands = { Counter: __cf_island_Counter, Tabs_2: __cf_island_Tabs_2 };"
        ));
        let wasm_url = js
            .split('"')
            .find(|part| part.starts_with("/_cf/islands.") && part.ends_with(".wasm"))
            .unwrap();
        assert_eq!(bundle.assets.len(), 2);
        assert!(bundle.assets[1].to_string().contains(wasm_url));

        // New wasm, new URLs for both: the script names the wasm it loads.
        let again = package(GLUE, b"\0asm-2", out.path()).unwrap();
        assert_ne!(again.script, bundle.script);
        let same = package(GLUE, b"\0asm-2", out.path()).unwrap();
        assert_eq!(same.script, again.script);
    }

    #[test]
    fn an_app_without_islands_needs_nothing() {
        let root = tempfile::tempdir().unwrap();
        assert!(build(root.path(), root.path()).unwrap().is_none());
    }
}
