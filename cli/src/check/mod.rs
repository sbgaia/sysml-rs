//! Check source files and emit one diagnostic report.
mod input;
mod render;
mod semantic;

use crate::bind;
use std::ffi::OsString;
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::process::ExitCode;
use sysml_engine::batch::validation::{self, Diagnostic, Severity};
use sysml_engine::batch::{Batch, ModelInput};
use sysml_engine::sources::SourceRole;

const USAGE: &str = "sysml-cli check [OPTIONS] [--] PATH ...";
const HELP: &str = "\
PATH is a .sysml or .kerml file, or a directory to scan recursively.
  --format pretty|compact|json
                      Write pretty diagnostics to a terminal or compact diagnostics
                      to redirected stderr by default. JSON goes to stdout.
  --library PATH      Load a library file or tree before models. May be repeated.
  --workers N         Parse and check with N workers (0 uses available parallelism).
  --warnings-as-errors
                      Report warnings as errors.
  --include-libraries Check names and constraints in libraries as well.
                      Libraries are always checked when supplied alone.
  --all               Show dependent findings individually.

Lines and columns start at one. Columns count Unicode characters, including tabs
and excluding a leading byte order mark. Byte ranges start at zero and exclude
the end offset.

Exit status:
  0  No errors. Warnings and undecided checks are allowed.
  1  Unresolved names or validation errors.
  2  Wrong usage, rejected input or internal error. If any file is rejected,
     name resolution and validation are skipped for the whole batch.";

#[derive(Default)]
pub(super) struct Finding {
    pub file: String,
    pub severity: &'static str,
    pub code: String,
    pub message: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub start_byte: Option<usize>,
    pub end_byte: Option<usize>,
    pub related: Vec<Related>,
    pub help: Option<String>,
    pub blocked: usize,
    pub element: Option<String>,
    pub expected: Option<String>,
    pub found: Option<String>,
}

#[derive(Default)]
pub(super) struct Related {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub start_byte: usize,
    pub end_byte: usize,
    pub message: String,
}

pub(super) type Sources = std::collections::HashMap<String, String>;

/// Why a check ended without a complete report.
pub(super) enum CheckError {
    /// Nothing has been written yet.
    Failed(String),
    /// Writing failed, possibly after a part of the report.
    Output(String),
}

impl From<String> for CheckError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl From<&str> for CheckError {
    fn from(message: &str) -> Self {
        Self::Failed(message.into())
    }
}

pub(super) fn run(args: impl Iterator<Item = OsString>) -> Result<ExitCode, String> {
    let reuse = std::env::var_os("SYSML_TRY_CLEAN_CHECK").is_some_and(|v| v == "1");
    timed(args, reuse).map_err(|error| match error {
        CheckError::Failed(message) | CheckError::Output(message) => message,
    })
}

/// Check the given arguments for the worker, which never skips a check.
pub(super) fn attempt(args: impl Iterator<Item = OsString>) -> Result<ExitCode, CheckError> {
    timed(args, false)
}

// The total also covers releasing the model.
fn timed(args: impl Iterator<Item = OsString>, reuse: bool) -> Result<ExitCode, CheckError> {
    ModelInput::timed("check_total_inclusive", || check(args, reuse))
}

/// With `reuse`, skip an exact repeat of a check that had no findings.
fn check(mut args: impl Iterator<Item = OsString>, reuse: bool) -> Result<ExitCode, CheckError> {
    let mut format = None;
    let mut workers = None;
    let mut libraries = Vec::new();
    let mut models = Vec::new();
    let mut include_libraries = false;
    let mut warnings_as_errors = false;
    let mut all = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => {
                crate::output(format_args!("{USAGE}\n\n{HELP}")).map_err(CheckError::Output)?;
                return Ok(ExitCode::SUCCESS);
            }
            Some("--format") if format.is_none() => {
                format = Some(match args.next().as_deref().and_then(|v| v.to_str()) {
                    Some("pretty") => "pretty",
                    Some("compact") => "compact",
                    Some("json") => "json",
                    _ => return Err("--format needs pretty, compact or json".into()),
                });
            }
            Some("--library") => {
                libraries.push(PathBuf::from(
                    args.next().ok_or("--library needs a file or directory")?,
                ));
            }
            Some("--workers") if workers.is_none() => {
                workers = Some(
                    args.next()
                        .and_then(|n| n.to_str()?.parse().ok())
                        .ok_or("--workers needs a nonnegative integer")?,
                );
            }
            Some("--warnings-as-errors") if !warnings_as_errors => warnings_as_errors = true,
            Some("--include-libraries") if !include_libraries => include_libraries = true,
            Some("--all") if !all => all = true,
            Some("--") => {
                models.extend(args.map(PathBuf::from));
                break;
            }
            Some(flag) if flag.starts_with('-') => {
                return Err(format!("Unknown or repeated option {flag:?}\n{USAGE}").into());
            }
            _ => models.push(PathBuf::from(arg)),
        }
    }
    if libraries.is_empty() && models.is_empty() {
        return Err(format!("Supply paths or --library\n{USAGE}").into());
    }
    let format = format.unwrap_or_else(|| {
        if io::stderr().is_terminal() {
            "pretty"
        } else {
            "compact"
        }
    });
    let workers = workers.unwrap_or_default();
    include_libraries |= models.is_empty();
    let mut snippets = Sources::new();
    let mut capture = (format != "json").then_some(&mut snippets);
    // An empty report is the same in every format and for any worker count.
    // The version separates CLI releases that share one published engine.
    const VERSION: &[u8] = env!("CARGO_PKG_VERSION").as_bytes();
    let mut options = [0; 2 + VERSION.len()];
    options[0] = u8::from(warnings_as_errors);
    options[1] = u8::from(all);
    options[2..].copy_from_slice(VERSION);
    let input::Prepared {
        batch,
        files,
        mut bytes,
        clean,
    } = match ModelInput::timed("check_prepare_inclusive", || {
        input::prepare(
            libraries,
            models,
            workers,
            include_libraries,
            reuse.then_some(&options[..]),
            capture.as_deref_mut(),
        )
    }) {
        Ok(Some(prepared)) => prepared,
        Ok(None) => {
            ModelInput::timed("check_render", || render::emit(format, &[], &snippets))
                .map_err(CheckError::Output)?;
            return Ok(ExitCode::SUCCESS);
        }
        Err(input::Failure::Binding(error)) => return Err(error.into()),
        Err(input::Failure::Rejected(findings)) => {
            ModelInput::timed("check_render", || {
                render::emit(format, &findings, &snippets)
            })
            .map_err(CheckError::Output)?;
            return Ok(ExitCode::from(2));
        }
    };
    let model_only =
        !include_libraries && files.first().is_some_and(|f| f.role == SourceRole::Library);
    let (batch, checks) = validate(batch, model_only, include_libraries, warnings_as_errors)
        .or_else(|error| {
            if files.is_empty() {
                return Err(error);
            }
            // Retry the ordinary path from the same bytes to preserve its diagnostics.
            let batch = bind::assemble(input::parse(&files, &bytes, workers), workers)?;
            validate(batch, false, include_libraries, warnings_as_errors)
        })?;
    let findings = ModelInput::timed("check_collect_findings", || {
        semantic::collect(&batch, &checks, include_libraries, all, capture, &mut bytes)
    })?;
    // Warnings, undecided checks and hidden findings also rule out a marker.
    // Without one, the next check only takes longer.
    if let Some(clean) = clean.filter(|_| checks.is_empty() && findings.is_empty()) {
        let _ = ModelInput::timed("clean_check_store", || clean.store());
    }
    // A dependent validation error may be grouped under another finding.
    let invalid = checks.iter().any(|d| d.severity == Severity::Error)
        || findings.iter().any(|d| d.severity == "error");
    ModelInput::timed("check_render", || {
        render::emit(format, &findings, &snippets)
    })
    .map_err(CheckError::Output)?;
    Ok(if invalid {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

fn validate(
    mut batch: Batch,
    model_only: bool,
    include_libraries: bool,
    warnings_as_errors: bool,
) -> Result<(Batch, Vec<Diagnostic>), String> {
    if model_only {
        let mut checks = batch
            .validate_model_sources()
            .map_err(|e| format!("Validation failed ({e})"))?;
        if warnings_as_errors {
            validation::warnings_as_errors(&mut checks);
        }
        return Ok((batch, checks));
    }
    let batch = batch
        .expand()
        .map_err(|e| format!("Expansion failed ({e:?})"))?;
    let selected = bind::selected(&batch, include_libraries);
    let checks = bind::check(&batch, |i| selected[i], warnings_as_errors)?;
    Ok((batch, checks))
}
