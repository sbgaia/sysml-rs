//! Prepare and manage the shared library cache.
use crate::{display_path, output};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use sysml_engine::{batch::Library, library_cache};

const HELP: &str = "\
sysml-cli library prepare [--workers N] [--] [PATH ...]
sysml-cli library status
sysml-cli library clear

prepare  Bind and cache library files or directories in the given order.
         With no paths, use the directory or file named by SYSML_LIBRARY.
         Zero workers selects available parallelism.
status   Show the cache directory, entry count and total bytes.
clear    Remove cached libraries and report how many entries were removed.

Use check --library PATH with the same paths to reuse a prepared library.
Set SYSML_RS_CACHE_DIR to the absolute path of a private directory.
Set it to an empty string to disable caching. Explicit preparation requires
a writable cache.";

pub(super) fn run(mut args: impl Iterator<Item = OsString>) -> Result<ExitCode, String> {
    let command = args.next();
    let command = command.as_deref().and_then(|s| s.to_str());
    let mut args = args.peekable();
    if matches!(command, Some("-h" | "--help" | "help"))
        || matches!(command, Some("status" | "clear"))
            && args.peek().is_some_and(|s| s == "--help" || s == "-h")
    {
        output(HELP)?;
        return Ok(ExitCode::SUCCESS);
    }
    match command {
        Some("prepare") => prepare(args)?,
        Some("status") if args.peek().is_none() => {
            let status =
                library_cache::status().map_err(|e| format!("Library cache status failed: {e}"))?;
            let directory = status
                .directory
                .as_deref()
                .map(display_path)
                .unwrap_or("disabled".into());
            output(format_args!(
                "directory={directory} entries={} bytes={}",
                status.entries, status.bytes
            ))?;
        }
        Some("clear") if args.peek().is_none() => {
            let cleared =
                library_cache::clear().map_err(|e| format!("Library cache clear failed: {e}"))?;
            output(format_args!("cleared={cleared}"))?;
        }
        _ => return Err(HELP.to_owned()),
    }
    Ok(ExitCode::SUCCESS)
}

fn prepare(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let mut paths = Vec::new();
    let mut workers = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") => return output(HELP),
            Some("--workers") if workers.is_none() => {
                workers = Some(
                    args.next()
                        .and_then(|n| n.to_str()?.parse().ok())
                        .ok_or("--workers needs a nonnegative integer")?,
                );
            }
            Some("--") => {
                paths.extend(args.map(PathBuf::from));
                break;
            }
            Some(flag) if flag.starts_with('-') => {
                return Err(format!("Unknown or repeated option {flag:?}\n{HELP}"));
            }
            _ => paths.push(PathBuf::from(arg)),
        }
    }
    if paths.is_empty() {
        let path = std::env::var_os("SYSML_LIBRARY")
            .filter(|value| !value.is_empty())
            .ok_or("Supply library paths or set SYSML_LIBRARY")?;
        paths.push(PathBuf::from(path));
    }
    Library::prepare_paths(&paths, workers.unwrap_or_default())
        .map_err(|e| format!("Library preparation failed: {e}"))?;
    output("Library prepared.")
}
