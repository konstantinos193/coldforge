use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use proc_macro2::TokenStream;
use quote::quote;
use sha2::{Digest, Sha256};

use crate::RouterError;

/// The SHA-256 of `bytes` as 64 lowercase hex digits, for content hashes and ETags.
///
/// Written out because digest 0.11 dropped the `LowerHex` impl on its output.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0xf)]));
    }
    out
}

#[doc = "An automatically declared component module under crate::_components."]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentFile {
    #[doc = "Rust module path relative to crate::_components."]
    pub namespace: Vec<String>,
    #[doc = "Absolute source path."]
    pub path: PathBuf,
}

pub(crate) fn components(dir: &Path, display: &str) -> Result<Vec<ComponentFile>, RouterError> {
    let folder = dir.join("_components");
    if !folder.is_dir() {
        return Ok(Vec::new());
    }
    let namespace = display
        .split('/')
        .skip(1)
        .map(identifier)
        .collect::<Result<Vec<_>, _>>()?;
    let mut found = Vec::new();
    collect_components(&folder, &namespace, &mut found)?;
    Ok(found)
}

fn identifier(name: &str) -> Result<String, RouterError> {
    let name = name
        .trim_matches(['[', ']', '(', ')'])
        .trim_start_matches('.')
        .replace('-', "_");
    if syn::parse_str::<syn::Ident>(&name).is_err() {
        return Err(RouterError::new(format!(
            "component namespace `{name}` is not a Rust identifier"
        )));
    }
    Ok(name)
}

fn entries(dir: &Path) -> Result<Vec<PathBuf>, RouterError> {
    let metadata = std::fs::symlink_metadata(dir)
        .map_err(|error| RouterError::new(format!("cannot read {}: {error}", dir.display())))?;
    if metadata.file_type().is_symlink() {
        return Err(RouterError::new(format!(
            "{}: symlinks are not allowed in public/, styles/ or _components/",
            dir.display()
        )));
    }
    let mut entries = std::fs::read_dir(dir)
        .map_err(|e| RouterError::new(format!("cannot read {}: {e}", dir.display())))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| RouterError::new(format!("cannot read {}: {e}", dir.display())))?;
    entries.sort();
    Ok(entries)
}

fn collect_components(
    dir: &Path,
    namespace: &[String],
    found: &mut Vec<ComponentFile>,
) -> Result<(), RouterError> {
    for path in entries(dir)? {
        let meta = std::fs::symlink_metadata(&path).map_err(|e| RouterError::new(e.to_string()))?;
        if meta.file_type().is_symlink() {
            return Err(RouterError::new(format!(
                "{}: symlinks are not supported in _components",
                path.display()
            )));
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return Err(RouterError::new("component filenames must be UTF-8"));
        };
        if name.starts_with('.') {
            continue;
        }
        if meta.is_dir() {
            let mut nested = namespace.to_vec();
            nested.push(identifier(name)?);
            collect_components(&path, &nested, found)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            let mut nested = namespace.to_vec();
            if name != "mod.rs" {
                nested.push(identifier(name.trim_end_matches(".rs"))?);
            }
            found.push(ComponentFile {
                namespace: nested,
                path,
            });
        }
    }
    Ok(())
}

#[derive(Default)]
struct Module {
    source: Option<PathBuf>,
    children: BTreeMap<String, Module>,
}

pub(crate) fn component_modules(files: &[ComponentFile]) -> Result<TokenStream, RouterError> {
    let mut root = Module::default();
    for file in files {
        let mut node = &mut root;
        for part in &file.namespace {
            node = node.children.entry(part.clone()).or_default();
        }
        if let Some(other) = node.source.replace(file.path.clone()) {
            return Err(RouterError::new(format!(
                "component module collision: {} and {}",
                other.display(),
                file.path.display()
            )));
        }
    }
    fn render(node: &Module) -> TokenStream {
        let source = node.source.as_ref().map(|p| {
            let path = p.to_string_lossy();
            quote! { #[path = #path] mod __cf_source; pub use __cf_source::*; }
        });
        let children = node.children.iter().map(|(name, child)| {
            let name = quote::format_ident!("{name}");
            let body = render(child);
            quote! { #[doc = "Automatically imported component module."] pub mod #name { #body } }
        });
        quote! { #source #(#children)* }
    }
    let body = render(&root);
    Ok(
        quote! { #[doc = "Modules discovered in app/**/_components, following the app folder hierarchy."] pub mod _components { #body } },
    )
}

pub(crate) fn assets(public: &Path) -> Result<Vec<TokenStream>, RouterError> {
    let mut files = Vec::new();
    if public.is_dir() {
        collect_assets(public, public, &mut files)?;
    }
    Ok(files)
}

/// The app's stylesheet: every `.css` file under `styles/`, in path order, joined into one file
/// written to `out_dir`. Returns its asset and its URL, `/_cf/styles.<hash>.css`, or `None`
/// without a `styles/` folder or any CSS in it.
///
/// The URL changes whenever the CSS does, so the file is served with a year-long cache.
///
/// A file that imports Tailwind (see [`is_tailwind_entry`]) is compiled by the standalone
/// `tailwindcss` CLI first, and its output takes the file's place in the bundle.
pub(crate) fn stylesheet(
    styles: &Path,
    out_dir: &Path,
    tools: &Tools,
) -> Result<Option<(TokenStream, String)>, RouterError> {
    if !styles.is_dir() {
        return Ok(None);
    }
    let mut files = Vec::new();
    collect_css(styles, &mut files)?;
    if files.is_empty() {
        return Ok(None);
    }
    let mut css = String::new();
    let mut tailwind_runs = 0usize;
    for file in &files {
        let mut text = std::fs::read_to_string(file)
            .map_err(|e| RouterError::new(format!("cannot read {}: {e}", file.display())))?;
        if is_tailwind_entry(&text) {
            let root = styles.parent().unwrap_or(styles);
            let binary = tools.tailwind_binary(root)?;
            let target = out_dir.join(format!("coldforge_tailwind_{tailwind_runs}.css"));
            tailwind_runs += 1;
            run_tailwind(&binary, root, file, &target, tools.minify)?;
            text = std::fs::read_to_string(&target)
                .map_err(|e| RouterError::new(format!("cannot read {}: {e}", target.display())))?;
        }
        let relative = file.strip_prefix(styles).unwrap_or(file);
        let name = relative
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/")
            .replace("*/", "* /");
        css.push_str(&format!("/* styles/{name} */\n"));
        css.push_str(&text);
        if !text.ends_with('\n') {
            css.push('\n');
        }
    }
    let digest = sha256_hex(css.as_bytes());
    let hash = &digest[..16];
    let target = out_dir.join("coldforge_styles.css");
    if std::fs::read_to_string(&target).ok().as_deref() != Some(css.as_str()) {
        std::fs::write(&target, &css)
            .map_err(|e| RouterError::new(format!("cannot write {}: {e}", target.display())))?;
    }
    let url = format!("/_cf/styles.{hash}.css");
    let etag = format!("W/\"{digest}\"");
    let source = target.to_string_lossy();
    let asset = quote! {
        ::coldforge::__private::StaticAsset {
            path: #url,
            bytes: include_bytes!(#source),
            etag: #etag,
            immutable: true,
        }
    };
    Ok(Some((asset, url)))
}

/// What the build needs from outside to compile stylesheets, read once from the environment so
/// tests can set it without touching the process.
#[derive(Clone, Debug, Default)]
pub(crate) struct Tools {
    /// `COLDFORGE_TAILWIND`: the path of the Tailwind CLI, which wins over everything else.
    pub tailwind_env: Option<OsString>,
    /// `PATH`, searched for `tailwindcss` last.
    pub path: Option<OsString>,
    /// Minify Tailwind's output (release builds).
    pub minify: bool,
}

impl Tools {
    /// Read the settings from the build script's environment.
    pub(crate) fn from_env() -> Self {
        Self {
            tailwind_env: std::env::var_os("COLDFORGE_TAILWIND").filter(|v| !v.is_empty()),
            path: std::env::var_os("PATH"),
            minify: std::env::var_os("PROFILE").is_some_and(|profile| profile == "release"),
        }
    }

    /// The Tailwind CLI to run for the project at `root`: `COLDFORGE_TAILWIND`, then
    /// `[styles] tailwind` in `coldforge.toml`, then `tailwindcss` on `PATH`.
    ///
    /// A path that is set but does not exist is an error, not a reason to look further.
    pub(crate) fn tailwind_binary(&self, root: &Path) -> Result<PathBuf, RouterError> {
        let explicit = match &self.tailwind_env {
            Some(value) => Some((PathBuf::from(value), "COLDFORGE_TAILWIND".to_string())),
            None => configured_tailwind(root)?.map(|path| {
                (
                    root.join(path),
                    "`[styles] tailwind` in coldforge.toml".to_string(),
                )
            }),
        };
        if let Some((path, origin)) = explicit {
            if path.is_file() {
                return Ok(path);
            }
            return Err(RouterError::new(format!(
                "{origin} points at {}, which is not a file",
                path.display()
            )));
        }
        if let Some(found) = self.path.as_deref().and_then(find_on_path) {
            return Ok(found);
        }
        Err(RouterError::new(
            "styles/ has a Tailwind stylesheet, but the standalone Tailwind CLI was not found. \
             Download `tailwindcss` for your platform from \
             https://github.com/tailwindlabs/tailwindcss/releases and either put it on PATH, \
             set COLDFORGE_TAILWIND to its path, or set `tailwind = \"path/to/tailwindcss\"` \
             under `[styles]` in coldforge.toml. Coldforge never downloads it.",
        ))
    }
}

/// `[styles] tailwind` from `coldforge.toml` in `root`, if the file and the key exist.
fn configured_tailwind(root: &Path) -> Result<Option<String>, RouterError> {
    let file = root.join("coldforge.toml");
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(RouterError::new(format!(
                "cannot read {}: {e}",
                file.display()
            )));
        }
    };
    let table: toml::Table = text
        .parse()
        .map_err(|e| RouterError::new(format!("{}: {e}", file.display())))?;
    match table
        .get("styles")
        .and_then(|styles| styles.get("tailwind"))
    {
        None => Ok(None),
        Some(toml::Value::String(path)) if !path.is_empty() => Ok(Some(path.clone())),
        Some(_) => Err(RouterError::new(format!(
            "{}: `[styles] tailwind` must be a path as a string",
            file.display()
        ))),
    }
}

/// The first `tailwindcss` (or `tailwindcss.exe` on Windows) file in a `PATH` directory.
fn find_on_path(path: &std::ffi::OsStr) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["tailwindcss.exe", "tailwindcss"]
    } else {
        &["tailwindcss"]
    };
    std::env::split_paths(path)
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|candidate| candidate.is_file())
}

/// Whether a stylesheet is a Tailwind entry: it imports Tailwind (`@import "tailwindcss"` or
/// `@import "tailwindcss/utilities"`, v4) or uses a v3 directive (`@tailwind base;`).
pub(crate) fn is_tailwind_entry(css: &str) -> bool {
    css.lines().any(|line| {
        let line = line.trim_start();
        if let Some(rest) = line.strip_prefix("@import") {
            let rest = rest.trim_start();
            let rest = rest.strip_prefix("url(").unwrap_or(rest).trim_start();
            return rest
                .strip_prefix(['"', '\''])
                .and_then(|name| name.strip_prefix("tailwindcss"))
                .is_some_and(|after| after.starts_with(['"', '\'', '/']));
        }
        line.strip_prefix("@tailwind")
            .is_some_and(|rest| rest.starts_with(char::is_whitespace))
    })
}

/// Whether any stylesheet under `styles` is a Tailwind entry.
pub(crate) fn uses_tailwind(styles: &Path) -> bool {
    let mut files = Vec::new();
    if !styles.is_dir() || collect_css(styles, &mut files).is_err() {
        return false;
    }
    files
        .iter()
        .filter_map(|file| std::fs::read_to_string(file).ok())
        .any(|text| is_tailwind_entry(&text))
}

/// Run the Tailwind CLI on `input` from the project `root` (so Tailwind v4 scans `app/` and
/// the rest of the project for classes) and write the CSS to `output`.
///
/// The binary is started directly with arguments, never through a shell.
fn run_tailwind(
    binary: &Path,
    root: &Path,
    input: &Path,
    output: &Path,
    minify: bool,
) -> Result<(), RouterError> {
    let mut command = std::process::Command::new(binary);
    command
        .current_dir(root)
        .arg("--input")
        .arg(input)
        .arg("--output")
        .arg(output);
    if minify {
        command.arg("--minify");
    }
    let result = command
        .output()
        .map_err(|e| RouterError::new(format!("cannot run {}: {e}", binary.display())))?;
    if !result.status.success() {
        return Err(RouterError::new(format!(
            "{} failed on {} ({}):\n{}",
            binary.display(),
            input.display(),
            result.status,
            String::from_utf8_lossy(&result.stderr).trim_end()
        )));
    }
    Ok(())
}

fn collect_css(dir: &Path, found: &mut Vec<PathBuf>) -> Result<(), RouterError> {
    for path in entries(dir)? {
        let meta = std::fs::symlink_metadata(&path).map_err(|e| RouterError::new(e.to_string()))?;
        if meta.file_type().is_symlink() {
            return Err(RouterError::new(format!(
                "{}: symlinks are not allowed in styles/",
                path.display()
            )));
        }
        let hidden = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_none_or(|name| name.starts_with('.'));
        if hidden {
            continue;
        }
        if meta.is_dir() {
            collect_css(&path, found)?;
        } else if path.extension().is_some_and(|ext| ext == "css") {
            found.push(path);
        }
    }
    Ok(())
}

/// What a file in `public/` looks like if it should never be served: a secret, a key, a
/// database, a backup or a repository. These are the names scanners ask for most (`/.env`,
/// `/.git/config`, `/backup.sql`, `/wp-config.php.bak`, `/id_rsa`), so one left in `public/` by
/// mistake would be found within hours. `None` for anything else.
pub(crate) fn secret_kind(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    let exact: &[(&str, &str)] = &[
        (".git", "a Git repository"),
        (".svn", "a Subversion repository"),
        (".hg", "a Mercurial repository"),
        (".ssh", "SSH keys"),
        (".aws", "cloud credentials"),
        (".docker", "Docker credentials"),
        (".npmrc", "a package registry token"),
        (".pypirc", "a package registry token"),
        (".netrc", "saved passwords"),
        (".htpasswd", "password hashes"),
        (".git-credentials", "saved passwords"),
        ("credentials.json", "credentials"),
        ("id_rsa", "a private SSH key"),
        ("id_dsa", "a private SSH key"),
        ("id_ecdsa", "a private SSH key"),
        ("id_ed25519", "a private SSH key"),
    ];
    if let Some((_, kind)) = exact.iter().find(|(secret, _)| lower == *secret) {
        return Some(kind);
    }
    if lower == ".env" || lower.starts_with(".env.") || lower.ends_with(".env") {
        return Some("environment secrets");
    }
    if lower.ends_with('~') {
        return Some("an editor backup");
    }
    let extension = lower.rsplit_once('.').map(|(_, extension)| extension)?;
    let kind = match extension {
        "pem" | "key" | "p12" | "pfx" | "jks" | "keystore" | "ppk" | "kdbx" | "ovpn" => {
            "a private key or credential store"
        }
        "sql" | "sqlite" | "sqlite3" | "db" | "dump" | "mdb" => "a database or a dump of one",
        "bak" | "old" | "orig" | "save" | "swp" | "swo" => "a backup or editor file",
        _ => return None,
    };
    Some(kind)
}

fn collect_assets(
    root: &Path,
    dir: &Path,
    found: &mut Vec<TokenStream>,
) -> Result<(), RouterError> {
    for path in entries(dir)? {
        let meta = std::fs::symlink_metadata(&path).map_err(|e| RouterError::new(e.to_string()))?;
        if meta.file_type().is_symlink() {
            return Err(RouterError::new(format!(
                "{}: symlinks are not allowed in public/",
                path.display()
            )));
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| RouterError::new("public filenames must be UTF-8"))?;
        if let Some(kind) = secret_kind(name) {
            return Err(RouterError::new(format!(
                "{}: this looks like {kind}, and everything in public/ is served to anyone who \
                 asks. Move it out of public/ (scanners request names like this all day).",
                path.display()
            )));
        }
        // `/.well-known/` holds `security.txt` and the like; other hidden files are skipped.
        let well_known = name == ".well-known" && dir == root && meta.is_dir();
        if name.starts_with('.') && !well_known {
            continue;
        }
        if dir == root && name == "_cf" {
            return Err(RouterError::new(format!(
                "{}: /_cf is reserved for Coldforge endpoints and assets",
                path.display()
            )));
        }
        if meta.is_dir() {
            collect_assets(root, &path, found)?;
        } else if meta.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|e| RouterError::new(e.to_string()))?;
            let url = format!("/{}", relative.to_string_lossy().replace('\\', "/"));
            let bytes = std::fs::read(&path)
                .map_err(|e| RouterError::new(format!("cannot read {}: {e}", path.display())))?;
            let etag = format!("W/\"{}\"", sha256_hex(&bytes));
            let source = path.to_string_lossy();
            found.push(quote! { ::coldforge::__private::StaticAsset { path: #url, bytes: include_bytes!(#source), etag: #etag, immutable: false } });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests: panics are failures.

    #[test]
    fn sha256_hex_is_lowercase_hex_of_the_digest() {
        // FIPS 180-2, appendix B.1.
        assert_eq!(
            super::sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    use super::*;

    fn write(root: &Path, file: &str, contents: &str) {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    #[test]
    fn public_assets_cannot_use_the_framework_namespace() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "_cf/health", "something else");
        let error = assets(root.path()).unwrap_err();
        assert!(error.to_string().contains("/_cf is reserved"));
    }

    #[test]
    fn styles_are_joined_in_path_order_under_a_content_hash() {
        let root = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let styles = root.path().join("styles");
        write(&styles, "b.css", "b {}");
        write(&styles, "a.css", "a {}\n");
        write(&styles, "pages/rooms.css", "rooms {}");
        write(&styles, ".draft.css", "draft {}");
        write(&styles, "notes.txt", "not css");

        let (_, url) = stylesheet(&styles, out.path(), &Tools::default())
            .unwrap()
            .unwrap();
        assert!(
            url.starts_with("/_cf/styles.") && url.ends_with(".css"),
            "{url}"
        );
        assert_eq!(url.len(), "/_cf/styles.".len() + 16 + ".css".len());
        let css = std::fs::read_to_string(out.path().join("coldforge_styles.css")).unwrap();
        assert_eq!(
            css,
            "/* styles/a.css */\na {}\n/* styles/b.css */\nb {}\n\
             /* styles/pages/rooms.css */\nrooms {}\n"
        );

        // Same CSS, same URL; any change, a new one.
        let (_, again) = stylesheet(&styles, out.path(), &Tools::default())
            .unwrap()
            .unwrap();
        assert_eq!(again, url);
        write(&styles, "b.css", "b { color: red }");
        let (_, changed) = stylesheet(&styles, out.path(), &Tools::default())
            .unwrap()
            .unwrap();
        assert_ne!(changed, url);
    }

    #[test]
    fn no_styles_folder_or_no_css_means_no_stylesheet() {
        let root = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let styles = root.path().join("styles");
        assert!(
            stylesheet(&styles, out.path(), &Tools::default())
                .unwrap()
                .is_none()
        );
        write(&styles, "readme.md", "# styles");
        assert!(
            stylesheet(&styles, out.path(), &Tools::default())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn tailwind_entries_are_found_by_their_import_or_directive() {
        assert!(is_tailwind_entry("@import \"tailwindcss\";\n"));
        assert!(is_tailwind_entry(
            "a {}\n  @import 'tailwindcss/utilities';"
        ));
        assert!(is_tailwind_entry("@import url(\"tailwindcss\");"));
        assert!(is_tailwind_entry("@tailwind base;\n@tailwind utilities;"));
        assert!(!is_tailwind_entry("@import \"reset.css\";"));
        assert!(!is_tailwind_entry("@import \"tailwindcss-forms.css\";"));
        assert!(!is_tailwind_entry("/* @import \"tailwindcss\" */ a {}"));
        assert!(!is_tailwind_entry(".tailwind { color: red }"));
        assert!(!is_tailwind_entry("@tailwindish x;"));
    }

    fn fake_cli(dir: &Path) -> PathBuf {
        // Writes its arguments and its working directory into the output file.
        let file = dir.join(if cfg!(windows) {
            "tailwindcss.bat"
        } else {
            "tailwindcss"
        });
        let script = if cfg!(windows) {
            "@echo off\r\n:loop\r\nif \"%1\"==\"--output\" set out=%2\r\nshift\r\n\
             if not \"%1\"==\"\" goto loop\r\necho .fake{color:red} > \"%out%\"\r\n"
        } else {
            "#!/bin/sh\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = --output ]; then out=$2; fi\n  \
             args=\"$args $1\"\n  shift\ndone\necho \".fake{color:red} /*$args*/\" > \"$out\"\n"
        };
        std::fs::write(&file, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        file
    }

    #[test]
    fn tailwind_output_replaces_its_entry_in_the_bundle() {
        let root = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let cli = fake_cli(root.path());
        let styles = root.path().join("styles");
        write(&styles, "00-reset.css", "reset {}");
        write(&styles, "10-app.css", "@import \"tailwindcss\";\n.mine {}");
        let tools = Tools {
            tailwind_env: Some(cli.into_os_string()),
            path: None,
            minify: true,
        };
        let (_, url) = stylesheet(&styles, out.path(), &tools).unwrap().unwrap();
        assert!(url.starts_with("/_cf/styles."));
        let css = std::fs::read_to_string(out.path().join("coldforge_styles.css")).unwrap();
        assert!(css.contains("reset {}"), "{css}");
        assert!(
            css.contains("/* styles/10-app.css */\n.fake{color:red}"),
            "{css}"
        );
        assert!(!css.contains("@import"), "{css}");
        assert!(!css.contains(".mine"), "{css}");
        #[cfg(unix)]
        assert!(css.contains("--minify"), "{css}");
    }

    #[test]
    fn a_failing_tailwind_cli_fails_the_build_with_its_output() {
        let root = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let styles = root.path().join("styles");
        write(&styles, "app.css", "@tailwind base;");
        let cli = root
            .path()
            .join(if cfg!(windows) { "bad.bat" } else { "bad" });
        let script = if cfg!(windows) {
            "@echo off\r\necho boom 1>&2\r\nexit /b 3\r\n"
        } else {
            "#!/bin/sh\necho boom >&2\nexit 3\n"
        };
        std::fs::write(&cli, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let tools = Tools {
            tailwind_env: Some(cli.into_os_string()),
            ..Tools::default()
        };
        let error = stylesheet(&styles, out.path(), &tools).unwrap_err();
        assert!(error.to_string().contains("boom"), "{error}");
    }

    #[test]
    fn without_a_tailwind_entry_no_binary_is_needed() {
        let root = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let styles = root.path().join("styles");
        write(&styles, "app.css", "a {}");
        write(root.path(), "coldforge.toml", "this is not toml");
        assert!(
            stylesheet(&styles, out.path(), &Tools::default())
                .unwrap()
                .is_some()
        );
        assert!(!uses_tailwind(&styles));
        write(&styles, "tw.css", "@import \"tailwindcss\";");
        assert!(uses_tailwind(&styles));
    }

    #[test]
    fn the_binary_comes_from_env_then_config_then_path() {
        let root = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let on_path = bin.path().join(if cfg!(windows) {
            "tailwindcss.exe"
        } else {
            "tailwindcss"
        });
        std::fs::write(&on_path, "x").unwrap();
        let by_config = root.path().join("tools/tw");
        write(root.path(), "tools/tw", "x");
        let by_env = root.path().join("env-tw");
        std::fs::write(&by_env, "x").unwrap();
        let path = std::env::join_paths([bin.path()]).unwrap();

        let mut tools = Tools {
            tailwind_env: None,
            path: Some(path),
            minify: false,
        };
        assert_eq!(tools.tailwind_binary(root.path()).unwrap(), on_path);

        write(
            root.path(),
            "coldforge.toml",
            "[styles]\ntailwind = \"tools/tw\"\n",
        );
        assert_eq!(tools.tailwind_binary(root.path()).unwrap(), by_config);

        tools.tailwind_env = Some(by_env.clone().into_os_string());
        assert_eq!(tools.tailwind_binary(root.path()).unwrap(), by_env);

        // An explicit path that is missing is an error, not a fallback to PATH.
        tools.tailwind_env = Some(root.path().join("missing").into_os_string());
        let error = tools.tailwind_binary(root.path()).unwrap_err();
        assert!(error.to_string().contains("COLDFORGE_TAILWIND"), "{error}");
    }

    #[test]
    fn a_missing_binary_says_where_to_get_it() {
        let root = tempfile::tempdir().unwrap();
        let tools = Tools::default();
        let error = tools.tailwind_binary(root.path()).unwrap_err().to_string();
        assert!(error.contains("github.com/tailwindlabs/tailwindcss/releases"));
        assert!(error.contains("COLDFORGE_TAILWIND"));
        assert!(error.contains("coldforge.toml"));
    }

    #[test]
    fn a_badly_typed_config_key_is_an_error() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "coldforge.toml", "[styles]\ntailwind = 3\n");
        let error = Tools::default().tailwind_binary(root.path()).unwrap_err();
        assert!(error.to_string().contains("must be a path"), "{error}");
    }
}
