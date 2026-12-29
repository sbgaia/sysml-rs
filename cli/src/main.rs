//! Load, check, evaluate and convert model files.
mod below;
mod bind;
mod check;
mod diagnostics;
mod evaluation;
mod exchange;
mod file_list;
mod input;
mod library;
mod worker;
use std::borrow::Cow;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use sysml_engine::sources::{
    build_files, discover_library, load_files, read_source, SourceError, SourceRecord,
};

const HELP: &str = "sysml-cli parses SysML and KerML models.

  bind [OPTIONS] PATH ...                  Load files or directories and resolve names
  check [OPTIONS] PATH ...                 Diagnose source, name and validation errors
  check-worker                             Answer check requests from stdin (experimental)
  exchange [OPTIONS] PATH ...              Write models as standard JSON for other tools
  library prepare [PATH ...] [--workers N] Prepare a library for reuse
  library status                           Inspect the library cache
  library clear                            Remove cached libraries
  syntax LANGUAGE FILE ...                 Check syntax and report source diagnostics
  syntax --file-list LIST --diagnostics    Write one JSON diagnostic record per input
  syntax-library DIR [WORKERS]             Check a mixed source tree
  build-library DIR [--finish] [WORKERS]   Construct source elements
  read-json FILE                           Check and rewrite an interchange document

LANGUAGE is sysml or kerml. Zero WORKERS selects available parallelism.
Use 'sysml-cli bind --help' for library, validation, evaluation and JSON options,
'sysml-cli check --help' for diagnostic formats, and 'sysml-cli exchange --help'
for the standard JSON.

Lines and columns start at one. A column counts Unicode characters. A tab
counts as one, a byte order mark at the start of a file as none.

Exit status:
  0  Success. With --diagnostics, every input has a record, accepted or not.
  1  From bind and check: unresolved names or validation errors.
  2  An input that cannot be read or was rejected, or wrong usage.";

fn output(line: impl std::fmt::Display) -> Result<(), String> {
    writeln!(io::stdout().lock(), "{line}").map_err(|error| error.to_string())
}

fn note(line: impl std::fmt::Display) -> Result<(), String> {
    writeln!(io::stderr().lock(), "{line}").map_err(|error| error.to_string())
}

// Keep valid text unchanged and distinguish paths that would otherwise
// share the same replacement characters in the output.
fn display_path(path: &Path) -> Cow<'_, str> {
    match path.to_str() {
        Some(text) => Cow::Borrowed(text),
        None => Cow::Owned(format!("{path:?}")),
    }
}

fn syntax(mut args: impl Iterator<Item = OsString>) -> Result<ExitCode, String> {
    let entry = args
        .next()
        .and_then(|arg| arg.into_string().ok())
        .ok_or("expected language")?;
    if matches!(entry.as_str(), "--file-list" | "--diagnostics") {
        let tail = args.collect::<Vec<_>>();
        let list = match (entry.as_str(), tail.as_slice()) {
            ("--file-list", [list, flag]) if flag == "--diagnostics" => list,
            ("--diagnostics", [flag, list]) if flag == "--file-list" => list,
            _ => return Err("Usage: sysml-cli syntax --file-list LIST --diagnostics".into()),
        };
        return diagnostics::write_list(list.as_ref()).map(|()| ExitCode::SUCCESS);
    }
    if !matches!(entry.as_str(), "sysml" | "kerml") {
        return Err(format!(
            "unknown language {entry:?}, expected sysml or kerml"
        ));
    }
    let files = args.map(PathBuf::from).collect::<Vec<_>>();
    if files.is_empty() {
        return Err("expected input files".into());
    }
    let mut failures = 0;
    for file in &files {
        let path = display_path(file);
        let bytes = read_source(file);
        if bytes.as_ref().is_ok_and(Vec::is_empty) {
            input::note_empty(file)?;
        }
        let checked = bytes
            .map_err(|error| input::unreadable(file, &error))
            .and_then(|bytes| match sysml_syntax::parse_detailed(&entry, &bytes) {
                Ok(tree) => Ok((tree.tokens.len(), tree.nodes.len())),
                Err(failure) => Err(diagnostics::rejection(&failure)),
            });
        match checked {
            Ok((tokens, nodes)) => output(format_args!("{tokens}\t{nodes}\t{path}"))?,
            Err(problem) => {
                writeln!(io::stderr().lock(), "{path}: {problem}").map_err(|e| e.to_string())?;
                failures += 1;
            }
        }
    }
    finished(failures, files.len())
}

fn finished(failures: usize, files: usize) -> Result<ExitCode, String> {
    if failures > 0 && files > 1 {
        let noun = if failures == 1 { "file" } else { "files" };
        writeln!(io::stderr().lock(), "{failures} {noun} failed").map_err(|e| e.to_string())?;
    }
    Ok(if failures > 0 {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    })
}

fn worker_count(value: OsString) -> Result<usize, &'static str> {
    value
        .to_str()
        .and_then(|s| s.parse().ok())
        .ok_or("expected worker count")
}

fn scan_library(
    mut args: impl Iterator<Item = OsString>,
    construct: bool,
) -> Result<ExitCode, String> {
    let path = args.next().ok_or("expected library directory")?;
    let mut args = args.peekable();
    let finish = construct && args.next_if(|arg| arg == "--finish").is_some();
    let threads = args.next().map(worker_count).transpose()?.unwrap_or(0);
    if args.next().is_some() {
        return Err("unexpected arguments".into());
    }
    let root: &Path = path.as_ref();
    let files = discover_library(root).map_err(|e| {
        let reason = if root.is_dir() {
            e.to_string()
        } else {
            input::unreadable(root, &e)
        };
        format!("{}: {reason}", display_path(root))
    })?;
    if construct {
        let records = build_files(&files, &[], threads).map_err(|e| e.to_string())?;
        report(records, |mut build| {
            if finish {
                build.finish();
            }
            if let Some(issue) = build.issues.first() {
                return Err(format!(
                    "byte {}: {} ({})",
                    issue.span.start, issue.reason, issue.rule
                ));
            }
            Ok((build.nodes.len(), build.references.len()))
        })
    } else {
        let records = load_files(&files, &[], threads, |_, _, tree| {
            (tree.tokens.len(), tree.nodes.len())
        })
        .map_err(|e| e.to_string())?;
        report(records, Ok)
    }
}

fn report<T>(
    records: Vec<SourceRecord<T>>,
    counts: impl Fn(T) -> Result<(usize, usize), String>,
) -> Result<ExitCode, String> {
    let files = records.len();
    let mut failures = 0;
    for record in records {
        let path = display_path(&record.source.path);
        let problem = match record.outcome {
            Ok(value) => match counts(value) {
                Ok((a, b)) => {
                    output(format_args!("{a}\t{b}\t{path}"))?;
                    continue;
                }
                Err(message) => message,
            },
            Err(SourceError::Unreadable(error)) => input::unreadable(&record.source.path, &error),
            Err(SourceError::Rejected(error)) => {
                // The library loader keeps only the strict error. Explain it
                // from the file unless that has changed since.
                let failure = read_source(&record.source.path)
                    .ok()
                    .and_then(|b| sysml_syntax::parse_detailed(record.source.entry, &b).err())
                    .filter(|failure| failure.error == error);
                match failure {
                    Some(failure) => diagnostics::rejection(&failure),
                    None => format!("byte {}: {}", error.1, error.0),
                }
            }
        };
        writeln!(io::stderr().lock(), "{path}: {problem}").map_err(|e| e.to_string())?;
        failures += 1;
    }
    finished(failures, files)
}

fn read_json(mut args: impl Iterator<Item = OsString>) -> Result<ExitCode, String> {
    let path = args.next().ok_or("expected a JSON path")?;
    if args.next().is_some() {
        return Err("expected exactly one JSON path".into());
    }
    let path: &Path = path.as_ref();
    let bytes = input::text(path)?;
    if bytes.is_empty() {
        return Err(format!("{}: the file is empty", display_path(path)));
    }
    let graph = sysml_engine::batch::Interchange::read_with_references(&bytes)
        .map_err(|e| format!("{path:?}: {e}"))?;
    drop(bytes);
    let mut out = io::BufWriter::new(io::stdout().lock());
    graph
        .write_source_json(&mut out)
        .and_then(|()| out.flush())
        .map_err(|e| e.to_string())?;
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let result = match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("bind") => bind::run(args),
        Some("check") => check::run(args),
        Some("check-worker") => worker::run(args),
        Some("exchange") => exchange::run(args),
        Some("library") => library::run(args),
        Some("read-json") => read_json(args),
        Some("--help" | "-h" | "help") => output(HELP).map(|()| ExitCode::SUCCESS),
        Some("--version" | "-V") => {
            output(concat!("sysml-cli ", env!("CARGO_PKG_VERSION"))).map(|()| ExitCode::SUCCESS)
        }
        Some("syntax") => syntax(args),
        Some("syntax-library") => scan_library(args, false),
        Some("build-library") => scan_library(args, true),
        Some(other) => Err(format!("Unknown command {other:?}\n{HELP}")),
        None => Err(HELP.to_owned()),
    };
    result.unwrap_or_else(|message| {
        let _ = writeln!(io::stderr().lock(), "{message}");
        ExitCode::from(2)
    })
}
