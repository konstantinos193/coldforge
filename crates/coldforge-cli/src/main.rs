//! The coldforge command line: new, dev, build, start, routes.

mod cargo;
mod dev;
mod new;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::cargo::Profile;

const USAGE: &str = "\
Usage: coldforge <command> [arguments]

Commands:
  new <path> [--islands] [--db sqlite] [--git | --coldforge-path <dir>]
                                       Create a project. It depends on Coldforge from crates.io,
                                       at this command's version; with --git, on the GitHub
                                       repository; with --coldforge-path, on a local checkout's
                                       crates/coldforge folder. --islands adds an islands/
                                       crate with a counter that runs in the browser. With
                                       --db sqlite, the project also has sqlx, a migrations/
                                       folder and the connection pool in application state.
  dev [dir]                            Run the app, rebuild when a file changes, and reload the
                                       browser.
  build [dir]                          Build the release binary, with every asset inside.
  start [dir]                          Build the release binary, then run it.
  routes [dir]                         Print the pages, handlers and actions found in app/.

[dir] is the project folder, by default the current one. The app listens on HOST:PORT, by
default 127.0.0.1:3000.";

fn run(args: impl IntoIterator<Item = OsString>) -> Result<ExitCode, String> {
    let mut args = args.into_iter();
    let Some(command) = args.next() else {
        println!("coldforge {}\n\n{USAGE}", env!("CARGO_PKG_VERSION"));
        return Ok(ExitCode::SUCCESS);
    };
    let rest: Vec<OsString> = args.collect();
    match command.to_string_lossy().as_ref() {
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
            let project = project_dir(&rest, "dev")?;
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .map_err(|error| format!("cannot start the async runtime: {error}"))?;
            runtime.block_on(dev::run(&project))?;
            Ok(ExitCode::SUCCESS)
        }
        "build" => {
            let project = absolute(&project_dir(&rest, "build")?)?;
            let executable = release(&project)?;
            println!("coldforge: built {}", executable.display());
            Ok(ExitCode::SUCCESS)
        }
        "start" => {
            let project = absolute(&project_dir(&rest, "start")?)?;
            let executable = release(&project)?;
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
            let project = project_dir(&rest, "routes")?;
            let app =
                coldforge_router::scan(&project.join("app")).map_err(|error| error.to_string())?;
            print!("{}", app.route_table());
            Ok(ExitCode::SUCCESS)
        }
        other => Err(format!("unknown command `{other}`; run `coldforge --help`")),
    }
}

/// The optional project folder argument of `dev`, `build`, `start` and `routes`.
fn project_dir(args: &[OsString], command: &str) -> Result<PathBuf, String> {
    match args {
        [] => Ok(PathBuf::from(".")),
        [dir] => Ok(PathBuf::from(dir)),
        _ => Err(format!("Usage: coldforge {command} [dir]")),
    }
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

fn release(project: &Path) -> Result<PathBuf, String> {
    cargo::build(project, Profile::Release).map_err(|error| error.to_string())
}

fn new_project(args: &[OsString]) -> Result<ExitCode, String> {
    const USAGE: &str =
        "Usage: coldforge new <path> [--islands] [--db sqlite] [--git | --coldforge-path <dir>]";
    let mut path = None;
    let mut source = new::Source::Registry;
    let mut template = new::Template::Basic;
    let mut database = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--islands" {
            template = new::Template::Islands;
        } else if arg == "--git" {
            source = new::Source::Git;
        } else if arg == "--coldforge-path" {
            let dir = args.next().ok_or(USAGE)?;
            source = new::Source::Path(PathBuf::from(dir));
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
    new::create(&path, &source, template, database)?;
    let wasm = match template {
        new::Template::Basic => "",
        new::Template::Islands => {
            "  rustup target add wasm32-unknown-unknown   # once, for islands\n"
        }
    };
    println!(
        "Created {}. Next:\n\n  cd {}\n{wasm}  coldforge dev\n\nThen open http://127.0.0.1:3000",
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
}
