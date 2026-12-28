//! The coldforge command line: new, dev, build, start, routes.

mod cargo;
mod dev;
mod hot;
mod new;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::cargo::Profile;

const USAGE: &str = "\
Usage: coldforge <command> [arguments]

Commands:
  new <path> [--islands] [--js] [--db sqlite|postgres [--auth]] [--git | --coldforge-path <dir>]
                                       Create a project. It depends on Coldforge from crates.io,
                                       at this command's version; with --git, on the GitHub
                                       repository; with --coldforge-path, on a local checkout's
                                       crates/coldforge folder. --islands adds an islands/
                                       crate with a counter that runs in the browser, and --js
                                       a package.json with Preact and esbuild and a component
                                       mounted with <JsIsland>. With --db, the project also
                                       has sqlx, a migrations/ folder and the connection pool
                                       in application state, and with --auth pages to sign up,
                                       sign in and reset a password.
  dev [dir] [--bin <name>]             Run the app, rebuild when a file changes, and reload the
                                       browser.
  build [dir] [--bin <name>] [--prerender <out>]
                                       Build the release binary, with every asset inside.
                                       --prerender also writes the static pages and files to
                                       <out>, for a CDN.
  start [dir] [--bin <name>]           Build the release binary, then run it.
  routes [dir]                         Print the pages, handlers and actions found in app/.

[dir] is the project folder, by default the current one. The app listens on HOST:PORT, by
default 127.0.0.1:3000. With several binaries, --bin names the server; without it, the
package's `default-run` does. Run `coldforge <command> --help` for one command.";

const NEW_USAGE: &str =
    "Usage: coldforge new <path> [--islands] [--js] [--db sqlite|postgres [--auth]] [--git | --coldforge-path <dir>]

Create a project in <path>, named after its last folder. It depends on Coldforge from
crates.io at this command's version; with --git, on the GitHub repository; with
--coldforge-path, on a local checkout's crates/coldforge folder (not both).
  --islands     add an islands/ crate with a counter that runs in the browser
  --js          add a package.json (Preact, esbuild) and a component mounted with <JsIsland>
  --db <name>   add sqlx, a migrations/ folder and the connection pool in application state;
                <name> is sqlite or postgres
  --auth        add accounts kept in that database: sign up with a confirmed email address, sign
                in and out, reset a password, and a folder only for people signed in";

const DEV_USAGE: &str = "Usage: coldforge dev [dir] [--bin <name>]

Run the app in [dir] (by default the current folder), rebuild when a file changes, and reload
the browser. --bin names the server binary when the package has several.";

const BUILD_USAGE: &str = "Usage: coldforge build [dir] [--bin <name>] [--prerender <out>]

Build the release binary of the app in [dir], with every asset inside. --bin names the server
binary when the package has several. --prerender runs it once to render the static pages
(#[page(static)], and the URLs a static page's params lists) and write them to <out> as HTML
files, with every embedded file, for a CDN or any static host.";

const START_USAGE: &str = "Usage: coldforge start [dir] [--bin <name>]

Build the release binary of the app in [dir], then run it. --bin names the server binary when
the package has several.";

const ROUTES_USAGE: &str = "Usage: coldforge routes [dir]

Print the pages, handlers and actions found in [dir]/app, by default ./app.";

fn run(args: impl IntoIterator<Item = OsString>) -> Result<ExitCode, String> {
    let mut args = args.into_iter();
    let Some(command) = args.next() else {
        println!("coldforge {}\n\n{USAGE}", env!("CARGO_PKG_VERSION"));
        return Ok(ExitCode::SUCCESS);
    };
    let rest: Vec<OsString> = args.collect();
    let command = command.to_string_lossy();
    let usage = match command.as_ref() {
        "new" => Some(NEW_USAGE),
        "dev" => Some(DEV_USAGE),
        "build" => Some(BUILD_USAGE),
        "start" => Some(START_USAGE),
        "routes" => Some(ROUTES_USAGE),
        _ => None,
    };
    if let Some(usage) = usage
        && rest.iter().any(|arg| arg == "--help" || arg == "-h")
    {
        println!("{usage}");
        return Ok(ExitCode::SUCCESS);
    }
    match command.as_ref() {
        "--version" | "-V" => {
            println!("coldforge {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        "--help" | "-h" | "help" => {
            println!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        "new" => new_project(&rest),
        "dev" => {
            let target = target(&rest, DEV_USAGE)?;
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .map_err(|error| format!("cannot start the async runtime: {error}"))?;
            runtime.block_on(dev::run(&target.dir, target.bin.as_deref()))?;
            Ok(ExitCode::SUCCESS)
        }
        "build" => {
            let (rest, prerender) = prerender_dir(&rest, BUILD_USAGE)?;
            let target = target(&rest, BUILD_USAGE)?;
            let project = absolute(&target.dir)?;
            let (executable, sizes) =
                cargo::build_with_sizes(&project, Profile::Release, target.bin.as_deref())
                    .map_err(|error| error.to_string())?;
            if !sizes.is_empty() {
                // What each npm component costs a page that shows it, shared chunks included.
                print!("{}", cargo::sizes_table(&sizes));
            }
            println!("coldforge: built {}", executable.display());
            if let Some(out) = prerender {
                let out = if out.is_absolute() {
                    out
                } else {
                    std::env::current_dir()
                        .map_err(|error| format!("cannot read the current folder: {error}"))?
                        .join(out)
                };
                let status = std::process::Command::new(&executable)
                    .current_dir(&project)
                    .env("COLDFORGE_PRERENDER", &out)
                    .status()
                    .map_err(|error| format!("cannot run {}: {error}", executable.display()))?;
                if !status.success() {
                    return Err(format!("prerendering into {} failed", out.display()));
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        "start" => {
            let target = target(&rest, START_USAGE)?;
            let project = absolute(&target.dir)?;
            let executable = release(&project, target.bin.as_deref())?;
            let status = std::process::Command::new(&executable)
                .current_dir(&project)
                .status()
                .map_err(|error| format!("cannot run {}: {error}", executable.display()))?;
            Ok(status
                .code()
                .and_then(|code| u8::try_from(code).ok())
                .map_or(ExitCode::FAILURE, ExitCode::from))
        }
        "routes" => {
            let project = match rest.as_slice() {
                [] => PathBuf::from("."),
                [dir] if !dir.to_string_lossy().starts_with('-') => PathBuf::from(dir),
                _ => return Err(ROUTES_USAGE.to_owned()),
            };
            let app =
                coldforge_router::scan(&project.join("app")).map_err(|error| error.to_string())?;
            print!("{}", app.route_table());
            Ok(ExitCode::SUCCESS)
        }
        other => Err(format!("unknown command `{other}`; run `coldforge --help`")),
    }
}

/// Take `--prerender <out>` out of `build`'s arguments.
fn prerender_dir(
    args: &[OsString],
    usage: &str,
) -> Result<(Vec<OsString>, Option<PathBuf>), String> {
    let mut rest = Vec::new();
    let mut out = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--prerender" {
            let dir = args
                .next()
                .filter(|dir| !dir.to_string_lossy().starts_with('-'));
            match (dir, &out) {
                (Some(dir), None) => out = Some(PathBuf::from(dir)),
                _ => return Err(usage.to_owned()),
            }
        } else {
            rest.push(arg.clone());
        }
    }
    Ok((rest, out))
}

/// The arguments of `dev`, `build` and `start`: the project folder and the binary to run.
#[derive(Debug, PartialEq, Eq)]
struct Target {
    dir: PathBuf,
    bin: Option<String>,
}

/// Parse `[dir] [--bin <name>]`, in either order. `usage` is the error for anything else.
fn target(args: &[OsString], usage: &str) -> Result<Target, String> {
    let mut dir = None;
    let mut bin = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        if text == "--bin" && bin.is_none() {
            let name = args.next().map(|name| name.to_string_lossy().into_owned());
            bin = Some(name.filter(|name| !name.starts_with('-')).ok_or(usage)?);
        } else if dir.is_none() && !text.starts_with('-') {
            dir = Some(PathBuf::from(arg));
        } else {
            return Err(usage.to_owned());
        }
    }
    Ok(Target {
        dir: dir.unwrap_or_else(|| PathBuf::from(".")),
        bin,
    })
}

/// `path` made absolute, without the `\\?\` prefix Windows adds to canonical paths. Tools such
/// as the MSVC linker cannot open those, so a build run from one fails.
///
/// # Errors
///
/// When the path does not exist.
pub fn absolute(path: &Path) -> Result<PathBuf, String> {
    let canonical = std::fs::canonicalize(path)
        .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
    Ok(without_verbatim_prefix(canonical))
}

fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        // Only plain drive paths such as C:\x; \\?\UNC\ and device paths need the prefix.
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

fn release(project: &Path, bin: Option<&str>) -> Result<PathBuf, String> {
    cargo::build(project, Profile::Release, bin).map_err(|error| error.to_string())
}

fn new_project(args: &[OsString]) -> Result<ExitCode, String> {
    const USAGE: &str = "Usage: coldforge new <path> [--islands] [--js] [--db sqlite|postgres [--auth]] [--git | --coldforge-path <dir>]";
    const BOTH: &str = "--git and --coldforge-path each choose where Coldforge comes from; \
                        pass only one of them, once";
    let mut path = None;
    let mut source = None;
    let mut template = new::Template::Basic;
    let mut database = None;
    let mut js = false;
    let mut auth = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--islands" {
            template = new::Template::Islands;
        } else if arg == "--js" {
            js = true;
        } else if arg == "--auth" {
            auth = true;
        } else if arg == "--git" {
            if source.replace(new::Source::Git).is_some() {
                return Err(BOTH.to_owned());
            }
        } else if arg == "--coldforge-path" {
            let dir = args.next().ok_or(USAGE)?;
            if source
                .replace(new::Source::Path(PathBuf::from(dir)))
                .is_some()
            {
                return Err(BOTH.to_owned());
            }
        } else if arg == "--db" {
            let name = args.next().ok_or(USAGE)?;
            database = Some(new::Database::parse(&name.to_string_lossy())?);
        } else if path.is_none() && !arg.to_string_lossy().starts_with('-') {
            path = Some(PathBuf::from(arg));
        } else {
            return Err(USAGE.to_owned());
        }
    }
    let path = path.ok_or(USAGE)?;
    let source = source.unwrap_or(new::Source::Registry);
    new::create(&path, &source, template, database, auth, js)?;
    let wasm = match template {
        new::Template::Basic => "",
        new::Template::Islands => {
            "  rustup target add wasm32-unknown-unknown   # once, for islands\n"
        }
    };
    let npm = if js {
        "  npm install                                # the npm packages, once\n"
    } else {
        ""
    };
    println!(
        "Created {}. Next:\n\n  cd {}\n{wasm}{npm}  coldforge dev\n\nThen open http://127.0.0.1:3000",
        path.display(),
        path.display()
    );
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match run(std::env::args_os().skip(1)) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_takes_a_prerender_folder() {
        let args = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        let (rest, out) = prerender_dir(
            &args(&["app", "--prerender", "dist", "--bin", "web"]),
            "usage",
        )
        .unwrap();
        assert_eq!(rest, args(&["app", "--bin", "web"]));
        assert_eq!(out, Some(PathBuf::from("dist")));
        assert_eq!(prerender_dir(&args(&["app"]), "usage").unwrap().1, None);
        for bad in [
            &["--prerender"][..],
            &["--prerender", "--bin"],
            &["--prerender", "a", "--prerender", "b"],
        ] {
            assert_eq!(prerender_dir(&args(bad), "usage").unwrap_err(), "usage");
        }
    }

    #[test]
    fn verbatim_drive_paths_lose_their_prefix() {
        assert_eq!(
            without_verbatim_prefix(PathBuf::from(r"\\?\C:\work\app")),
            PathBuf::from(r"C:\work\app")
        );
        assert_eq!(
            without_verbatim_prefix(PathBuf::from(r"\\?\UNC\server\share")),
            PathBuf::from(r"\\?\UNC\server\share")
        );
        assert_eq!(
            without_verbatim_prefix(PathBuf::from("/home/me/app")),
            PathBuf::from("/home/me/app")
        );
    }

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn targets_take_a_folder_and_a_binary_in_either_order() {
        assert_eq!(
            target(&args(&[]), "usage"),
            Ok(Target {
                dir: PathBuf::from("."),
                bin: None
            })
        );
        let both = Ok(Target {
            dir: PathBuf::from("site"),
            bin: Some("server".to_owned()),
        });
        assert_eq!(target(&args(&["site", "--bin", "server"]), "usage"), both);
        assert_eq!(target(&args(&["--bin", "server", "site"]), "usage"), both);
        for bad in [
            &["--bin"][..],
            &["--bin", "--release"],
            &["a", "b"],
            &["--bin", "x", "--bin", "y"],
            &["--release"],
        ] {
            assert_eq!(
                target(&args(bad), "usage"),
                Err("usage".to_owned()),
                "{bad:?}"
            );
        }
    }
}
