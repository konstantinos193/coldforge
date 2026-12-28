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

#[cfg(any(feature = "islands", test))]
use crate::conventions::sha256_hex;
use proc_macro2::TokenStream;
use quote::quote;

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
pub(crate) fn asset(url: &str, file: &Path, digest: &str) -> TokenStream {
    let source = file.to_string_lossy();
    let etag = format!("W/\"{digest}\"");
    quote! {
        ::coldforge::__private::StaticAsset {
            path: #url,
            bytes: include_bytes!(#source),
            etag: #etag,
            immutable: true,
            hashed: None,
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
        // The specifier is a string literal, in either quote style.
        let mut found = false;
        for quote in ['\'', '"'] {
            let literal = format!("{quote}{}{quote}", module.specifier);
            let (new, replaced) =
                replace_imported(&glue, &literal, &format!("{quote}{url}{quote}"));
            found |= replaced;
            glue = new;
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
    if let Some(import) = relative_import(&glue) {
        return Err(RouterError::new(format!(
            "the glue still imports `{import}`, a module that was not embedded"
        )));
    }
    Ok((glue, files))
}

/// `glue` with the string `literal` replaced where it is imported, and whether it was anywhere.
///
/// The glue also names each module as a key of the object it instantiates the wasm with. The
/// wasm looks its imports up under the names it was compiled with, so those keys must stay.
#[cfg(any(feature = "islands", test))]
fn replace_imported(glue: &str, literal: &str, with: &str) -> (String, bool) {
    let mut out = String::with_capacity(glue.len());
    let mut rest = glue;
    let mut found = false;
    while let Some(at) = rest.find(literal) {
        out.push_str(&rest[..at]);
        let imported = ends_with_import(&out);
        out.push_str(if imported { with } else { literal });
        found |= imported;
        rest = &rest[at + literal.len()..];
    }
    out.push_str(rest);
    (out, found)
}

/// Whether a string after `code` is a module to import: `from`, `import` or `import(` ends it.
#[cfg(any(feature = "islands", test))]
fn ends_with_import(code: &str) -> bool {
    let code = code.trim_end();
    let (code, words): (_, &[&str]) = match code.strip_suffix('(') {
        Some(code) => (code.trim_end(), &["import"]),
        None => (code, &["import", "from"]),
    };
    words
        .iter()
        .filter_map(|word| code.strip_suffix(word))
        .any(|before| {
            !before.ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '.'))
        })
}

/// A token of JavaScript, as much as [`relative_import`] needs: comments and whitespace are
/// dropped, and the contents of strings are never read as code.
#[cfg(any(feature = "islands", test))]
#[derive(Debug, PartialEq, Eq)]
enum Token<'a> {
    /// A name or keyword, or a number.
    Word(&'a str),
    /// A string or template literal, without its quotes.
    Text(&'a str),
    /// Any other character.
    Punct(char),
}

/// Split `source` into [`Token`]s. Line and block comments are skipped; a `/` starts a regular
/// expression where a value is expected, so quotes inside one are not read as strings.
#[cfg(any(feature = "islands", test))]
fn tokens(source: &str) -> Vec<Token<'_>> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let is_word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80;
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if bytes[i..].starts_with(b"//") {
            i = source[i..].find('\n').map_or(bytes.len(), |at| i + at);
        } else if bytes[i..].starts_with(b"/*") {
            i = source[i + 2..]
                .find("*/")
                .map_or(bytes.len(), |at| i + 2 + at + 2);
        } else if matches!(c, b'"' | b'\'' | b'`') {
            let mut end = i + 1;
            while end < bytes.len() && bytes[end] != c {
                end += if bytes[end] == b'\\' { 2 } else { 1 };
            }
            let end = end.min(bytes.len());
            out.push(Token::Text(source.get(i + 1..end).unwrap_or_default()));
            i = end + 1;
        } else if c == b'/' {
            // After a value (a name, a number, `)` or `]`) this is division; otherwise a
            // regular expression, skipped to its closing `/` (outside a class like `[/]`).
            let value_before = matches!(
                out.last(),
                Some(Token::Word(_) | Token::Text(_) | Token::Punct(')' | ']'))
            );
            if value_before {
                out.push(Token::Punct('/'));
                i += 1;
            } else {
                let mut end = i + 1;
                let mut class = false;
                while end < bytes.len() && bytes[end] != b'\n' {
                    match bytes[end] {
                        b'\\' => end += 1,
                        b'[' => class = true,
                        b']' => class = false,
                        b'/' if !class => break,
                        _ => {}
                    }
                    end += 1;
                }
                i = end + 1;
                out.push(Token::Text(""));
            }
        } else if is_word(c) {
            let start = i;
            while i < bytes.len() && is_word(bytes[i]) {
                i += 1;
            }
            out.push(Token::Word(&source[start..i]));
        } else {
            out.push(Token::Punct(char::from(c)));
            i += 1;
        }
    }
    out
}

/// The first relative specifier (`./x`, `../x`) a module imports or re-exports, if any:
/// `import "./x"`, `import ... from "./x"`, `export ... from "./x"` or `import("./x")`.
/// Comments and strings that only mention such code do not count.
#[cfg(any(feature = "islands", test))]
fn relative_import(source: &str) -> Option<String> {
    let tokens = tokens(source);
    for (at, token) in tokens.iter().enumerate() {
        let keyword = match token {
            Token::Word(word @ ("import" | "from")) => *word,
            _ => continue,
        };
        // `obj.import(...)` or `x.from(...)` is a method call.
        if at > 0 && tokens.get(at - 1) == Some(&Token::Punct('.')) {
            continue;
        }
        let mut next = at + 1;
        if keyword == "import" && tokens.get(next) == Some(&Token::Punct('(')) {
            next += 1;
        }
        if let Some(Token::Text(specifier)) = tokens.get(next)
            && (specifier.starts_with("./") || specifier.starts_with("../"))
        {
            return Some((*specifier).to_owned());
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
    without_comment_lines(include_str!("boot.js"))
        .replace("__CF_ISLANDS__", &table.join(", "))
        .replace("__CF_WASM_URL__", wasm_url)
}

/// `js` without its indentation, blank lines and lines that are only a comment: every visitor
/// downloads the script, and its comments are a third of it gzipped. Only safe for a script
/// with no string or template literal over several lines, as `boot.js`.
#[cfg(any(feature = "islands", test))]
fn without_comment_lines(js: &str) -> String {
    js.lines()
        .map(str::trim_start)
        .filter(|line| !line.is_empty() && !line.starts_with("//"))
        .fold(String::with_capacity(js.len()), |mut out, line| {
            out.push_str(line);
            out.push('\n');
            out
        })
}

/// The custom profile the islands build with, defined through the environment so the app's
/// own manifest needs none. Apps can tune it with `[profile.cfislands]`.
#[cfg(any(feature = "islands", test))]
const PROFILE: &str = "cfislands";

/// `CARGO_PROFILE_CFISLANDS_`: the start of the variables that set the islands profile.
#[cfg(any(feature = "islands", test))]
fn profile_prefix() -> String {
    format!("CARGO_PROFILE_{}_", PROFILE.to_uppercase())
}

/// The variables that set the islands profile's defaults, leaving out every key in
/// `configured` (as `OPT_LEVEL`), which the app set itself: cargo lets these variables win over
/// the manifest, so setting them would hide the app's `[profile.cfislands]`.
///
/// Small over fast: islands are downloaded. A debug app still builds them optimized (an
/// unoptimized wasm is several megabytes) but without the slow whole-program pass.
#[cfg(any(feature = "islands", test))]
fn profile_defaults(release: bool, configured: &[String]) -> Vec<(String, &'static str)> {
    let prefix = profile_prefix();
    [
        ("INHERITS", "release"),
        ("OPT_LEVEL", "z"),
        ("PANIC", "abort"),
        ("DEBUG", "false"),
        ("LTO", if release { "fat" } else { "off" }),
        ("CODEGEN_UNITS", if release { "1" } else { "16" }),
        ("INCREMENTAL", if release { "false" } else { "true" }),
    ]
    .into_iter()
    .filter(|(key, _)| !configured.iter().any(|set| set == key))
    .map(|(key, value)| (format!("{prefix}{key}"), value))
    .collect()
}

/// The keys of `[profile.cfislands]` in a manifest's text, as cargo's variables spell them
/// (`opt-level` is `OPT_LEVEL`). None when the manifest does not parse or has no such table.
#[cfg(any(feature = "islands", test))]
fn profile_keys_in(manifest: &str) -> Vec<String> {
    let Ok(table) = manifest.parse::<toml::Table>() else {
        return Vec::new();
    };
    table
        .get("profile")
        .and_then(|profiles| profiles.get(PROFILE))
        .and_then(toml::Value::as_table)
        .map(|profile| {
            profile
                .keys()
                .map(|key| key.replace('-', "_").to_uppercase())
                .collect()
        })
        .unwrap_or_default()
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

    use super::PROFILE;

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
        let configured = configured_profile_keys(manifest);
        for (name, value) in super::profile_defaults(release, &configured) {
            command.env(name, value);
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

    /// The keys the app sets in `[profile.cfislands]` of the workspace that builds `manifest`,
    /// upper-cased as cargo's variables spell them (`opt-level` is `OPT_LEVEL`), plus any
    /// `CARGO_PROFILE_CFISLANDS_*` variable already set. Those win over Coldforge's defaults.
    fn configured_profile_keys(manifest: &Path) -> Vec<String> {
        let mut keys: Vec<String> = std::env::vars_os()
            .filter_map(|(name, _)| {
                name.to_str()?
                    .strip_prefix(&super::profile_prefix())
                    .map(str::to_owned)
            })
            .collect();
        if let Some(workspace) = workspace_manifest(manifest) {
            println!("cargo:rerun-if-changed={}", workspace.display());
            if let Ok(text) = std::fs::read_to_string(&workspace) {
                keys.extend(super::profile_keys_in(&text));
            }
        }
        keys
    }

    /// The root manifest of the workspace `manifest` belongs to, where cargo reads profiles.
    fn workspace_manifest(manifest: &Path) -> Option<PathBuf> {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
        let output = Command::new(cargo)
            .args(["locate-project", "--workspace", "--message-format", "plain"])
            .arg("--manifest-path")
            .arg(manifest)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let path = String::from_utf8(output.stdout).ok()?;
        let path = path.trim();
        (output.status.success() && !path.is_empty()).then(|| PathBuf::from(path))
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

    /// The oldest binaryen whose `wasm-opt -Oz` keeps current Rust's wasm working: 108, which
    /// Ubuntu ships, breaks its reference-typed function table and no island loads.
    const WASM_OPT_MIN: u32 = 116;

    /// The release number `wasm-opt --version` prints, as in `wasm-opt version 123 (version_123)`.
    fn wasm_opt_version(output: &str) -> Option<u32> {
        let rest = output.trim().strip_prefix("wasm-opt version ")?;
        let digits = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        rest[..digits].parse().ok()
    }

    fn optimize_with(program: &OsStr, wasm: Vec<u8>, dir: &Path) -> Vec<u8> {
        let skipped = |problem: &str| {
            println!(
                "cargo:warning=wasm-opt skipped ({problem}); the islands are built without it"
            );
        };
        match Command::new(program)
            .arg("--version")
            .stdin(Stdio::null())
            .output()
        {
            // Not installed: the usual case, and no reason to warn.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return wasm,
            Err(error) => {
                skipped(&error.to_string());
                return wasm;
            }
            Ok(run) => match wasm_opt_version(&String::from_utf8_lossy(&run.stdout)) {
                Some(version) if version >= WASM_OPT_MIN => {}
                Some(version) => {
                    skipped(&format!("version {version} is older than {WASM_OPT_MIN}"));
                    return wasm;
                }
                None => {
                    skipped("its version is unknown");
                    return wasm;
                }
            },
        }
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

        /// Issue #64: the keys come from the workspace root, where cargo reads profiles, even
        /// for the islands crate inside it.
        #[test]
        fn profile_keys_are_read_from_the_workspace_root() {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(
                dir.path().join("Cargo.toml"),
                "[package]\nname = \"site\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
                 [dependencies]\nsite-islands = { path = \"islands\" }\n\n[workspace]\n\n\
                 [profile.cfislands]\nopt-level = 1\n",
            )
            .unwrap();
            std::fs::create_dir_all(dir.path().join("src")).unwrap();
            std::fs::write(dir.path().join("src/lib.rs"), "").unwrap();
            let islands = dir.path().join("islands");
            std::fs::create_dir_all(islands.join("src")).unwrap();
            std::fs::write(
                islands.join("Cargo.toml"),
                "[package]\nname = \"site-islands\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            )
            .unwrap();
            std::fs::write(islands.join("src/lib.rs"), "").unwrap();
            let keys = configured_profile_keys(&islands.join("Cargo.toml"));
            assert!(keys.contains(&"OPT_LEVEL".to_owned()), "{keys:?}");
            let set = super::super::profile_defaults(false, &keys);
            assert!(
                !set.iter()
                    .any(|(name, _)| name == "CARGO_PROFILE_CFISLANDS_OPT_LEVEL"),
                "{set:?}"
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
                 [dependencies]\nwasm-bindgen = \"=0.2.131\"\n[workspace]\n",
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
            assert_eq!(crate::islands::relative_import(&js), None, "{js}");
            assert!(js.matches("/_cf/islands/snippets/").count() >= 2);
            // The wasm asks for its imports by the names it was compiled with (#125). Only
            // `inline_answer` is one: `greet` takes strings, so it goes through the glue.
            let text = String::from_utf8_lossy(&bytes);
            let mut names: Vec<&str> = text
                .match_indices("./snippets/")
                .filter_map(|(at, _)| text[at..].split_inclusive(".js").next())
                .collect();
            names.sort_unstable();
            names.dedup();
            assert_eq!(names.len(), 1, "{names:?}");
            for name in names {
                let key = [format!("\"{name}\""), format!("'{name}'")];
                assert!(key.iter().any(|key| js.contains(key)), "{name}: {js}");
            }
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

            // Asked `wasm-opt --version`, then called as `wasm-opt -Oz <input> -o <output>`.
            let version =
                r#"[ "$1" = --version ] && echo 'wasm-opt version 123 (version_123)' && exit"#;
            let shrink = script(
                "shrink",
                &format!(r#"{version}; [ "$1" = -Oz ] && [ -f "$2" ] && printf small > "$4""#),
            );
            assert_eq!(
                optimize_with(shrink.as_os_str(), wasm.clone(), &work),
                b"small"
            );

            let fail = script(
                "fail",
                &format!("{version}\necho 'unknown feature' >&2; exit 1"),
            );
            assert_eq!(optimize_with(fail.as_os_str(), wasm.clone(), &work), wasm);

            let grow = script(
                "grow",
                &format!(r#"{version}; printf 'a much larger output than before' > "$4""#),
            );
            assert_eq!(optimize_with(grow.as_os_str(), wasm.clone(), &work), wasm);

            // Binaryen 108 would shrink the wasm, and break it.
            let old = script(
                "old",
                r#"[ "$1" = --version ] && echo 'wasm-opt version 108' && exit
printf small > "$4""#,
            );
            assert_eq!(optimize_with(old.as_os_str(), wasm.clone(), &work), wasm);
        }

        #[test]
        fn reads_the_wasm_opt_release() {
            assert_eq!(
                wasm_opt_version("wasm-opt version 123 (version_123)\n"),
                Some(123)
            );
            assert_eq!(wasm_opt_version("wasm-opt version 108"), Some(108));
            assert_eq!(wasm_opt_version("wasm-opt version 124-dev"), Some(124));
            assert_eq!(wasm_opt_version("something else"), None);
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
    fn the_islands_script_ships_without_its_comments() {
        assert_eq!(
            without_comment_lines(
                "// Start.\n  const a = 1; // kept\n\n    // gone\n  f(\"//x\");\n"
            ),
            "const a = 1; // kept\nf(\"//x\");\n"
        );
        let script = boot("/_cf/islands.wasm", &["Counter"]);
        assert!(script.contains("Counter: __cf_island_Counter"));
        assert!(
            script
                .lines()
                .all(|line| !line.trim_start().starts_with("//"))
        );
        // No literal in boot.js spans lines, which stripping could change.
        for (number, line) in include_str!("boot.js").lines().enumerate() {
            assert!(
                line.matches('`').count() % 2 == 0,
                "line {}: {line}",
                number + 1
            );
            assert!(!line.ends_with('\\'), "line {}: {line}", number + 1);
        }
    }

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
        assert_eq!(crate::islands::relative_import(&js), None, "{js}");
        // Both quote styles are rewritten. The import object's key is not: the wasm looks the
        // module up under it (#125).
        assert_eq!(js.matches("/_cf/islands/snippets/").count(), 2);
        assert!(
            js.contains("imports['./snippets/app-1/inline0.js'] = __wbg_star0;"),
            "{js}"
        );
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
    fn a_module_specifier_is_replaced_only_where_it_is_imported() {
        for imported in [
            "import * as a from './m.js'",
            "import{a}from'./m.js'",
            "import './m.js'",
            "await import( './m.js')",
            "export * from\n'./m.js'",
        ] {
            let (new, found) = replace_imported(imported, "'./m.js'", "'/x'");
            assert!(found && new == imported.replace("./m.js", "/x"), "{new}");
        }
        for key in [
            "imports['./m.js'] = a",
            "{ './m.js': a }",
            "f('./m.js')",
            "Array.from('./m.js')",
        ] {
            let kept = replace_imported(key, "'./m.js'", "'/x'");
            assert_eq!(kept, (key.to_owned(), false));
        }
        // A module the glue names without importing it is an error, not a page that breaks.
        let out = tempfile::tempdir().unwrap();
        let glue = "imports['./snippets/app-1/inline0.js'] = a;";
        assert!(package(glue, &modules("a", "b"), b"\0asm", out.path()).is_err());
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
    fn the_apps_profile_settings_win_over_the_defaults() {
        // Issue #64: cargo lets CARGO_PROFILE_* variables win over the manifest.
        let defaults = profile_defaults(true, &[]);
        assert!(defaults.contains(&("CARGO_PROFILE_CFISLANDS_OPT_LEVEL".to_owned(), "z")));
        assert!(defaults.contains(&("CARGO_PROFILE_CFISLANDS_LTO".to_owned(), "fat")));
        assert_eq!(defaults.len(), 7);

        let manifest = "[package]\nname = \"app\"\n\n[profile.cfislands]\nopt-level = 0\n\
                        debug = true\n\n[profile.release]\nlto = true\n";
        let configured = profile_keys_in(manifest);
        assert_eq!(configured, ["DEBUG", "OPT_LEVEL"]);
        let defaults = profile_defaults(true, &configured);
        let names: Vec<&str> = defaults.iter().map(|(name, _)| name.as_str()).collect();
        assert!(
            !names.contains(&"CARGO_PROFILE_CFISLANDS_OPT_LEVEL"),
            "{names:?}"
        );
        assert!(
            !names.contains(&"CARGO_PROFILE_CFISLANDS_DEBUG"),
            "{names:?}"
        );
        // What the app did not set keeps Coldforge's value; `[profile.release]` is not ours.
        assert!(names.contains(&"CARGO_PROFILE_CFISLANDS_LTO"), "{names:?}");
        assert!(
            names.contains(&"CARGO_PROFILE_CFISLANDS_INHERITS"),
            "{names:?}"
        );

        assert!(profile_keys_in("[package]\nname = \"app\"\n").is_empty());
        assert!(profile_keys_in("not toml at all [").is_empty());
    }

    #[test]
    fn imports_mentioned_in_comments_or_strings_do_not_count() {
        // Issue #74: a self-contained module with a comment about imports builds.
        let out = tempfile::tempdir().unwrap();
        let commented = "// Example: import \"./helper.js\"\n\
                         /* or: import { y } from '../y.js'; */\n\
                         export function greet(name) { return `hi ${name}`; }\n";
        assert!(relative_import(commented).is_none());
        assert!(
            package(
                SNIPPET_GLUE,
                &modules("ok", commented),
                b"\0asm",
                out.path()
            )
            .is_ok()
        );
        for source in [
            "const help = \"import './helper.js'\";",
            "const doc = 'export * from \"./a.js\"';",
            "const tpl = `import('./lazy.js')`;",
            "const re = /import '.\\/x.js'/;",
            "obj.from('./x.js'); loader.import(\"./y.js\");",
        ] {
            assert!(relative_import(source).is_none(), "{source}");
        }
        // Real imports next to comments are still found.
        assert_eq!(
            relative_import("/* a module */\nimport { x } from './util.js'; // x").as_deref(),
            Some("./util.js")
        );
        assert_eq!(
            relative_import("const half = 4 / 2; import('../late.js');").as_deref(),
            Some("../late.js")
        );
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
