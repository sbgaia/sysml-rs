//! Resolve explicit references against the finished source graphs.
use crate::below::{self, Place, Waiting};
use crate::input::range;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use sysml_engine::batch::validation::{self, Code, Diagnostic, Severity};
use sysml_engine::batch::{Batch, ImportConflict, OpenReferences, Site};
use sysml_engine::builder::SourceSpan;
use sysml_engine::sources::{
    discover_paths, discover_readable, prepare_files, prepare_sources, read_source, PreparedSource,
    Source, SourceError, SourceRecord, SourceRole,
};
use sysml_engine::Kind;

const USAGE: &str =
    "sysml-cli bind [--files LIST | --library PATH ...] [--workers N] [--expand | --validate | --validation-json | --source-json | --expanded-json | --evaluate [--case ID]] [--include-libraries] [--all] [--warnings-as-errors] [--allow-unresolved] [--] [PATH ...]";

const OPTIONS: &str = "\
PATH is a .sysml or .kerml file, or a directory to scan recursively.
  --files LIST        Read a UTF-8 list of language, path and optional role separated by tabs.
                      Defaults to library. Use instead of --library and positional paths.
  --library PATH      Load a library file or tree before models. May be repeated.
  --workers N         Parse and check with N workers (default or 0 uses available parallelism)
  --expand            Add supported implicit relationships
  --validate          Expand and check constraints in the models, or in the
                      libraries if there is no model
  --validation-json   Run the same checks and write diagnostic JSON to stdout, with
                      unresolved names and root names that several files declare
  --source-json       Write the bound source graph to stdout
  --expanded-json     Write the graph including implicit relationships to stdout.
                      Both keep the text of references if one is unresolved.
  --evaluate          Write the value of every feature value, multiplicity bound and
                      calculation result in the models, or in the libraries if there
                      is no model, to stdout as JSON. In models, `calculated` adds
                      results of calculations and quantities in reference units.
  --case ID           Name the evaluated case (default native)
  --include-libraries  List unresolved names of the libraries, check constraints
                      or evaluate there as well
  --all               List names and checks that wait for a missing name as well.
                      Else one line below that name tells how many there are.
  --warnings-as-errors
                      Report every warning of a check as an error
  --allow-unresolved  Report unresolved names without failing. JSON loses their text.

A rejected file does not stop the others from being checked. Their problems go
to stderr, except for names that a rejected file may declare and constraints in
files that depend on such names. Nothing is written to stdout, since the result
would be incomplete.

Lines and columns start at one. A column counts Unicode characters. A tab
counts as one, a byte order mark at the start of a file as none.

Exit status:
  0  Success. Warnings, undecided checks and empty files do not change it,
     but see --warnings-as-errors.
  1  Unresolved names or validation errors. The requested output is complete.
     --allow-unresolved accepts unresolved names, but no validation error.
     Libraries count only without a model or with --include-libraries. Else
     one line tells how many names are unresolved there.
  2  A file that cannot be read or was rejected, wrong usage or an internal
     error. Standard output has no result to use.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Output {
    Summary,
    Expanded,
    Validate,
    ValidationJson,
    SourceJson,
    ExpandedJson,
    Evaluation,
}

pub fn run(mut args: impl Iterator<Item = OsString>) -> Result<ExitCode, String> {
    let mut list = None;
    let mut libraries = Vec::new();
    let mut workers = None;
    let mut output = None;
    let mut allow_unresolved = false;
    let mut include_libraries = false;
    let mut all = false;
    let mut warnings_as_errors = false;
    let mut case = None;
    let mut files = Vec::new();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") => {
                crate::output(format_args!("{USAGE}\n\n{OPTIONS}"))?;
                return Ok(ExitCode::SUCCESS);
            }
            Some("--files") if list.is_none() => {
                list = Some(PathBuf::from(
                    args.next().ok_or("--files needs a list path")?,
                ));
            }
            Some("--library") => {
                let path = args.next().ok_or("--library needs a file or directory")?;
                libraries.push(PathBuf::from(path));
            }
            Some("--workers") if workers.is_none() => {
                workers = Some(
                    args.next()
                        .and_then(|n| n.to_str()?.parse().ok())
                        .ok_or("--workers needs a nonnegative integer")?,
                );
            }
            Some("--case") if case.is_none() => {
                case = Some(
                    args.next()
                        .and_then(|id| id.into_string().ok())
                        .ok_or("--case needs a UTF-8 name")?,
                );
            }
            Some("--allow-unresolved") if !allow_unresolved => allow_unresolved = true,
            Some("--include-libraries") if !include_libraries => include_libraries = true,
            Some("--all") if !all => all = true,
            Some("--warnings-as-errors") if !warnings_as_errors => warnings_as_errors = true,
            Some("--") => {
                files.extend(args.map(PathBuf::from));
                break;
            }
            Some(flag) if flag.starts_with('-') => {
                let mode = match flag {
                    "--expand" => Output::Expanded,
                    "--source-json" => Output::SourceJson,
                    "--expanded-json" => Output::ExpandedJson,
                    "--evaluate" => Output::Evaluation,
                    "--validate" => Output::Validate,
                    "--validation-json" => Output::ValidationJson,
                    _ => return Err(format!("Unknown or repeated option {flag:?}\n{USAGE}")),
                };
                if let Some(previous) = output.replace(mode) {
                    let reason =
                        if previous != mode && [previous, mode].contains(&Output::SourceJson) {
                            "Source JSON requires an unexpanded batch"
                        } else {
                            "Choose one output mode"
                        };
                    return Err(format!("{reason}\n{USAGE}"));
                }
            }
            _ => files.push(PathBuf::from(arg)),
        }
    }
    if case.is_some() && output != Some(Output::Evaluation) {
        return Err(format!("--case needs --evaluate\n{USAGE}"));
    }
    if warnings_as_errors && !matches!(output, Some(Output::Validate | Output::ValidationJson)) {
        return Err(format!(
            "--warnings-as-errors needs --validate or --validation-json\n{USAGE}"
        ));
    }
    let workers = workers.unwrap_or(0);
    let records = if let Some(path) = list {
        if !libraries.is_empty() || !files.is_empty() {
            return Err(format!("Use --files without other input paths\n{USAGE}"));
        }
        prepare_sources(crate::file_list::read(&path)?, workers)
    } else {
        if libraries.is_empty() && files.is_empty() {
            return Err(format!("Supply paths, --library or --files\n{USAGE}"));
        }
        crate::input::require(&libraries)?;
        crate::input::require(&files)?;
        let libraries = discover_paths(&libraries).map_err(|e| e.to_string())?;
        let (models, closed) = readable(&files)?;
        let mut records = prepare_files(&libraries, &models, workers).map_err(|e| e.to_string())?;
        records.extend(closed);
        records
    };
    let case = case.as_deref().unwrap_or("native");
    bind(
        records,
        output.unwrap_or(Output::Summary),
        case,
        allow_unresolved,
        Shown {
            libraries: include_libraries,
            all,
        },
        warnings_as_errors,
        workers,
    )
}

/// The files, and a record for each folder below that cannot be read.
fn readable(inputs: &[PathBuf]) -> Result<(Vec<PathBuf>, Vec<PreparedSource>), String> {
    let mut files = Vec::with_capacity(inputs.len());
    let mut closed = Vec::new();
    for path in inputs {
        if !path.is_dir() {
            files.push(path.clone());
            continue;
        }
        let (found, folders) = discover_readable(path).map_err(|e| format!("{path:?}: {e}"))?;
        files.extend(found);
        closed.extend(folders.into_iter().map(|(path, error)| {
            let role = SourceRole::Model;
            let source = Source {
                path,
                role,
                entry: "sysml",
            };
            let outcome = Err(SourceError::Unreadable(error));
            SourceRecord { source, outcome }.into()
        }));
    }
    Ok((files, closed))
}

/// What to list beside the errors in the models.
#[derive(Clone, Copy)]
struct Shown {
    libraries: bool,
    /// What waits for a missing name too.
    all: bool,
}

/// The documents to check or evaluate.
pub(super) fn selected(batch: &Batch, include_libraries: bool) -> Vec<bool> {
    let documents = batch.documents().iter();
    documents
        .map(|doc| include_libraries || doc.source.role == SourceRole::Model)
        .collect()
}

/// Check the wanted documents.
pub(super) fn check(
    batch: &Batch,
    wanted: impl Fn(usize) -> bool,
    warnings_as_errors: bool,
) -> Result<Vec<Diagnostic>, String> {
    let mut findings = batch
        .validate_documents(wanted)
        .map_err(|e| format!("Validation failed ({e})"))?;
    if warnings_as_errors {
        validation::warnings_as_errors(&mut findings);
    }
    Ok(findings)
}

fn bind(
    records: Vec<PreparedSource>,
    output: Output,
    case: &str,
    allow_unresolved: bool,
    mut shown: Shown,
    warnings_as_errors: bool,
    workers: usize,
) -> Result<ExitCode, String> {
    // Libraries are included on request, and when no model was given. One that
    // is rejected was given too.
    let model = |r: &PreparedSource| r.record().source.role == SourceRole::Model;
    shown.libraries |= !records.iter().any(model);
    let mut accepted = Vec::with_capacity(records.len());
    let mut rejected = Rejected::default();
    let mut elements = 0;
    for record in &records {
        let source = &record.record().source;
        let path = &source.path;
        match source_problem(record) {
            None => {
                let nodes = |b: &sysml_engine::builder::Build| b.nodes.len();
                let count = record.record().outcome.as_ref().map_or(0, nodes);
                // Only a root namespace.
                if count == 1 && std::fs::metadata(path).is_ok_and(|info| info.len() == 0) {
                    crate::input::note_empty(path)?;
                }
                elements += count;
                accepted.push(true);
            }
            Some(problem) => {
                writeln!(io::stderr().lock(), "{path:?}: {problem}").map_err(|e| e.to_string())?;
                rejected.add(source);
                accepted.push(false);
            }
        }
    }
    let records: Vec<_> = records
        .into_iter()
        .zip(accepted)
        .filter_map(|(r, ok)| ok.then_some(r))
        .collect();
    if rejected.files > 0 {
        if !records.is_empty() {
            check_remaining(
                records,
                output,
                &rejected,
                shown,
                warnings_as_errors,
                workers,
            )?;
        }
        let noun = if rejected.files == 1 { "file" } else { "files" };
        return Err(format!("Failed to build {} input {noun}", rejected.files));
    }
    let mut batch = assemble(records, workers)?;
    let expand = !matches!(output, Output::Summary | Output::SourceJson);
    if expand {
        batch = batch
            .expand()
            .map_err(|e| format!("Expansion failed ({e:?})"))?;
    }
    let graph_json = matches!(output, Output::SourceJson | Output::ExpandedJson);
    let checked = selected(&batch, shown.libraries);
    let findings = if matches!(output, Output::Validate | Output::ValidationJson) {
        check(&batch, |i| checked[i], warnings_as_errors)?
    } else {
        Vec::new()
    };
    let printed = match output {
        Output::Validate => &findings[..],
        _ => &[],
    };
    let unresolved = report(
        &batch,
        shown,
        printed,
        elements,
        expand,
        graph_json || matches!(output, Output::ValidationJson | Output::Evaluation),
    )?;
    let open_names = unresolved.rows.len();
    // A correct model does not fail because of the library it uses.
    let excused = if checked.contains(&false) {
        unresolved.library
    } else {
        0
    };
    if output == Output::ValidationJson {
        crate::diagnostics::write_validation(&batch, &findings, unresolved.rows)?;
    } else if output == Output::Validate {
        validation_report(&batch, &findings, &unresolved)?;
    }
    let invalid = findings.iter().any(|d| d.severity == Severity::Error);
    if output == Output::Evaluation {
        crate::evaluation::write(&batch, case, &checked)?;
    }
    if graph_json {
        let open = match (open_names, allow_unresolved) {
            (0, _) => OpenReferences::Strict,
            (_, true) => OpenReferences::Dropped,
            (_, false) => OpenReferences::Kept,
        };
        let mut out = io::BufWriter::new(io::stdout().lock());
        if output == Output::ExpandedJson {
            batch.write_expanded_json_as(&mut out, open)
        } else {
            batch.write_source_json_as(&mut out, open)
        }
        .and_then(|_| out.flush())
        .map_err(|e| format!("JSON export failed ({e})"))?;
    }
    if invalid || (open_names > excused && !allow_unresolved) {
        return Ok(ExitCode::FAILURE);
    }
    Ok(ExitCode::SUCCESS)
}

pub(super) fn assemble(records: Vec<PreparedSource>, workers: usize) -> Result<Batch, String> {
    let mut batch =
        Batch::assemble_prepared(records).map_err(|e| format!("Assembly failed ({e:?})"))?;
    batch.set_threads(workers);
    batch
        .bind()
        .map_err(|e| format!("Binding failed ({e:?})"))?;
    Ok(batch)
}

/// Files that take no part in the batch.
#[derive(Default)]
struct Rejected {
    files: usize,
    /// Every word they contain, and so every name they can declare.
    words: HashSet<String>,
    /// Some content is unknown and could declare any name.
    unreadable: bool,
    /// Every model element depends on the library, named or not.
    library: bool,
}

impl Rejected {
    fn add(&mut self, source: &Source) {
        self.files += 1;
        self.library |= source.role == SourceRole::Library;
        match read_source(&source.path) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                self.words.extend(words(&text).map(str::to_owned));
            }
            Err(_) => self.unreadable = true,
        }
    }

    fn may_declare(&self, reference: &str) -> bool {
        self.unreadable || words(reference).any(|word| self.words.contains(word))
    }
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|word| !word.is_empty())
}

// Report on the files that could be built without those that could not.
fn check_remaining(
    records: Vec<PreparedSource>,
    output: Output,
    rejected: &Rejected,
    shown: Shown,
    warnings_as_errors: bool,
    workers: usize,
) -> Result<(), String> {
    let mut batch = assemble(records, workers)?;
    let validate = matches!(output, Output::Validate | Output::ValidationJson);
    if validate {
        batch = batch
            .expand()
            .map_err(|e| format!("Expansion failed ({e:?})"))?;
    }
    let mut exposed = Vec::new();
    for (_, site) in batch.unbound_references().map_err(|e| e.to_string())? {
        if rejected.may_declare(&site.text) {
            exposed.push(batch.location(site.owner).map_err(|e| e.to_string())?.0);
        }
    }
    let exposed = if rejected.library {
        vec![true; batch.documents().len()]
    } else {
        dependents(&batch, &exposed).map_err(|e| e.to_string())?
    };
    let declared = declared_names(&batch).map_err(|e| e.to_string())?;
    // A rejected file can also pass on names from the others, by an import
    // or a general.
    let passed_on =
        |file: usize, name: &str| exposed[file] && words(name).any(|word| declared.contains(word));
    let checked = |file, name: &str| !rejected.may_declare(name) && !passed_on(file, name);
    let mut findings = Vec::new();
    let mut unchecked = 0;
    if validate {
        let selected = selected(&batch, shown.libraries);
        findings = check(&batch, |i| selected[i] && !exposed[i], warnings_as_errors)?;
        unchecked = exposed.iter().filter(|&&skip| skip).count();
    }
    let unresolved = report_unresolved(&batch, shown, &findings, checked)?;
    let note = |text: String| writeln!(io::stderr().lock(), "{text}").map_err(|e| e.to_string());
    let names = unresolved.held_back;
    if names > 0 {
        let noun = if names == 1 { "name" } else { "names" };
        note(format!(
            "{names} {noun} could not be checked without the rejected files"
        ))?;
    }
    write_findings(&batch, &findings, &unresolved)?;
    if unchecked > 0 {
        let noun = if unchecked == 1 { "file" } else { "files" };
        note(format!(
            "{unchecked} {noun} depending on the rejected files not validated"
        ))?;
    }
    Ok(())
}

fn declared_names(batch: &Batch) -> sysml_engine::Result<HashSet<&str>> {
    let view = batch.names()?;
    let mut names = HashSet::new();
    for element in batch.elements() {
        let kind = batch.kind(element)?;
        let (long, short) = if kind.is_a(Kind::Membership) && !kind.is_a(Kind::OwningMembership) {
            (view.member_name(element)?, view.member_short_name(element)?)
        } else {
            (
                batch.declared_name(element)?,
                batch.declared_short_name(element)?,
            )
        };
        names.extend(long.into_iter().chain(short).flat_map(words));
    }
    Ok(names)
}

// A missing declaration can make any constraint fail in the files that refer
// to it, directly or through other files. Mark all of those.
fn dependents(batch: &Batch, seeds: &[usize]) -> sysml_engine::Result<Vec<bool>> {
    let mut marked = vec![false; batch.documents().len()];
    let mut users = vec![Vec::new(); marked.len()];
    for user in 0..marked.len() {
        for site in &batch.references()[batch.reference_range(user)?] {
            let Some(target) = site.target else { continue };
            if let Some(used) = batch.containing_document(target)? {
                users[used].push(user);
            }
        }
    }
    let mut todo = seeds.to_vec();
    while let Some(document) = todo.pop() {
        if !std::mem::replace(&mut marked[document], true) {
            todo.append(&mut users[document]);
        }
    }
    Ok(marked)
}

fn validation_report(
    batch: &Batch,
    findings: &[Diagnostic],
    unresolved: &Unresolved,
) -> Result<(), String> {
    write_findings(batch, findings, unresolved)?;
    let checks = Code::ALL.len();
    let count = |severity| findings.iter().filter(|d| d.severity == severity).count();
    crate::output(format_args!(
        "implemented_checks={checks} errors={} warnings={} undecided={}",
        count(Severity::Error),
        count(Severity::Warning),
        count(Severity::Undecided)
    ))
}

/// Without those that are counted below a missing name or below another finding.
fn write_findings(
    batch: &Batch,
    findings: &[Diagnostic],
    unresolved: &Unresolved,
) -> Result<(), String> {
    let mut err = io::BufWriter::new(io::stderr().lock());
    let places = crate::diagnostics::finding_places(batch, findings);
    let mut below = BTreeMap::<_, Vec<_>>::new();
    for (i, cause) in unresolved.causes.iter().enumerate() {
        if let (Some(cause), false) = (cause, unresolved.waiting[i]) {
            below
                .entry(*cause)
                .or_default()
                .push((&findings[i], places[i]));
        }
    }
    for (i, (d, &place)) in findings.iter().zip(&places).enumerate() {
        if unresolved.waiting[i] || unresolved.causes[i].is_some() {
            continue;
        }
        let path = &batch.documents()[d.source].source.path;
        let location = d
            .span
            .map(|s| format!(" {}:", range(place, s.start, s.end)))
            .unwrap_or_default();
        writeln!(
            err,
            "{path:?}:{location} {} {} {:?}",
            d.severity.name(),
            d.code.rule(),
            d.message
        )
        .map_err(|e| e.to_string())?;
        let checks = below.remove(&i).unwrap_or_default();
        let (names, waits) = unresolved
            .typed
            .get(&i)
            .map_or((&[][..], &[][..]), |(n, w)| (n, w));
        for line in below::following(&checks, names).iter().chain(waits) {
            writeln!(err, "    {line}").map_err(|e| e.to_string())?;
        }
    }
    err.flush().map_err(|e| e.to_string())
}

#[derive(Default)]
struct Unresolved<'a> {
    /// One JSON row for each wanted name.
    rows: Vec<Value>,
    library: usize,
    /// How many names were not wanted.
    held_back: usize,
    /// The findings that were counted below the name they wait for.
    waiting: Vec<bool>,
    /// For each finding the one that it follows from.
    causes: Vec<Option<usize>>,
    /// By finding the names that follow from it, and the lines about what
    /// waits for these names.
    typed: BTreeMap<usize, (Vec<Place<'a>>, Vec<String>)>,
}

// Write the names without a target that `wanted` selects by document and spelling.
// The rows also have those that are only counted here: of the libraries, and
// what waits for another name.
fn report_unresolved<'a>(
    batch: &'a Batch,
    shown: Shown,
    findings: &[Diagnostic],
    wanted: impl Fn(usize, &str) -> bool,
) -> Result<Unresolved<'a>, String> {
    let mut counts = Unresolved {
        waiting: vec![false; findings.len()],
        causes: match shown.all {
            true => vec![None; findings.len()],
            false => batch.causes(findings).map_err(|e| e.to_string())?,
        },
        ..Unresolved::default()
    };
    let mut missing = Vec::new();
    let mut held_back = HashSet::new();
    for (index, site) in batch.unbound_references().map_err(|e| e.to_string())? {
        let (file, _) = batch
            .location(site.owner)
            .map_err(|e| format!("Invalid reference owner ({e:?})"))?;
        let owner = batch
            .kind(site.owner)
            .map_err(|e| format!("Invalid reference owner ({e:?})"))?;
        if wanted(file, &site.text) {
            missing.push((file, site, owner, index));
        } else {
            held_back.insert(index);
        }
    }
    counts.held_back = held_back.len();
    missing.sort_by_key(|(file, site, ..)| (*file, site.span.start, site.span.end));
    let in_library = |file: usize| batch.documents()[file].source.role == SourceRole::Library;
    counts.library = missing
        .iter()
        .filter(|(file, ..)| in_library(*file))
        .count();
    let conflicts = batch.reference_conflicts().map_err(|e| e.to_string())?;
    // The name that comes first, if this one waits for it.
    let first = |index| conflicts.get(&index)?.iter().find_map(|c| c.waits_for);
    // A rejected file can declare the first name and still not this one.
    let waits_for = |index| first(index).filter(|cause| !shown.all && !held_back.contains(cause));
    let hidden = |file| !shown.libraries && in_library(file);
    let library = batch.has_standard_library().map_err(|e| e.to_string())?;
    // The packages that can be those of the missing library, by reference.
    let mut absent = BTreeMap::new();
    if !library {
        for &(file, _, _, index) in &missing {
            let reasons = conflicts.get(&index).map_or(&[][..], Vec::as_slice);
            let package = batch.absent_package(index, reasons);
            if let (Some(package), false) = (package.map_err(|e| e.to_string())?, hidden(file)) {
                absent.insert(index, package);
            }
        }
    }
    let mut unlisted = below::Unlisted::default();
    let mut waiting = BTreeMap::<&str, Waiting>::new();
    let text = |index: usize| batch.references()[index].text.as_str();
    let own = missing.iter().filter(|(.., index)| first(*index).is_none());
    let own: HashSet<_> = own.map(|(_, site, ..)| site.text.as_str()).collect();
    for &(_, site, _, index) in missing.iter().filter(|(file, ..)| !hidden(*file)) {
        let cause = waits_for(index);
        if !shown.all
            && (absent.contains_key(&index) || cause.is_some_and(|c| absent.contains_key(&c)))
        {
            unlisted.names += 1;
        } else if let Some(cause) = cause {
            let waiting = waiting.entry(text(cause)).or_default();
            waiting.names += 1;
            let name = site.text.as_str();
            let nowhere = conflicts[&index].iter().any(|c| c.nowhere);
            if nowhere && !own.contains(name) && !waiting.nowhere.contains(&name) {
                waiting.nowhere.push(name);
            }
        }
    }
    if !shown.all {
        let undecided = findings.iter().enumerate();
        let undecided = undecided.filter(|(_, d)| d.severity == Severity::Undecided);
        let (undecided, elements): (Vec<_>, Vec<_>) =
            undecided.map(|(i, d)| (i, d.element)).unzip();
        let causes = batch.missing_references(&elements);
        for (finding, cause) in undecided
            .into_iter()
            .zip(causes.map_err(|e| e.to_string())?)
        {
            if let Some(cause) = cause {
                let cause = first(cause).unwrap_or(cause);
                if absent.contains_key(&cause) {
                    continue;
                }
                waiting.entry(text(cause)).or_default().checks += 1;
                counts.waiting[finding] = true;
            }
        }
    }
    if !library && !shown.all {
        for (i, d) in findings.iter().enumerate() {
            if d.rests_on_library() && !std::mem::replace(&mut counts.waiting[i], true) {
                unlisted.checks += 1;
                unlisted.errors += usize::from(d.severity == Severity::Error);
            }
        }
    }
    let mut err = io::BufWriter::new(io::stderr().lock());
    if !library && (!findings.is_empty() || !absent.is_empty()) {
        writeln!(
            err,
            "The standard library is not loaded. Names such as ISQ, SI and ScalarValues come \
             from it, and most checks need it: --library DIRECTORY."
        )
        .map_err(|e| e.to_string())?;
        let packages = absent.values().filter(|_| !shown.all);
        for line in unlisted.lines(packages) {
            writeln!(err, "    {line}").map_err(|e| e.to_string())?;
        }
    }
    let starts: Vec<_> = missing
        .iter()
        .map(|(file, site, ..)| (*file, site.span.start as usize))
        .collect();
    let places = crate::input::places(batch, &starts);
    let listed = missing.iter().zip(&places);
    let listed = listed.filter(|((file, .., index), _)| {
        !hidden(*file) && waits_for(*index).is_none() && (shown.all || !absent.contains_key(index))
    });
    let mut below = grouped(batch, shown, findings, &conflicts, listed, &mut counts)?;
    for ((file, site, kind, index), place) in missing.into_iter().zip(places) {
        let source = &batch.documents()[file].source;
        let path = &source.path;
        counts.rows.push(json!({
            "file": crate::display_path(path),
            "role": crate::input::role(source),
            "line": place.map(|p| p.line),
            "column": place.map(|p| p.column),
            "start_byte": site.span.start,
            "end_byte": site.span.end,
            "text": site.text,
            "metaclass": kind.name(),
            "property": site.field.name(),
            "expected": site.expected.name(),
        }));
        let Some((more, package)) = below.remove(&index) else {
            continue;
        };
        write!(
            err,
            "{path:?}: {}: unresolved {:?} at {}.{}[{}] (expected {})",
            range(place, site.span.start, site.span.end),
            site.text,
            kind.name(),
            site.field.name(),
            site.position,
            // The definition is what the user writes and declares.
            site.expected.name().trim_start_matches("Conjugated"),
        )
        .map_err(|e| e.to_string())?;
        for cause in conflicts.get(&index).into_iter().flatten() {
            write!(err, " {cause}").map_err(|e| e.to_string())?;
        }
        writeln!(err).map_err(|e| e.to_string())?;
        let first = Place {
            name: &site.text,
            file,
            at: place,
        };
        let file_name =
            |file: usize| crate::display_path(&batch.documents()[file].source.path).into_owned();
        let mut lines = below::repeated(&first, &more, package, file_name);
        lines.extend(below::waiting(
            &names_of(std::iter::once(&first).chain(&more)),
            &mut waiting,
        ));
        for line in lines {
            writeln!(err, "    {line}").map_err(|e| e.to_string())?;
        }
    }
    for (names, lines) in counts.typed.values_mut() {
        *lines = below::waiting(&names_of(names.iter()), &mut waiting);
    }
    // The name itself is in a library or could not be checked.
    while let Some(name) = waiting.keys().next().copied() {
        for line in below::waiting(&[name], &mut waiting) {
            writeln!(err, "{line}").map_err(|e| e.to_string())?;
        }
    }
    if counts.library > 0 && !shown.libraries {
        let names = counts.library;
        let noun = if names == 1 { "name" } else { "names" };
        writeln!(
            err,
            "{names} unresolved {noun} in the libraries (--include-libraries lists them)"
        )
        .map_err(|e| e.to_string())?;
    }
    err.flush().map_err(|e| e.to_string())?;
    Ok(counts)
}

fn names_of<'p, 'a: 'p>(places: impl Iterator<Item = &'p Place<'a>>) -> Vec<&'a str> {
    let mut names = Vec::new();
    for place in places {
        if !names.contains(&place.name) {
            names.push(place.name);
        }
    }
    names
}

type Missing<'a> = (usize, &'a Site, Kind, usize);

// For each name that gets a line of its own, by its index: the other names that
// are missing for the same reason, and the package that has them. Names that
// follow from a type of the wrong kind go to that finding.
#[allow(clippy::type_complexity)]
fn grouped<'a: 'm, 'c, 'm>(
    batch: &'a Batch,
    shown: Shown,
    findings: &[Diagnostic],
    conflicts: &'c BTreeMap<usize, Vec<ImportConflict>>,
    listed: impl Iterator<Item = (&'m Missing<'a>, &'m Option<sysml_syntax::Position>)>,
    counts: &mut Unresolved<'a>,
) -> Result<BTreeMap<usize, (Vec<Place<'a>>, Option<&'c str>)>, String> {
    let types = findings
        .iter()
        .enumerate()
        .filter(|(i, d)| d.is_wrong_type() && !counts.waiting[*i]);
    let types: HashMap<_, _> = types.map(|(i, d)| (d.element, i)).collect();
    let mut first = HashMap::new();
    let mut groups = BTreeMap::<_, (Vec<_>, _)>::new();
    for (&(file, site, _, index), &at) in listed {
        let found = conflicts.get(&index).map_or(&[][..], Vec::as_slice);
        let package = found.iter().find_map(|c| c.package.as_deref());
        if !shown.all {
            let place = Place {
                name: &site.text,
                file,
                at,
            };
            let owner = batch.redefining_type(index).map_err(|e| e.to_string())?;
            if let Some(&finding) = owner.and_then(|owner| types.get(&owner)) {
                counts.typed.entry(finding).or_default().0.push(place);
                continue;
            }
            // Each file needs its own import. A declaration is missing once.
            let key = match package {
                Some(package) => (Some(file), package, &[][..]),
                None => (None, site.text.as_str(), found),
            };
            if let Some(first) = first.get(&key) {
                let (more, _) = groups.entry(*first).or_default();
                more.push(place);
                continue;
            }
            first.insert(key, index);
        }
        groups.insert(index, (Vec::new(), package));
    }
    Ok(groups)
}

/// Report unresolved names and, without JSON output, the counts.
fn report<'a>(
    batch: &'a Batch,
    shown: Shown,
    findings: &[Diagnostic],
    elements: usize,
    expanded: bool,
    json: bool,
) -> Result<Unresolved<'a>, String> {
    let library_files = batch
        .documents()
        .iter()
        .filter(|doc| doc.source.role == SourceRole::Library)
        .count();
    let model_files = batch.documents().len() - library_files;
    let references = batch.references().len();
    let counts = report_unresolved(batch, shown, findings, |_, _| true)?;
    let (unresolved, library_unresolved) = (counts.rows.len(), counts.library);
    let model_unresolved = unresolved - library_unresolved;
    if json {
        return Ok(counts);
    }
    let bound = references - unresolved;
    let suffix = if expanded {
        let generated = batch.generated().len();
        let mut implied = 0;
        for h in batch.generated() {
            if batch
                .is_required(h)
                .map_err(|e| format!("Invalid generated record ({e:?})"))?
            {
                implied += 1;
            }
        }
        format!(" generated={generated} implied={implied}")
    } else {
        String::new()
    };
    crate::output(format_args!(
        "library_files={library_files} model_files={model_files} elements={elements} \
         references={references} bound={bound} unresolved={unresolved} \
         library_unresolved={library_unresolved} model_unresolved={model_unresolved}{suffix}",
    ))?;
    Ok(counts)
}

/// Why a source cannot take part in the batch.
fn source_problem(input: &PreparedSource) -> Option<String> {
    Some(match &input.record().outcome {
        Err(SourceError::Unreadable(error)) => {
            let reason = crate::input::unreadable(&input.record().source.path, error);
            format!("read failed ({reason})")
        }
        Err(SourceError::Rejected(error)) => {
            let failure = input.parse_failure();
            let primary = failure.map(sysml_syntax::ParseFailure::primary_error);
            let error = primary.as_ref().unwrap_or(error);
            let mut message = format!("byte {}: {}", error.1, error.0);
            if let Some(failure) = failure {
                if let Some(first) = failure.diagnostics.first() {
                    message.push_str(&format!(" ({first})"));
                }
                message.push_str(&crate::diagnostics::findings(failure, 1));
            }
            message
        }
        Ok(build) => match build.issues.first() {
            Some(issue) if issue.span == SourceSpan::ABSENT => {
                format!("{} ({})", issue.reason, issue.rule)
            }
            Some(issue) => format!(
                "byte {}: {} ({})",
                issue.span.start, issue.reason, issue.rule
            ),
            None if !build.is_finished() => "incomplete construction".into(),
            None => return None,
        },
    })
}
