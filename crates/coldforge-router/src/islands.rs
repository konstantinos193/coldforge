//! The app's islands: its `islands/` crate, compiled to WebAssembly and embedded.
//!
//! [`build`] runs a nested `cargo rustc` for `wasm32-unknown-unknown` with its own target
//! directory (so it never waits on the lock of the build that runs this script), passes the
//! result through wasm-bindgen, and writes its files under content hashes:
//!
//! - `/_cf/islands.<hash>.wasm`, the islands;
//! - `/_cf/islands.<hash>.js`, wasm-bindgen's glue plus a few lines that load the wasm and start
//!   every `<cf-island>` on the page;
//! - `/_cf/islands/snippets/<hash>.js`, one per JavaScript module the islands import with
//!   `#[wasm_bindgen(inline_js = ...)]` or `#[wasm_bindgen(module = "/js/x.js")]`. The glue's
//!   import specifiers are rewritten to these absolute URLs, so the browser loads them as the
//!   ES modules they are. A module cannot import other relative files (there is no bundler).
//!
//! Every source file the wasm was built from is reported with `cargo:rerun-if-changed`, so an
//! edit to an island (or to Coldforge's runtime) rebuilds it, and nothing else does.
//!
//! Set `COLDFORGE_SKIP_ISLANDS=1` to skip the wasm build: pages still render their islands, which
//! stay static. Useful where the wasm target is missing, as in a quick `cargo check`.

use std::path::Path;

use proc_macro2::TokenStream;
#[cfg(any(feature = "islands", test))]
use {crate::conventions::sha256_hex, quote::quote};

use crate::RouterError;

/// The islands of an app, ready to embed.
pub(crate) struct Bundle {
    /// The script and the wasm, as `StaticAsset`s.
    pub assets: Vec<TokenStream>,
    /// The script's URL, which pages with islands load.
    pub script: String,
}

/// A JavaScript module the glue imports: an inline snippet or a `module = "..."` file.
#[cfg(any(feature = "islands", test))]
pub(crate) struct Module {
    /// The specifier the glue imports it by, like `./snippets/<crate>-<hash>/inline0.js`.
    pub specifier: String,
    /// Its source.
    pub source: String,
}

/// Wrap wasm-bindgen's output: hash and write the files to `out_dir`, point the glue's imports
/// at the JavaScript modules' own URLs, and add the code that starts the islands.
#[cfg(any(feature = "islands", test))]
pub(crate) fn package(
    glue: &str,
    modules: &[Module],
    wasm: &[u8],
    out_dir: &Path,
) -> Result<Bundle, RouterError> {
    let wasm_hash = sha256_hex(wasm);
    let wasm_url = format!("/_cf/islands.{}.wasm", &wasm_hash[..16]);
    let (glue, module_assets) = embed_modules(glue, modules, out_dir)?;
    let glue = glue.as_str();
    let js = format!("{glue}\n{}", boot(&wasm_url, &island_names(glue)));
    let js_hash = sha256_hex(js.as_bytes());
    let js_url = format!("/_cf/islands.{}.js", &js_hash[..16]);

    let js_file = out_dir.join("coldforge_islands.js");
    let wasm_file = out_dir.join("coldforge_islands.wasm");
    write_if_changed(&js_file, js.as_bytes())?;
    write_if_changed(&wasm_file, wasm)?;

    let mut assets = vec![
        asset(&js_url, &js_file, &js_hash),
        asset(&wasm_url, &wasm_file, &wasm_hash),
    ];
    assets.extend(
        module_assets
            .iter()
            .map(|module| asset(&module.url, &module.file, &module.digest)),
    );
    Ok(Bundle {
        assets,
        script: js_url,
    })
}

/// An embedded, content-hashed file.
#[cfg(any(feature = "islands", test))]
fn asset(url: &str, file: &Path, digest: &str) -> TokenStream {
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
}

/// A JavaScript module written to disk: where it is served, its file and its digest.
#[cfg(any(feature = "islands", test))]
struct EmbeddedModule {
    url: String,
    file: std::path::PathBuf,
    digest: String,
}

/// Write each JavaScript module to `out_dir` and replace its import specifier in the glue with
/// its content-hashed URL. Returns the new glue and each module's URL, file and digest.
#[cfg(any(feature = "islands", test))]
fn embed_modules(
    glue: &str,
    modules: &[Module],
    out_dir: &Path,
) -> Result<(String, Vec<EmbeddedModule>), RouterError> {
    let mut glue = glue.to_owned();
    let mut files: Vec<EmbeddedModule> = Vec::new();
    for module in modules {
        if let Some(import) = relative_import(&module.source) {
            return Err(RouterError::new(format!(
                "the JavaScript module `{}` imports `{import}`: islands load each module as one \
                 file, so a module cannot import another relative file. Inline what it needs, or \
                 import an absolute URL",
                module.specifier
            )));
        }
        let digest = sha256_hex(module.source.as_bytes());
        let url = format!("/_cf/islands/snippets/{}.js", &digest[..16]);
        let file = out_dir.join(format!("coldforge_snippet_{}.js", &digest[..16]));
        write_if_changed(&file, module.source.as_bytes())?;
        // The specifier is a string literal, in either quote style, wherever the glue uses it.
        let mut found = false;
        for quote in ['\'', '"'] {
            let literal = format!("{quote}{}{quote}", module.specifier);
            found |= glue.contains(&literal);
            glue = glue.replace(&literal, &format!("{quote}{url}{quote}"));
        }
        if !found {
            return Err(RouterError::new(format!(
                "the glue does not import the JavaScript module `{}`",
                module.specifier
            )));
        }
        if !files.iter().any(|known| known.url == url) {
            files.push(EmbeddedModule { url, file, digest });
        }
    }
    if glue.contains("./snippets/") {
        return Err(RouterError::new(
            "the glue still imports a `./snippets/` module that was not embedded",
        ));
    }
    Ok((glue, files))
}

/// The first relative specifier (`./x`, `../x`) a module imports or re-exports, if any. A rough
/// scan for `from "."`, `import "."` and `import(".")`, which can also match inside a string
/// or comment; refusing then is the safe side.
#[cfg(any(feature = "islands", test))]
fn relative_import(source: &str) -> Option<String> {
    for keyword in ["from", "import"] {
        for (at, _) in source.match_indices(keyword) {
            let before = source[..at].chars().next_back();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$' || c == '.') {
                continue;
            }
            let rest = source[at + keyword.len()..].trim_start();
            let rest = rest.strip_prefix('(').map_or(rest, str::trim_start);
            let Some(quote) = rest
                .chars()
                .next()
                .filter(|c| matches!(c, '\'' | '"' | '`'))
            else {
                continue;
            };
            let literal = &rest[1..];
            if literal.starts_with("./") || literal.starts_with("../") {
                let end = literal.find(quote).unwrap_or(literal.len());
                return Some(literal[..end].to_owned());
            }
        }
    }
    None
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

/// Start every island on the page that is not inside another one (an island inside an island is
/// hydrated by its parent), each when its `data-load` says, fetching the wasm when the first
/// one is due. The script is `boot.js`, with the island table and the wasm URL filled in.
#[cfg(any(feature = "islands", test))]
fn boot(wasm_url: &str, names: &[&str]) -> String {
    let table: Vec<String> = names
        .iter()
        .map(|name| format!("{name}: __cf_island_{name}"))
        .collect();
    include_str!("boot.js")
        .replace("__CF_ISLANDS__", &table.join(", "))
        .replace("__CF_WASM_URL__", wasm_url)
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
    let target_dir = wasm::target_dir(out_dir);
    let wasm = wasm::compile(&manifest, &target_dir, release)?;
    let (glue, modules, mut bytes) = wasm::bindgen(&wasm, release)?;
    if release {
        bytes = wasm::optimize(bytes, &target_dir);
    }
    package(&glue, &modules, &bytes, out_dir).map(Some)
}

#[cfg(feature = "islands")]
mod wasm {
    use std::ffi::{OsStr, OsString};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use crate::RouterError;
    use crate::islands::Module;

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
    pub(super) fn bindgen(
        wasm: &Path,
        release: bool,
    ) -> Result<(String, Vec<Module>, Vec<u8>), RouterError> {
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
        // JavaScript the islands import: inline snippets, per crate and in order, then the files
        // named by `module = "..."`. wasm-bindgen names them as the glue imports them.
        let mut modules: Vec<Module> = Vec::new();
        for (crate_id, snippets) in output.snippets() {
            for (index, source) in snippets.iter().enumerate() {
                modules.push(Module {
                    specifier: format!("./snippets/{crate_id}/inline{index}.js"),
                    source: source.clone(),
                });
            }
        }
        let mut local: Vec<Module> = output
            .local_modules()
            .iter()
            .map(|(path, source)| Module {
                specifier: format!("./snippets/{path}"),
                source: source.clone(),
            })
            .collect();
        local.sort_by(|a, b| a.specifier.cmp(&b.specifier));
        modules.extend(local);
        let glue = output.js().to_owned();
        let bytes = output.wasm_mut().emit_wasm();
        Ok((glue, modules, bytes))
    }

    /// Shrink the wasm with binaryen's `wasm-opt -Oz` when it is installed (or named by
    /// `COLDFORGE_WASM_OPT`; `off` skips it). Without it the islands ship as wasm-bindgen wrote
    /// them, a few percent larger: nothing has to be installed to build an app.
    pub(super) fn optimize(wasm: Vec<u8>, dir: &Path) -> Vec<u8> {
        println!("cargo:rerun-if-env-changed=COLDFORGE_WASM_OPT");
        let program =
            std::env::var_os("COLDFORGE_WASM_OPT").unwrap_or_else(|| OsString::from("wasm-opt"));
        if program == "off" {
            return wasm;
        }
        optimize_with(&program, wasm, dir)
    }

    fn optimize_with(program: &OsStr, wasm: Vec<u8>, dir: &Path) -> Vec<u8> {
        let input = dir.join("islands.bindgen.wasm");
        let output = dir.join("islands.opt.wasm");
        let _ = std::fs::remove_file(&output);
        if std::fs::create_dir_all(dir)
            .and_then(|()| std::fs::write(&input, &wasm))
            .is_err()
        {
            return wasm;
        }
        // The wasm's `target_features` section tells wasm-opt which features it may use.
        let result = Command::new(program)
            .arg("-Oz")
            .arg(&input)
            .arg("-o")
            .arg(&output)
            .stdin(Stdio::null())
            .output();
        let failed = |problem: &str| {
            println!("cargo:warning=wasm-opt failed ({problem}); the islands are built without it");
        };
        match result {
            // Not installed: the usual case, and no reason to warn.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => wasm,
            Err(error) => {
                failed(&error.to_string());
                wasm
            }
            Ok(run) if !run.status.success() => {
                let stderr = String::from_utf8_lossy(&run.stderr);
                failed(stderr.lines().next().unwrap_or("no message"));
                wasm
            }
            Ok(_) => match std::fs::read(&output) {
                Ok(optimized) if !optimized.is_empty() && optimized.len() < wasm.len() => optimized,
                _ => wasm,
            },
        }
    }

    #[cfg(test)]
    mod tests {
        #![allow(clippy::unwrap_used)] // Tests: panics are failures.

        use super::*;

        #[test]
        fn dep_info_paths_unescape_spaces() {
            assert_eq!(
                split_escaped(r"C:\a\b.rs C:\my\ app\c.rs  /x/y.rs"),
                [r"C:\a\b.rs", r"C:\my app\c.rs", "/x/y.rs"]
            );
        }

        /// An island crate using both kinds of JavaScript, built for real: wasm-bindgen's glue
        /// imports them, and they come out as embedded files the glue points at.
        #[test]
        #[allow(clippy::unwrap_used)] // Tests: panics are failures.
        fn an_island_crate_with_javascript_builds_and_embeds_it() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            std::fs::create_dir_all(root.join("src")).unwrap();
            std::fs::create_dir_all(root.join("js")).unwrap();
            std::fs::write(
                root.join("Cargo.toml"),
                "[package]\nname = \"snippet-islands\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\
                 [lib]\ncrate-type = [\"cdylib\"]\n\
                 [dependencies]\nwasm-bindgen = \"=0.2.130\"\n[workspace]\n",
            )
            .unwrap();
            // The repository's lockfile pins the dependencies, so this resolves offline too.
            let lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
            if let Ok(lock) = std::fs::read(lock) {
                std::fs::write(root.join("Cargo.lock"), lock).unwrap();
            }
            std::fs::write(
                root.join("src/lib.rs"),
                r#"use wasm_bindgen::prelude::*;

#[wasm_bindgen(inline_js = "export function inline_answer() { return 42; }")]
extern "C" {
    fn inline_answer() -> u32;
}

#[wasm_bindgen(module = "/js/greet.js")]
extern "C" {
    fn greet(name: &str) -> String;
}

#[wasm_bindgen]
pub fn run() -> String {
    format!("{} {}", greet("island"), inline_answer())
}
"#,
            )
            .unwrap();
            let greet = "export function greet(name) { return `hello ${name}`; }\n";
            std::fs::write(root.join("js/greet.js"), greet).unwrap();

            let target = root.join("target");
            let wasm = compile(&root.join("Cargo.toml"), &target, true).unwrap();
            // Editing the JavaScript file must rebuild: cargo is told about it.
            let dep_info = std::fs::read_to_string(wasm.with_extension("d")).unwrap();
            assert!(dep_info.contains("greet.js"), "{dep_info}");

            let (glue, modules, bytes) = bindgen(&wasm, true).unwrap();
            assert_eq!(modules.len(), 2, "one inline snippet and one module");
            assert!(modules.iter().any(|m| m.source.contains("inline_answer")));
            assert!(modules.iter().any(|m| m.source == greet));

            let out = root.join("out");
            std::fs::create_dir_all(&out).unwrap();
            let bundle = crate::islands::package(&glue, &modules, &bytes, &out).unwrap();
            let js = std::fs::read_to_string(out.join("coldforge_islands.js")).unwrap();
            assert!(!js.contains("./snippets/"), "{js}");
            assert!(js.matches("/_cf/islands/snippets/").count() >= 2);
            assert_eq!(bundle.assets.len(), 4);
            // The files are the modules as written.
            let embedded: Vec<String> = std::fs::read_dir(&out)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with("coldforge_snippet_"))
                .collect();
            assert_eq!(embedded.len(), 2, "{embedded:?}");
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

        #[test]
        fn without_wasm_opt_the_wasm_is_kept() {
            let dir = tempfile::tempdir().unwrap();
            let wasm = b"\0asm-unoptimized".to_vec();
            let program = OsStr::new("coldforge-no-such-wasm-opt");
            assert_eq!(optimize_with(program, wasm.clone(), dir.path()), wasm);
        }

        #[cfg(unix)]
        #[test]
        fn wasm_opt_output_replaces_the_wasm_unless_it_fails() {
            use std::os::unix::fs::PermissionsExt;

            let dir = tempfile::tempdir().unwrap();
            let script = |name: &str, body: &str| {
                let path = dir.path().join(name);
                std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
                path
            };
            let wasm = b"\0asm-unoptimized".to_vec();
            let work = dir.path().join("work");

            // Called as `wasm-opt -Oz <input> -o <output>`.
            let shrink = script(
                "shrink",
                r#"[ "$1" = -Oz ] && [ -f "$2" ] && printf small > "$4""#,
            );
            assert_eq!(
                optimize_with(shrink.as_os_str(), wasm.clone(), &work),
                b"small"
            );

            let fail = script("fail", "echo 'unknown feature' >&2; exit 1");
            assert_eq!(optimize_with(fail.as_os_str(), wasm.clone(), &work), wasm);

            let grow = script(
                "grow",
                r#"printf 'a much larger output than before' > "$4""#,
            );
            assert_eq!(optimize_with(grow.as_os_str(), wasm.clone(), &work), wasm);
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
        let bundle = package(GLUE, &[], b"\0asm-1", out.path()).unwrap();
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
        assert!(!js.contains("__CF_"), "a placeholder is left in the script");
        // The wasm is fetched on demand, once, not as soon as the script runs.
        assert_eq!(js.matches("__wbg_init({").count(), 1);
        assert!(js.contains("let __cf_wasm;"));
        for when in ["\"visible\"", "\"idle\"", "\"interaction\""] {
            assert!(js.contains(&format!("when === {when}")), "{when}");
        }
        assert_eq!(bundle.assets.len(), 2);
        assert!(bundle.assets[1].to_string().contains(wasm_url));

        // New wasm, new URLs for both: the script names the wasm it loads.
        let again = package(GLUE, &[], b"\0asm-2", out.path()).unwrap();
        assert_ne!(again.script, bundle.script);
        let same = package(GLUE, &[], b"\0asm-2", out.path()).unwrap();
        assert_eq!(same.script, again.script);
    }

    const SNIPPET_GLUE: &str = "import * as __wbg_star0 from './snippets/app-1/inline0.js';\n\
        import { greet } from \"./snippets/app-1/js/greet.js\";\n\
        export function __cf_island_Counter(element) {}\n\
        imports['./snippets/app-1/inline0.js'] = __wbg_star0;";

    fn modules(inline: &str, greet: &str) -> Vec<Module> {
        vec![
            Module {
                specifier: "./snippets/app-1/inline0.js".into(),
                source: inline.into(),
            },
            Module {
                specifier: "./snippets/app-1/js/greet.js".into(),
                source: greet.into(),
            },
        ]
    }

    #[test]
    fn javascript_modules_are_embedded_under_their_own_hashed_urls() {
        let out = tempfile::tempdir().unwrap();
        let mods = modules("export const a = 1;", "export function greet() {}");
        let bundle = package(SNIPPET_GLUE, &mods, b"\0asm", out.path()).unwrap();
        let js = std::fs::read_to_string(out.path().join("coldforge_islands.js")).unwrap();
        assert!(!js.contains("./snippets/"), "{js}");
        // Both quote styles and the import object's key are rewritten.
        assert_eq!(js.matches("/_cf/islands/snippets/").count(), 3);
        assert_eq!(bundle.assets.len(), 4);
        for (module, asset) in mods.iter().zip(&bundle.assets[2..]) {
            let digest = sha256_hex(module.source.as_bytes());
            let asset = asset.to_string();
            assert!(asset.contains(&format!("/_cf/islands/snippets/{}.js", &digest[..16])));
            assert!(asset.contains(&digest), "{asset}");
            assert!(asset.contains("immutable : true"), "{asset}");
            let file = out
                .path()
                .join(format!("coldforge_snippet_{}.js", &digest[..16]));
            assert_eq!(std::fs::read_to_string(file).unwrap(), module.source);
        }
    }

    #[test]
    fn editing_a_javascript_module_changes_the_script_url_too() {
        let out = tempfile::tempdir().unwrap();
        let before = package(SNIPPET_GLUE, &modules("a", "b"), b"\0asm", out.path()).unwrap();
        let same = package(SNIPPET_GLUE, &modules("a", "b"), b"\0asm", out.path()).unwrap();
        let edited = package(SNIPPET_GLUE, &modules("a", "c"), b"\0asm", out.path()).unwrap();
        assert_eq!(before.script, same.script);
        // The script imports the module by URL, so its own hash follows.
        assert_ne!(before.script, edited.script);
    }

    #[test]
    fn identical_modules_share_one_file() {
        let out = tempfile::tempdir().unwrap();
        let bundle = package(SNIPPET_GLUE, &modules("same", "same"), b"\0asm", out.path()).unwrap();
        assert_eq!(bundle.assets.len(), 3);
    }

    #[test]
    fn a_module_importing_a_relative_file_is_refused_clearly() {
        let out = tempfile::tempdir().unwrap();
        for source in [
            "import { x } from './util.js';",
            "export * from \"../shared.js\";",
            "const m = await import('./lazy.js');",
            "import './side-effect.js';",
        ] {
            let error = package(SNIPPET_GLUE, &modules("ok", source), b"\0asm", out.path())
                .err()
                .unwrap()
                .to_string();
            assert!(
                error.contains("cannot import another relative file"),
                "{error}"
            );
            assert!(error.contains("js/greet.js"), "{error}");
        }
        // Absolute URLs, bare names, `import.meta` and words that merely contain the keyword.
        for source in [
            "import { x } from 'https://cdn.example/x.js';",
            "const a = important; const b = platform; // from home",
            "const here = import.meta.url;",
        ] {
            assert!(relative_import(source).is_none(), "{source}");
        }
    }

    #[test]
    fn a_module_the_glue_never_imports_is_an_error() {
        let out = tempfile::tempdir().unwrap();
        let error = package(
            "export function f() {}",
            &modules("a", "b"),
            b"\0asm",
            out.path(),
        )
        .err()
        .unwrap()
        .to_string();
        assert!(error.contains("does not import"), "{error}");
    }

    #[test]
    fn an_app_without_islands_needs_nothing() {
        let root = tempfile::tempdir().unwrap();
        assert!(build(root.path(), root.path()).unwrap().is_none());
    }
}
