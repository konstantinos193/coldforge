//! The coldforge command line: new, dev, build, start, routes.
//!
//! Placeholder until milestone M4. See PLAN.md.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

fn run(args: impl IntoIterator<Item = OsString>) -> Result<(), String> {
    let mut args = args.into_iter();
    let Some(command) = args.next() else {
        println!(
            "coldforge {}\nUsage: coldforge routes [project-directory]",
            env!("CARGO_PKG_VERSION")
        );
        return Ok(());
    };
    if command == "--version" || command == "-V" {
        println!("coldforge {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if command == "--help" || command == "-h" {
        println!(
            "Usage: coldforge routes [project-directory]\n\nPrint pages, HTTP handlers and actions discovered in app/."
        );
        return Ok(());
    }
    if command != "routes" {
        return Err(format!(
            "unknown command `{}`; use `coldforge --help`",
            command.to_string_lossy()
        ));
    }
    let project = args
        .next()
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    if args.next().is_some() {
        return Err("Usage: coldforge routes [project-directory]".to_owned());
    }
    let app_dir = project.join("app");
    let app = coldforge_router::scan(&app_dir).map_err(|error| error.to_string())?;
    print!("{}", app.route_table());
    Ok(())
}

fn main() -> ExitCode {
    match run(std::env::args_os().skip(1)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
