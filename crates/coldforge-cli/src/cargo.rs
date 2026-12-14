//! Running `cargo build` for a project and finding the executable it produced.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Debug or release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// `cargo build`: fast to compile, for `coldforge dev`.
    Dev,
    /// `cargo build --release`: for `build` and `start`.
    Release,
}

/// Why a build produced no executable.
#[derive(Debug)]
pub enum BuildError {
    /// Cargo could not be run at all.
    Spawn(String),
    /// The code did not compile. Holds the compiler's messages, without colours.
    Compile(String),
    /// It compiled, but there was no single binary to run.
    NoBinary(String),
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spawn(message) | Self::NoBinary(message) => f.write_str(message),
            Self::Compile(_) => f.write_str("the build failed; see the errors above"),
        }
    }
}

fn cargo() -> std::ffi::OsString {
    std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into())
}

/// Build the project in `project` and return the path of its binary.
///
/// The binary is `bin` when given, else the package's `default-run`, else its only binary.
///
/// The compiler's messages go to this process's stderr as cargo prints them, in colour, and are
/// also kept (without colours) for [`BuildError::Compile`].
///
/// # Errors
///
/// See [`BuildError`].
pub fn build(project: &Path, profile: Profile, bin: Option<&str>) -> Result<PathBuf, BuildError> {
    let manifest = project.join("Cargo.toml");
    let bin = match bin {
        Some(bin) => Some(bin.to_owned()),
        None => default_run(project),
    };
    let mut command = Command::new(cargo());
    // Run from the project so the compiler names files as app/page.rs, not by full path.
    command
        .current_dir(project)
        .arg("build")
        .arg("--manifest-path")
        .arg("Cargo.toml")
        .arg("--message-format=json-render-diagnostics")
        .arg("--color=always")
        // Which optional inputs exist, so the build script runs again when one appears.
        .env(
            coldforge_router::LAYOUT_ENV,
            coldforge_router::layout(project),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if profile == Profile::Release {
        command.arg("--release");
    }
    if let Some(bin) = &bin {
        command.arg("--bin").arg(bin);
    }
    let mut child = command
        .spawn()
        .map_err(|error| BuildError::Spawn(format!("cannot run cargo: {error}")))?;

    // Echo stderr live while keeping a copy. Read stdout (the JSON messages) on this thread.
    let stderr = child.stderr.take();
    let echo = std::thread::spawn(move || {
        let mut kept = String::new();
        if let Some(stderr) = stderr {
            let mut reader = BufReader::new(stderr);
            let mut line = Vec::new();
            while reader
                .read_until(b'\n', &mut line)
                .is_ok_and(|read| read > 0)
            {
                let mut out = std::io::stderr().lock();
                let _ = out.write_all(&line);
                let _ = out.flush();
                kept.push_str(&strip_ansi(&String::from_utf8_lossy(&line)));
                line.clear();
            }
        }
        kept
    });
    let mut messages = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut messages);
    }
    let status = child
        .wait()
        .map_err(|error| BuildError::Spawn(format!("cargo did not finish: {error}")))?;
    let log = echo.join().unwrap_or_default();
    if !status.success() {
        return Err(BuildError::Compile(compile_errors(&log)));
    }
    executable(&messages, &manifest)
}

/// The package's `default-run`, read through `cargo metadata`. `None` when it is not set or
/// cargo cannot say, in which case the build itself reports the problem.
fn default_run(project: &Path) -> Option<String> {
    let output = Command::new(cargo())
        .current_dir(project)
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
            "Cargo.toml",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let metadata = serde_json::from_slice::<serde_json::Value>(&output.stdout).ok()?;
    default_run_in(&metadata, &project.join("Cargo.toml"))
}

/// `default_run` of the package at `manifest`, from `cargo metadata` output.
fn default_run_in(metadata: &serde_json::Value, manifest: &Path) -> Option<String> {
    metadata["packages"].as_array()?.iter().find(|package| {
        package["manifest_path"]
            .as_str()
            .is_some_and(|path| same_file(Path::new(path), manifest))
    })?["default_run"]
        .as_str()
        .map(str::to_owned)
}

fn same_file(a: &Path, b: &Path) -> bool {
    let canonical = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    canonical(a) == canonical(b)
}

/// The binary built for `manifest`, from cargo's JSON messages.
fn executable(messages: &str, manifest: &Path) -> Result<PathBuf, BuildError> {
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    for line in messages.lines() {
        let Ok(message) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if message["reason"] != "compiler-artifact" {
            continue;
        }
        let Some(executable) = message["executable"].as_str() else {
            continue;
        };
        let ours = message["manifest_path"]
            .as_str()
            .is_some_and(|path| same_file(Path::new(path), manifest));
        if ours && !found.iter().any(|(_, path)| path == Path::new(executable)) {
            let name = message["target"]["name"].as_str().unwrap_or("?").to_owned();
            found.push((name, PathBuf::from(executable)));
        }
    }
    match found.as_slice() {
        [(_, one)] => Ok(one.clone()),
        [] => Err(BuildError::NoBinary(format!(
            "{} builds no binary: add src/main.rs that calls coldforge::serve",
            manifest.display()
        ))),
        several => {
            let names: Vec<&str> = several.iter().map(|(name, _)| name.as_str()).collect();
            Err(BuildError::NoBinary(format!(
                "{} builds several binaries ({}); pass --bin <name>, or set `default-run` \
                 under [package] in Cargo.toml, so coldforge knows which one is the server",
                manifest.display(),
                names.join(", ")
            )))
        }
    }
}

/// The part of cargo's output worth showing in the browser: from the first error on.
fn compile_errors(log: &str) -> String {
    let start = log.find("error").unwrap_or(0);
    log.get(start..).unwrap_or(log).trim_end().to_owned()
}

/// `text` without ANSI escape sequences.
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                // Parameters and intermediates, then one final byte in @..~.
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_colours() {
        assert_eq!(
            strip_ansi("\u{1b}[1m\u{1b}[38;5;9merror\u{1b}[0m: oops"),
            "error: oops"
        );
    }

    #[test]
    fn finds_the_projects_binary_only() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
        let manifest = dir.path().join("Cargo.toml");
        std::fs::write(&manifest, "").unwrap_or_else(|error| panic!("{error}"));
        let ours = serde_json::json!({
            "reason": "compiler-artifact",
            "manifest_path": manifest,
            "executable": "/t/debug/app",
        });
        let dependency = serde_json::json!({
            "reason": "compiler-artifact",
            "manifest_path": "/elsewhere/Cargo.toml",
            "executable": "/t/debug/build-script",
        });
        let library = serde_json::json!({
            "reason": "compiler-artifact",
            "manifest_path": manifest,
            "executable": null,
        });
        let messages = format!("{dependency}\n{library}\nnot json\n{ours}\n");
        let found = executable(&messages, &manifest).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(found, PathBuf::from("/t/debug/app"));
        assert!(executable("", &manifest).is_err());
    }

    #[test]
    fn several_binaries_are_listed_by_name() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
        let manifest = dir.path().join("Cargo.toml");
        std::fs::write(&manifest, "").unwrap_or_else(|error| panic!("{error}"));
        let artifact = |name: &str| {
            serde_json::json!({
                "reason": "compiler-artifact",
                "manifest_path": manifest,
                "target": { "name": name },
                "executable": format!("/t/debug/{name}"),
            })
        };
        let messages = format!("{}\n{}\n", artifact("site"), artifact("admin"));
        let error = executable(&messages, &manifest)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(error.contains("(site, admin)"), "{error}");
        assert!(
            error.contains("--bin") && error.contains("default-run"),
            "{error}"
        );
    }

    #[test]
    fn default_run_is_read_from_this_package_only() {
        let dir = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
        let manifest = dir.path().join("Cargo.toml");
        std::fs::write(&manifest, "").unwrap_or_else(|error| panic!("{error}"));
        let metadata = serde_json::json!({ "packages": [
            { "manifest_path": "/elsewhere/Cargo.toml", "default_run": "other" },
            { "manifest_path": manifest, "default_run": "site" },
        ]});
        assert_eq!(
            default_run_in(&metadata, &manifest).as_deref(),
            Some("site")
        );
        let unset = serde_json::json!({ "packages": [
            { "manifest_path": manifest, "default_run": null },
        ]});
        assert_eq!(default_run_in(&unset, &manifest), None);
    }

    #[test]
    fn compile_errors_start_at_the_first_error() {
        let log =
            "   Compiling app v0.1.0\nerror[E0425]: cannot find value `x`\n  --> src/main.rs\n";
        assert_eq!(
            compile_errors(log),
            "error[E0425]: cannot find value `x`\n  --> src/main.rs"
        );
    }
}
