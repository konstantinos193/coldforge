//! Bundling: find every `<JsIsland>`, write the loader that mounts them, and run esbuild.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::str::FromStr;

use proc_macro2::{TokenStream, TokenTree};
use sha2::{Digest, Sha256};

use crate::spec::{self, Spec};

/// The loader template: the components' table and the framework go in its placeholders.
const LOADER: &str = include_str!("loader.js");

/// The folder, under `OUT_DIR`, that holds the bundle as it is embedded.
const BUNDLE_DIR: &str = "coldforge_js";

/// The URL prefix of every file of the bundle.
pub const URL_PREFIX: &str = "/_cf/js/";

/// A problem with the app's JavaScript components or their build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(String);

impl Error {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// A `<JsIsland>` found in the app's source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Its `src`, as written.
    pub src: String,
    /// What the `src` names.
    pub spec: Spec,
    /// Where it is, as `app/rooms/page.rs:12`, for error messages.
    pub location: String,
}

/// The JavaScript framework components are written for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Framework {
    /// Preact, with `react` and `react-dom` aliased to `preact/compat` so React components and
    /// libraries work too. The default: about 4 KB.
    #[default]
    Preact,
    /// React itself, with `react-dom/client`.
    React,
}

/// What the build reads from its environment, gathered once so tests can set it.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// `COLDFORGE_ESBUILD`: the esbuild binary, which wins over everything else.
    pub esbuild_env: Option<OsString>,
    /// `PATH`, searched for `esbuild` last.
    pub path: Option<OsString>,
    /// A release build: minified, with `process.env.NODE_ENV` set to `"production"`.
    pub release: bool,
    /// `COLDFORGE_SKIP_JS=1`: do not bundle; pages keep the fallbacks.
    pub skip: bool,
}

impl Options {
    /// Read the options from the build script's environment.
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            esbuild_env: std::env::var_os("COLDFORGE_ESBUILD").filter(|v| !v.is_empty()),
            path: std::env::var_os("PATH"),
            release: std::env::var_os("PROFILE").is_some_and(|profile| profile == "release"),
            skip: std::env::var_os("COLDFORGE_SKIP_JS").is_some_and(|v| !v.is_empty() && v != "0"),
        }
    }
}

/// A file of the bundle, written under `OUT_DIR` and served at `url`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    /// Where it is served, under [`URL_PREFIX`].
    pub url: String,
    /// The file to embed.
    pub path: PathBuf,
    /// The SHA-256 of its content, in hex.
    pub digest: String,
}

/// The app's components, bundled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bundle {
    /// Every file to embed: the loader and the chunks it imports.
    pub files: Vec<File>,
    /// The loader's URL, which pages with a `<JsIsland>` load.
    pub script: String,
    /// The files the bundle was built from, outside `node_modules`, plus the package manifest and
    /// lockfiles: a change to one must rebuild it.
    pub inputs: Vec<PathBuf>,
    /// What each component costs a page that shows it.
    pub sizes: Vec<Size>,
}

/// What one component (or the framework, or the loader) costs to download: its own chunk and the
/// chunks it imports, which components may share.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Size {
    /// The component's `src` (several when they share a module), `framework` or `loader`.
    pub name: String,
    /// Bytes as served, uncompressed.
    pub bytes: u64,
    /// Bytes gzipped, as most browsers get them.
    pub gzip: u64,
}

/// The file in `OUT_DIR` the size report is written to, which `coldforge build` prints: one
/// `name<TAB>bytes<TAB>gzip` line per entry.
pub const SIZES_FILE: &str = "coldforge_js_sizes.tsv";

/// The folders whose Rust files are searched for `<JsIsland>`.
pub const SOURCES: [&str; 2] = ["app", "src"];

/// Find every `<JsIsland src="...">` in the `.rs` files under `app/` and `src/` of the app at
/// `root`, in path order.
///
/// # Errors
///
/// When a folder cannot be read, a file is not valid Rust tokens, or a `src` is not one the
/// bridge can bundle.
pub fn find(root: &Path) -> Result<Vec<Found>, Error> {
    let mut files = Vec::new();
    for folder in SOURCES {
        rust_files(&root.join(folder), &mut files)?;
    }
    files.sort();
    let mut found = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file)
            .map_err(|e| Error::new(format!("cannot read {}: {e}", file.display())))?;
        if !text.contains("JsIsland") {
            continue;
        }
        let shown = file
            .strip_prefix(root)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        // A file that does not lex is reported by rustc, with a better message.
        let Ok(tokens) = TokenStream::from_str(&text) else {
            continue;
        };
        let mut uses = Vec::new();
        find_in(tokens, &mut uses);
        for (src, line) in uses {
            let location = format!("{shown}:{line}");
            let spec = spec::parse(&src)
                .map_err(|e| Error::new(format!("{location}: a JsIsland's src {e}")))?;
            found.push(Found {
                src,
                spec,
                location,
            });
        }
    }
    Ok(found)
}

/// Every `.rs` file under `folder`, skipping hidden entries. A missing folder has none.
fn rust_files(folder: &Path, out: &mut Vec<PathBuf>) -> Result<(), Error> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => {
            return Err(Error::new(format!("cannot read {}: {e}", folder.display())));
        }
    };
    for entry in entries {
        let entry =
            entry.map_err(|e| Error::new(format!("cannot read {}: {e}", folder.display())))?;
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if path.is_dir() {
            rust_files(&path, out)?;
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
    Ok(())
}

/// Collect `(src, line)` for every `< JsIsland ... src = "..."` in `tokens`, at any depth. The
/// tag's attributes run to its closing `>`; values in braces are groups, so a `>` inside one
/// does not end it.
fn find_in(tokens: TokenStream, out: &mut Vec<(String, usize)>) {
    let tokens: Vec<TokenTree> = tokens.into_iter().collect();
    for (i, token) in tokens.iter().enumerate() {
        match token {
            TokenTree::Group(group) => find_in(group.stream(), out),
            TokenTree::Ident(ident) if ident == "JsIsland" => {
                let opens_tag = i
                    .checked_sub(1)
                    .and_then(|before| tokens.get(before))
                    .is_some_and(
                        |before| matches!(before, TokenTree::Punct(p) if p.as_char() == '<'),
                    );
                if opens_tag && let Some(found) = src_attribute(&tokens[i + 1..]) {
                    out.push(found);
                }
            }
            _ => {}
        }
    }
}

/// The `src = "..."` among a tag's attributes, up to the `>` that closes it.
fn src_attribute(attributes: &[TokenTree]) -> Option<(String, usize)> {
    for (i, token) in attributes.iter().enumerate() {
        match token {
            TokenTree::Punct(p) if p.as_char() == '>' => return None,
            TokenTree::Ident(ident) if ident == "src" => {
                let is_eq = matches!(
                    attributes.get(i + 1),
                    Some(TokenTree::Punct(p)) if p.as_char() == '='
                );
                // The previous token must not be `-` (`data-src`) or `:` (`on:src`).
                let standalone = !matches!(
                    i.checked_sub(1).and_then(|b| attributes.get(b)),
                    Some(TokenTree::Punct(p)) if matches!(p.as_char(), '-' | ':')
                );
                if is_eq
                    && standalone
                    && let Some(TokenTree::Literal(literal)) = attributes.get(i + 2)
                    && let Ok(text) = syn::parse_str::<syn::LitStr>(&literal.to_string())
                {
                    return Some((text.value(), literal.span().start().line));
                }
            }
            _ => {}
        }
    }
    None
}

/// The framework and esbuild path set under `[js]` in `coldforge.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    /// `framework = "preact" | "react"`.
    pub framework: Framework,
    /// `esbuild = "path"`, relative to the app.
    pub esbuild: Option<String>,
    /// `budget_kb = 150`: the most a component may cost gzipped, its shared chunks included, in
    /// KB (1024 bytes). Over it, the build fails.
    pub budget_kb: Option<u64>,
}

/// Read `[js]` from `coldforge.toml` in `root`. A missing file or section is the defaults.
///
/// # Errors
///
/// When the file cannot be read or parsed, or a key has the wrong type or value.
pub fn config(root: &Path) -> Result<Config, Error> {
    let file = root.join("coldforge.toml");
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(e) => return Err(Error::new(format!("cannot read {}: {e}", file.display()))),
    };
    let table: toml::Table = text
        .parse()
        .map_err(|e| Error::new(format!("{}: {e}", file.display())))?;
    let Some(js) = table.get("js") else {
        return Ok(Config::default());
    };
    let wrong = |key: &str, what: &str| {
        Error::new(format!("{}: `[js] {key}` must be {what}", file.display()))
    };
    let framework = match js.get("framework") {
        None => Framework::Preact,
        Some(toml::Value::String(name)) if name == "preact" => Framework::Preact,
        Some(toml::Value::String(name)) if name == "react" => Framework::React,
        Some(_) => return Err(wrong("framework", "\"preact\" or \"react\"")),
    };
    let esbuild = match js.get("esbuild") {
        None => None,
        Some(toml::Value::String(path)) if !path.is_empty() => Some(path.clone()),
        Some(_) => return Err(wrong("esbuild", "a path as a string")),
    };
    let budget_kb = match js.get("budget_kb") {
        None => None,
        Some(toml::Value::Integer(kb)) if *kb > 0 => u64::try_from(*kb).ok(),
        Some(_) => return Err(wrong("budget_kb", "a positive number of KB")),
    };
    Ok(Config {
        framework,
        esbuild,
        budget_kb,
    })
}

/// The loader's source, fed to esbuild: a table from each `src` to the import of its export,
/// and the code that mounts components with `framework`.
#[must_use]
pub fn entry(found: &[Found], framework: Framework) -> String {
    let unique: BTreeMap<&str, &Spec> = found.iter().map(|f| (f.src.as_str(), &f.spec)).collect();
    let table = unique
        .iter()
        .map(|(src, spec)| {
            format!(
                "\n  {}: () => import({}).then((m) => m[{}])",
                json(src),
                json(&spec.module),
                json(&spec.export)
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let framework = match framework {
        Framework::Preact => {
            "() =>\n  import(\"preact\").then(({ h, render }) => ({\n    \
             mount: (component, props, island) => {\n      \
             island.replaceChildren();\n      \
             render(h(component, props), island);\n    },\n    \
             unmount: (island) => render(null, island),\n  }))"
        }
        Framework::React => {
            "() =>\n  Promise.all([import(\"react\"), import(\"react-dom/client\")]).then(\n    \
             ([{ createElement }, { createRoot }]) => {\n      \
             const roots = new WeakMap();\n      \
             return {\n        \
             mount: (component, props, island) => {\n          \
             island.replaceChildren();\n          \
             const root = createRoot(island);\n          \
             roots.set(island, root);\n          \
             root.render(createElement(component, props));\n        },\n        \
             unmount: (island) => {\n          \
             roots.get(island)?.unmount();\n          \
             roots.delete(island);\n        },\n      };\n    },\n  )"
        }
    };
    LOADER
        .replace("__CF_JS_ISLANDS__", &format!("{table}\n"))
        .replace("__CF_FRAMEWORK__", framework)
}

/// `text` as a JavaScript string literal.
fn json(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

/// The esbuild binary for the app at `root`: `COLDFORGE_ESBUILD`, then `[js] esbuild` in
/// `coldforge.toml`, then the one npm installed in the nearest `node_modules`, then `esbuild` on
/// `PATH`. A path that is set but missing is an error rather than a reason to look further.
///
/// # Errors
///
/// When none is found, saying how to install it.
pub fn esbuild_binary(root: &Path, config: &Config, options: &Options) -> Result<PathBuf, Error> {
    let explicit = match &options.esbuild_env {
        Some(value) => Some((PathBuf::from(value), "COLDFORGE_ESBUILD")),
        None => config
            .esbuild
            .as_ref()
            .map(|path| (root.join(path), "`[js] esbuild` in coldforge.toml")),
    };
    if let Some((path, origin)) = explicit {
        if path.is_file() {
            return Ok(path);
        }
        return Err(Error::new(format!(
            "{origin} points at {}, which is not a file",
            path.display()
        )));
    }
    for folder in root.ancestors() {
        let modules = folder.join("node_modules");
        if !modules.is_dir() {
            continue;
        }
        if let Some(binary) = installed_esbuild(&modules) {
            return Ok(binary);
        }
    }
    if let Some(found) = options.path.as_deref().and_then(on_path) {
        return Ok(found);
    }
    Err(Error::new(
        "the app uses <JsIsland>, but esbuild was not found. Add it to the app's package.json \
         (`npm install --save-dev --save-exact esbuild`) and run `npm ci` next to it, or set \
         COLDFORGE_ESBUILD to an esbuild binary. Node is needed at build time only. Set \
         COLDFORGE_SKIP_JS=1 to build without the components (pages show their fallbacks).",
    ))
}

/// esbuild's native binary as npm installs it in `node_modules`.
fn installed_esbuild(modules: &Path) -> Option<PathBuf> {
    let candidates: Vec<PathBuf> = if cfg!(windows) {
        // `.bin/esbuild.cmd` runs it through Node; the binary itself is in a platform package.
        ["win32-x64", "win32-arm64", "win32-ia32"]
            .iter()
            .map(|platform| modules.join("@esbuild").join(platform).join("esbuild.exe"))
            .collect()
    } else {
        // The install script puts the native binary in place of `bin/esbuild`.
        vec![
            modules.join("esbuild").join("bin").join("esbuild"),
            modules.join(".bin").join("esbuild"),
        ]
    };
    candidates.into_iter().find(|path| path.is_file())
}

/// The first `esbuild` (`esbuild.exe` on Windows) in a `PATH` folder.
fn on_path(path: &OsStr) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "esbuild.exe"
    } else {
        "esbuild"
    };
    std::env::split_paths(path)
        .map(|folder| folder.join(name))
        .find(|candidate| candidate.is_file())
}

/// Find the app's `<JsIsland>`s and bundle them into `out_dir`. `None` when it has none, or
/// when [`Options::skip`] is set.
///
/// # Errors
///
/// When a `src` is invalid, esbuild is missing or fails (a package not installed, an export a
/// module lacks), or a file cannot be written.
pub fn build(root: &Path, out_dir: &Path, options: &Options) -> Result<Option<Bundle>, Error> {
    let found = find(root)?;
    if found.is_empty() {
        return Ok(None);
    }
    if options.skip {
        return Ok(None);
    }
    let config = config(root)?;
    let esbuild = esbuild_binary(root, &config, options)?;
    let source = entry(&found, config.framework);
    let scratch = out_dir.join("coldforge_js_build");
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch)
        .map_err(|e| Error::new(format!("cannot create {}: {e}", scratch.display())))?;
    let metafile = scratch.join("meta.json");
    run_esbuild(
        &esbuild,
        root,
        &source,
        &esbuild_args(&scratch, &metafile, config.framework, options.release),
    )?;
    let bundle = collect(root, out_dir, &metafile, &found)?;
    if let Some(bundle) = &bundle {
        let report: String = bundle
            .sizes
            .iter()
            .map(|size| format!("{}\t{}\t{}\n", size.name, size.bytes, size.gzip))
            .collect();
        write_if_changed(&out_dir.join(SIZES_FILE), report.as_bytes())?;
        if let Some(budget) = config.budget_kb {
            check_budget(&bundle.sizes, budget)?;
        }
    }
    Ok(bundle)
}

/// Fail when a component costs more than `budget_kb` gzipped.
fn check_budget(sizes: &[Size], budget_kb: u64) -> Result<(), Error> {
    let over: Vec<String> = sizes
        .iter()
        .filter(|size| size.name != "loader" && size.name != "framework")
        .filter(|size| size.gzip > budget_kb * 1024)
        .map(|size| format!("  {} is {} KB gzipped", size.name, size.gzip.div_ceil(1024)))
        .collect();
    if over.is_empty() {
        return Ok(());
    }
    Err(Error::new(format!(
        "npm components over the {budget_kb} KB budget (`[js] budget_kb` in coldforge.toml):\n{}",
        over.join("\n")
    )))
}

/// esbuild's arguments: one ES module entry read from stdin, split into hashed chunks.
fn esbuild_args(
    scratch: &Path,
    metafile: &Path,
    framework: Framework,
    release: bool,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "--bundle",
        "--splitting",
        "--format=esm",
        "--platform=browser",
        "--target=es2020",
        "--sourcefile=coldforge-js-islands.js",
        "--entry-names=islands.[hash]",
        "--chunk-names=chunk.[hash]",
        "--asset-names=asset.[hash]",
        "--loader:.js=jsx",
        "--jsx=automatic",
        "--log-level=warning",
        "--color=false",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    let mut path_arg = |flag: &str, path: &Path| {
        let mut arg = OsString::from(flag);
        arg.push(path.as_os_str());
        args.push(arg);
    };
    path_arg("--outdir=", scratch);
    path_arg("--metafile=", metafile);
    match framework {
        Framework::Preact => args.extend(
            [
                "--jsx-import-source=preact",
                "--alias:react=preact/compat",
                "--alias:react-dom=preact/compat",
                "--alias:react/jsx-runtime=preact/jsx-runtime",
            ]
            .map(OsString::from),
        ),
        Framework::React => args.push("--jsx-import-source=react".into()),
    }
    if release {
        args.push("--minify".into());
        args.push("--define:process.env.NODE_ENV=\"production\"".into());
    } else {
        args.push("--define:process.env.NODE_ENV=\"development\"".into());
    }
    args
}

/// Run esbuild from `root` (where packages and `./` paths resolve), with `source` on stdin.
fn run_esbuild(esbuild: &Path, root: &Path, source: &str, args: &[OsString]) -> Result<(), Error> {
    let mut child = Command::new(esbuild)
        .args(args)
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::new(format!("cannot run {}: {e}", esbuild.display())))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(source.as_bytes())
            .map_err(|e| Error::new(format!("cannot write to esbuild: {e}")))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|e| Error::new(format!("esbuild did not finish: {e}")))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(Error::new(format!(
        "esbuild could not bundle the app's <JsIsland> components ({}). Are the packages in \
         package.json, and was `npm ci` run?\n{}",
        output.status,
        stderr.trim_end()
    )))
}

/// Copy esbuild's output from the scratch folder into the bundle's folder (only what changed,
/// so an unchanged bundle does not recompile the app), and read what was built from what.
fn collect(
    root: &Path,
    out_dir: &Path,
    metafile: &Path,
    found: &[Found],
) -> Result<Option<Bundle>, Error> {
    let text = std::fs::read_to_string(metafile)
        .map_err(|e| Error::new(format!("cannot read {}: {e}", metafile.display())))?;
    let meta: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| Error::new(format!("esbuild's metafile: {e}")))?;
    let bundle_dir = out_dir.join(BUNDLE_DIR);
    std::fs::create_dir_all(&bundle_dir)
        .map_err(|e| Error::new(format!("cannot create {}: {e}", bundle_dir.display())))?;
    let mut files = Vec::new();
    let mut script = None;
    // For the size report: each output's size, the chunks it imports, and what it is the entry of.
    let mut chunks: BTreeMap<String, Chunk> = BTreeMap::new();
    let outputs = meta
        .get("outputs")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| Error::new("esbuild's metafile lists no outputs"))?;
    for (output, details) in outputs {
        let from = root.join(output);
        let Some(name) = from
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            continue;
        };
        let bytes = std::fs::read(&from)
            .map_err(|e| Error::new(format!("cannot read {}: {e}", from.display())))?;
        let path = bundle_dir.join(&name);
        write_if_changed(&path, &bytes)?;
        let url = format!("{URL_PREFIX}{name}");
        if details.get("entryPoint").is_some() && name.starts_with("islands.") {
            script = Some(url.clone());
        }
        chunks.insert(
            name.clone(),
            Chunk {
                bytes: bytes.len() as u64,
                gzip: gzip_len(&bytes),
                entry: details
                    .get("entryPoint")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                imports: details
                    .get("imports")
                    .and_then(serde_json::Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|import| {
                        import.get("kind").and_then(serde_json::Value::as_str)
                            == Some("import-statement")
                    })
                    .filter_map(|import| import.get("path")?.as_str())
                    .filter_map(|path| {
                        Some(Path::new(path).file_name()?.to_string_lossy().into_owned())
                    })
                    .collect(),
            },
        );
        files.push(File {
            url,
            path,
            digest: sha256_hex(&bytes),
        });
    }
    files.sort_by(|a, b| a.url.cmp(&b.url));
    // Files of an earlier bundle would otherwise stay on disk; they are not embedded either way.
    if let Ok(entries) = std::fs::read_dir(&bundle_dir) {
        for entry in entries.flatten() {
            if !files.iter().any(|file| file.path == entry.path()) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let script = script.ok_or_else(|| Error::new("esbuild wrote no entry file"))?;
    let mut inputs: Vec<PathBuf> = meta
        .get("inputs")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flat_map(|inputs| inputs.keys())
        .filter(|input| !input.split('/').any(|part| part == "node_modules"))
        .map(|input| root.join(input))
        .filter(|path| path.is_file())
        .collect();
    for manifest in [
        "package.json",
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "bun.lock",
        "bun.lockb",
    ] {
        let path = root.join(manifest);
        if path.is_file() {
            inputs.push(path);
        }
    }
    inputs.sort();
    inputs.dedup();
    let sizes = sizes(&chunks, found);
    Ok(Some(Bundle {
        files,
        script,
        inputs,
        sizes,
    }))
}

/// One output of esbuild, for the size report.
#[derive(Debug)]
struct Chunk {
    bytes: u64,
    gzip: u64,
    /// The module it was split at: the loader's stdin, a component's file or package, or the
    /// framework.
    entry: Option<String>,
    /// The chunks it imports statically (its own file names).
    imports: Vec<String>,
}

/// Each entry chunk with every chunk it pulls in, named after the components it holds.
fn sizes(chunks: &BTreeMap<String, Chunk>, found: &[Found]) -> Vec<Size> {
    let mut sizes = Vec::new();
    for (file, chunk) in chunks {
        let Some(entry) = &chunk.entry else { continue };
        let mut srcs: Vec<&str> = found
            .iter()
            .filter(|found| holds(entry, &found.spec))
            .map(|found| found.src.as_str())
            .collect();
        srcs.sort_unstable();
        srcs.dedup();
        let package = entry.rsplit_once("node_modules/").map(|(_, path)| path);
        let name = if file.starts_with("islands.") {
            "loader".to_owned()
        } else if !srcs.is_empty() {
            srcs.join(", ")
        } else if package.is_some_and(|path| {
            ["preact/", "react/", "react-dom/", "scheduler/"]
                .iter()
                .any(|framework| path.starts_with(framework))
        }) {
            "framework".to_owned()
        } else {
            entry.clone()
        };
        // The chunk and everything it imports, each counted once.
        let mut seen = std::collections::BTreeSet::new();
        let mut stack = vec![file.clone()];
        let (mut bytes, mut gzip) = (0, 0);
        while let Some(next) = stack.pop() {
            if !seen.insert(next.clone()) {
                continue;
            }
            if let Some(chunk) = chunks.get(&next) {
                bytes += chunk.bytes;
                gzip += chunk.gzip;
                stack.extend(chunk.imports.iter().cloned());
            }
        }
        sizes.push(Size { name, bytes, gzip });
    }
    sizes.sort_by(|a, b| a.name.cmp(&b.name));
    sizes
}

/// Whether esbuild's `entry` path (relative to the app) is the module `spec` imports: the file
/// itself, or a file in the package folder (or subpath, like `preact/hooks`) it names.
fn holds(entry: &str, spec: &Spec) -> bool {
    if spec.is_file() {
        let module = spec.module.trim_start_matches("./");
        entry == module
    } else {
        entry
            .rsplit_once("node_modules/")
            .is_some_and(|(_, path)| path.starts_with(&format!("{}/", spec.module)))
    }
}

fn gzip_len(bytes: &[u8]) -> u64 {
    use std::io::Write as _;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    if encoder.write_all(bytes).is_err() {
        return bytes.len() as u64;
    }
    encoder
        .finish()
        .map_or(bytes.len() as u64, |out| out.len() as u64)
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    if std::fs::read(path).is_ok_and(|existing| existing == bytes) {
        return Ok(());
    }
    std::fs::write(path, bytes)
        .map_err(|e| Error::new(format!("cannot write {}: {e}", path.display())))
}

fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests: panics are failures.

    use super::*;

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn srcs(root: &Path) -> Vec<(String, String)> {
        find(root)
            .unwrap()
            .into_iter()
            .map(|found| (found.src, found.location))
            .collect()
    }

    #[test]
    fn finds_every_js_island_in_app_and_src_with_its_line() {
        let root = tempfile::tempdir().unwrap();
        write(
            root.path(),
            "app/rooms/page.rs",
            r##"use coldforge::prelude::*;

#[page]
async fn page() -> View {
    view! {
        <main>
            <JsIsland src="./js/Chart.jsx:Occupancy" props={vec![1, 2]} load="visible">
                <p>"fallback"</p>
            </JsIsland>
            <div>{ if a > b { view! { <JsIsland class="x" src=r#"recharts:LineChart"# /> } } else { view! {} } }</div>
        </main>
    }
}
"##,
        );
        write(
            root.path(),
            "src/widgets.rs",
            "fn w() -> View { view! { <JsIsland props={P { a: 1 }} src=\"@scope/pkg\" /> } }\n",
        );
        // Not tags: a path, a call, a string, a comment, and attributes merely ending in `src`.
        write(
            root.path(),
            "app/page.rs",
            "use coldforge::JsIsland;\n// <JsIsland src=\"commented\" />\nconst S: &str = \"<JsIsland src='in-a-string' />\";\n\
             fn f() { JsIsland(p); let _: Vec<JsIsland> = v; view! { <JsIsland data-src=\"a\" on:src=\"b\" /> } }\n",
        );
        // Hidden folders and other files are skipped.
        write(
            root.path(),
            "app/.cache/page.rs",
            "view! { <JsIsland src=\"hidden\" /> }",
        );
        write(root.path(), "app/notes.md", "<JsIsland src=\"markdown\" />");
        write(
            root.path(),
            "tests/page.rs",
            "view! { <JsIsland src=\"tests\" /> }",
        );

        assert_eq!(
            srcs(root.path()),
            [
                (
                    "./js/Chart.jsx:Occupancy".to_owned(),
                    "app/rooms/page.rs:7".to_owned()
                ),
                (
                    "recharts:LineChart".to_owned(),
                    "app/rooms/page.rs:10".to_owned()
                ),
                ("@scope/pkg".to_owned(), "src/widgets.rs:1".to_owned()),
            ]
        );
    }

    #[test]
    fn an_invalid_src_fails_naming_where_it_is() {
        let root = tempfile::tempdir().unwrap();
        write(
            root.path(),
            "app/page.rs",
            "\n\nfn p() -> View { view! { <JsIsland src=\"/abs/Chart.jsx\" /> } }",
        );
        let error = find(root.path()).unwrap_err().to_string();
        assert!(
            error.starts_with("app/page.rs:3: a JsIsland's src `/abs/Chart.jsx`"),
            "{error}"
        );
        assert!(error.contains(spec::FORMS), "{error}");
    }

    #[test]
    fn no_js_islands_builds_nothing_and_needs_no_esbuild() {
        let root = tempfile::tempdir().unwrap();
        write(
            root.path(),
            "app/page.rs",
            "fn p() -> View { view! { <p>\"hi\"</p> } }",
        );
        let out = tempfile::tempdir().unwrap();
        let options = Options::default();
        assert_eq!(build(root.path(), out.path(), &options).unwrap(), None);
        assert!(std::fs::read_dir(out.path()).unwrap().next().is_none());
    }

    #[test]
    fn skipping_builds_nothing_even_without_esbuild() {
        let root = tempfile::tempdir().unwrap();
        write(
            root.path(),
            "app/page.rs",
            "fn p() -> View { view! { <JsIsland src=\"x\" /> } }",
        );
        let out = tempfile::tempdir().unwrap();
        let options = Options {
            skip: true,
            ..Options::default()
        };
        assert_eq!(build(root.path(), out.path(), &options).unwrap(), None);
        let error = build(root.path(), out.path(), &Options::default()).unwrap_err();
        assert!(
            error.to_string().contains("esbuild was not found"),
            "{error}"
        );
        assert!(error.to_string().contains("COLDFORGE_SKIP_JS"), "{error}");
    }

    #[test]
    fn the_entry_imports_each_export_once_and_mounts_with_the_framework() {
        let found = |src: &str| Found {
            src: src.to_owned(),
            spec: spec::parse(src).unwrap(),
            location: String::new(),
        };
        let all = [
            found("recharts:LineChart"),
            found("./js/Chart.jsx"),
            found("recharts:LineChart"),
            found("./js/Quote\".jsx:Q"),
        ];
        let preact = entry(&all, Framework::Preact);
        assert!(!preact.contains("__CF_"), "{preact}");
        assert_eq!(
            preact.matches("import(\"recharts\")").count(),
            1,
            "{preact}"
        );
        assert!(preact.contains(
            "\"./js/Chart.jsx\": () => import(\"./js/Chart.jsx\").then((m) => m[\"default\"])"
        ));
        assert!(preact.contains(
            "\"recharts:LineChart\": () => import(\"recharts\").then((m) => m[\"LineChart\"])"
        ));
        // A quote in a path cannot end the string it is written in.
        assert!(preact.contains(r#"import("./js/Quote\".jsx")"#), "{preact}");
        assert!(preact.contains("import(\"preact\")"));
        assert!(!preact.contains("react-dom"));

        let react = entry(&all, Framework::React);
        assert!(react.contains("import(\"react-dom/client\")"));
        assert!(react.contains("createRoot(island)"));
        assert!(!react.contains("import(\"preact\")"));
    }

    #[test]
    fn config_reads_the_js_section() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(config(root.path()).unwrap(), Config::default());
        write(root.path(), "coldforge.toml", "[server]\nport = 3000\n");
        assert_eq!(config(root.path()).unwrap().framework, Framework::Preact);
        write(
            root.path(),
            "coldforge.toml",
            "[js]\nframework = \"react\"\nesbuild = \"tools/esbuild\"\n",
        );
        assert_eq!(
            config(root.path()).unwrap(),
            Config {
                framework: Framework::React,
                esbuild: Some("tools/esbuild".to_owned()),
                budget_kb: None,
            }
        );
        write(root.path(), "coldforge.toml", "[js]\nbudget_kb = 150\n");
        assert_eq!(config(root.path()).unwrap().budget_kb, Some(150));
        for bad in [
            "[js]\nframework = \"vue\"\n",
            "[js]\nesbuild = 3\n",
            "[js]\nbudget_kb = 0\n",
            "[js]\nbudget_kb = \"big\"\n",
            "[js\n",
        ] {
            write(root.path(), "coldforge.toml", bad);
            assert!(config(root.path()).is_err(), "{bad}");
        }
    }

    #[test]
    fn esbuild_is_found_in_order_and_a_wrong_explicit_path_is_an_error() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("app");
        std::fs::create_dir_all(&app).unwrap();
        let nothing = Options::default();

        // On PATH.
        let bin = tempfile::tempdir().unwrap();
        let name = if cfg!(windows) {
            "esbuild.exe"
        } else {
            "esbuild"
        };
        write(bin.path(), name, "");
        let on_path = Options {
            path: Some(bin.path().as_os_str().to_owned()),
            ..Options::default()
        };
        assert_eq!(
            esbuild_binary(&app, &Config::default(), &on_path).unwrap(),
            bin.path().join(name)
        );
        assert!(esbuild_binary(&app, &Config::default(), &nothing).is_err());

        // npm's, in a `node_modules` above the app, wins over PATH.
        let installed = if cfg!(windows) {
            "node_modules/@esbuild/win32-x64/esbuild.exe"
        } else {
            "node_modules/esbuild/bin/esbuild"
        };
        write(root.path(), installed, "");
        assert_eq!(
            esbuild_binary(&app, &Config::default(), &on_path).unwrap(),
            root.path().join(installed)
        );

        // coldforge.toml wins over that, and the environment over both.
        write(&app, "tools/esbuild", "");
        let configured = Config {
            esbuild: Some("tools/esbuild".to_owned()),
            ..Config::default()
        };
        assert_eq!(
            esbuild_binary(&app, &configured, &on_path).unwrap(),
            app.join("tools/esbuild")
        );
        let from_env = Options {
            esbuild_env: Some(root.path().join(installed).into_os_string()),
            ..Options::default()
        };
        assert_eq!(
            esbuild_binary(&app, &configured, &from_env).unwrap(),
            root.path().join(installed)
        );

        let missing = Config {
            esbuild: Some("nope".to_owned()),
            ..Config::default()
        };
        let error = esbuild_binary(&app, &missing, &on_path)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("`[js] esbuild` in coldforge.toml"),
            "{error}"
        );
        let missing = Options {
            esbuild_env: Some("/no/such/esbuild".into()),
            ..Options::default()
        };
        let error = esbuild_binary(&app, &Config::default(), &missing)
            .unwrap_err()
            .to_string();
        assert!(error.contains("COLDFORGE_ESBUILD"), "{error}");
    }

    #[test]
    fn release_builds_are_minified_for_production() {
        let args = |framework, release| {
            esbuild_args(
                Path::new("out"),
                Path::new("out/meta.json"),
                framework,
                release,
            )
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
        };
        let release = args(Framework::Preact, true);
        assert!(release.contains(&"--minify".to_owned()));
        assert!(release.contains(&"--define:process.env.NODE_ENV=\"production\"".to_owned()));
        assert!(release.contains(&"--alias:react=preact/compat".to_owned()));
        let debug = args(Framework::React, false);
        assert!(!debug.contains(&"--minify".to_owned()));
        assert!(debug.contains(&"--define:process.env.NODE_ENV=\"development\"".to_owned()));
        assert!(!debug.iter().any(|arg| arg.contains("alias")));
        assert!(debug.contains(&"--jsx-import-source=react".to_owned()));
    }
}
