//! Strict batch loads and the partial-load catalog for Python model views.
use super::{export, failure, Batch, Graph, Shared};
use pyo3::exceptions::{PyOSError, PyTypeError, PyUserWarning, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use sysml_engine::batch::{
    Difference, ImpliedDifference, Interchange, Layout, Library as BoundLibrary, LibraryInput,
    LoadError, ModelInput, Reopened, RestoreError, StandardFile,
};
use sysml_engine::builder::SourceSpan;
use sysml_engine::sources::{
    discover_library, discover_readable, prepare_buffers, prepare_files, PreparedSource, Source,
    SourceError, SourceRole,
};

/// An error for this path. Python writes the number and the path of a system error.
fn path_error(path: &Path, error: std::io::Error) -> PyErr {
    let Some(code) = error.raw_os_error() else {
        return std::io::Error::new(error.kind(), format!("{}: {error}", path.display())).into();
    };
    let text = error.to_string();
    let text = text.strip_suffix(&format!(" (os error {code})"));
    PyOSError::new_err((code, text.map(str::to_owned), path.to_owned()))
}

/// Parse and bind mixed KerML and SysML files. A local library directory is
/// optional and precedes the models. Zero threads selects available parallelism.
#[pyfunction(signature = (paths=Vec::new(), *, library=None, threads=0, expand=false, editable=false), text_signature = "(paths=(), *, library=None, threads=0, expand=False, editable=False)")]
pub fn load_batch(
    py: Python<'_>,
    paths: Vec<PathBuf>,
    library: Option<PathBuf>,
    threads: usize,
    expand: bool,
    editable: bool,
) -> PyResult<Batch> {
    py.detach(move || {
        let libraries = library
            .as_deref()
            .map(|path| discover_library(path).map_err(|error| path_error(path, error)))
            .transpose()?
            .unwrap_or_default();
        let graph =
            Graph::load_files(&paths, &libraries, threads).map_err(|error| match error {
                LoadError::Input(e) => PyValueError::new_err(e.to_string()),
                LoadError::Source(path, SourceError::Unreadable(e)) => path_error(&path, e),
                LoadError::Source(path, SourceError::Rejected(e)) => {
                    PyValueError::new_err((e.0, e.1, path))
                }
                LoadError::Parse(path, details) => {
                    PyValueError::new_err((details.error.0, details.error.1, path))
                }
                LoadError::Construction(path, issue) => {
                    PyValueError::new_err((issue.reason, issue.span.start, path))
                }
                LoadError::Engine(e) => failure(e),
            })?;
        wrap_model(graph, expand, editable)
    })
}

fn grammar(language: &str, role: &str) -> PyResult<&'static str> {
    match language {
        "kerml" => Ok("kerml"),
        "sysml" => Ok("sysml"),
        _ => Err(PyValueError::new_err(format!(
            "expected kerml or sysml {role} grammar"
        ))),
    }
}

#[derive(FromPyObject)]
pub enum DocumentLayout {
    Unique(PathBuf, usize),
    Root(PathBuf, usize, usize),
    Language(PathBuf, usize, Option<usize>, String),
}

/// Mount a model with UUID identities. Use label for one document or
/// documents=[(path, original_element_count), ...] for an ordered
/// collection. Include a third item for a model root's zero-based index
/// within its document if a detached Namespace is present. A fourth item
/// supplies the model grammar, with None for a unique root.
/// Use created to count appended records separately.
/// Trusted library triples (path, count, grammar) precede the documents.
/// With documents, optionally pass creation_cursor() from the same
/// trusted export to retain the next ordinal even for path-only libraries.
/// Use edit_state from the same trusted layout to keep implicit
/// multiplicities implicit and unfinished relationships unfinished.
/// Use completed for an export written after completion.
/// With a label the records tell the sources and the completion.
/// A derived memberName that disagrees with the model is replaced with a
/// warning if only an implied relationship could confirm it.
/// No files are read. References have lexical sites if the export keeps
/// their text.
/// With a shared library, the data has no library elements of its own.
#[pyfunction(signature = (data, *, label=None, documents=None, libraries=None, created=0, expand=false, editable=false, creation_cursor=None, completed=false, edit_state=None, shared=None))]
#[allow(clippy::too_many_arguments)]
pub fn load_json_batch(
    data: &Bound<'_, PyBytes>,
    label: Option<PathBuf>,
    documents: Option<Vec<DocumentLayout>>,
    libraries: Option<Vec<(PathBuf, usize, String)>>,
    created: usize,
    expand: bool,
    editable: bool,
    creation_cursor: Option<usize>,
    completed: bool,
    edit_state: Option<export::EditRows>,
    shared: Option<Bound<'_, Library>>,
) -> PyResult<Batch> {
    let shared = shared.as_ref().map(Bound::get);
    let py = data.py();
    let data = data.as_bytes();
    let refused = |completed: bool, inferred: bool, error: RestoreError| {
        let model = if completed {
            "a completed"
        } else {
            "an unexpanded"
        };
        let differs = shared.is_some() && error.element_id.is_some();
        let hint = match (differs, inferred) {
            (true, _) => {
                ". Use the library that the model was saved with, or load the text of the \
                 model. Unfinished relationships need the json_layout with \
                 include_edit_state=True"
            }
            (false, true) => {
                ". If the file is intact, pass the json_layout that belongs to it, \
                 with include_edit_state=True for unfinished relationships"
            }
            (false, false) => "",
        };
        PyValueError::new_err(format!(
            "{error} (cannot mount JSON as {model} model, {:?}){hint}",
            error.error
        ))
    };
    let inferred = documents.is_none();
    let (batch, warnings) = py.detach(|| {
        let document = match shared {
            Some(library) => library.0.read_json(data),
            None => Interchange::read_with_references(data),
        }
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
        let layout = match (label, documents) {
            (Some(label), None)
                if created == 0
                    && libraries.is_none()
                    && creation_cursor.is_none()
                    && !completed
                    && edit_state.is_none() =>
            {
                let layout = document.inferred_layout(label);
                layout.map_err(|e| refused(false, true, e))?
            }
            (None, Some(rows)) => Layout {
                sources: sources(libraries.unwrap_or_default(), rows)?,
                created,
                cursor: creation_cursor,
                completed,
                edits: export::edits(edit_state)?,
                inferred: false,
            },
            _ => {
                return Err(PyTypeError::new_err(
                    "use label, or documents with optional created count, creation cursor, completion and edit state",
                ))
            }
        };
        let completed = layout.completed;
        let graph = document.restore(layout);
        let graph = graph.map_err(|e| refused(completed, inferred, e))?;
        let warnings = [
            replaced_names(&graph).map_err(failure)?,
            graph.reopened().and_then(other_completion),
        ];
        Ok::<_, PyErr>((wrap_model(graph, expand, editable)?, warnings))
    })?;
    for message in warnings.into_iter().flatten() {
        // Two Python frames lie between this function and the caller.
        PyErr::warn(py, &py.get_type::<PyUserWarning>(), &message, 3)?;
    }
    Ok(batch)
}

fn other_completion(found: &Reopened) -> Option<CString> {
    let text = format!(
        "this version completes the model otherwise than the file, with {} differences \
         in implied elements and {} in related elements. The model has its own. \
         exchange.reopened_differences lists them",
        found.implied.len(),
        found.ends.len(),
    );
    CString::new(text).ok()
}

fn replaced_names(graph: &Graph) -> sysml_engine::Result<Option<CString>> {
    let names = graph.replaced_names();
    let Some((member, (long, short))) = names.first() else {
        return Ok(None);
    };
    let supplied = long.as_ref().or(short.as_ref()).cloned();
    let text = format!(
        "{} member names disagree with the names this model derives, which count. \
         The first is {:?} on membership {}",
        names.len(),
        supplied.unwrap_or_default(),
        graph.element_id(*member)?,
    );
    // Debug formatting escapes a null character.
    Ok(CString::new(text).ok())
}

fn sources(
    libraries: Vec<(PathBuf, usize, String)>,
    documents: Vec<DocumentLayout>,
) -> PyResult<Vec<(Source, usize, Option<usize>)>> {
    let mut sources = Vec::new();
    for (path, count, language) in libraries {
        let source = Source {
            path,
            role: SourceRole::Library,
            entry: grammar(&language, "library")?,
        };
        sources.push((source, count, None));
    }
    for row in documents {
        let (path, count, root, entry) = match row {
            DocumentLayout::Unique(path, count) => (path, count, None, "json"),
            DocumentLayout::Root(path, count, root) => (path, count, Some(root), "json"),
            DocumentLayout::Language(path, count, root, language) => {
                (path, count, root, grammar(&language, "model")?)
            }
        };
        let source = Source {
            path,
            role: SourceRole::Model,
            entry,
        };
        sources.push((source, count, root));
    }
    Ok(sources)
}

pub(super) fn wrap_model(mut graph: Graph, expand: bool, editable: bool) -> PyResult<Batch> {
    if expand {
        graph.complete().map_err(failure)?;
    }
    Ok(Batch {
        graph: Arc::new(Shared(RwLock::new(graph))),
        editable,
    })
}

// Every attempted source retains its own slot, including rejections.
type SyntaxDetails = (usize, usize, Option<&'static str>, Vec<&'static str>);
type Issue = (&'static str, String, usize, usize, Option<SyntaxDetails>);
type Catalog = Vec<(Vec<Issue>, bool, usize)>;

fn syntax_issue(diagnostic: &sysml_syntax::Diagnostic) -> Issue {
    use sysml_syntax::DiagnosticKind;
    let kind = match diagnostic.kind {
        DiagnosticKind::Encoding => "ENCODING",
        DiagnosticKind::Lexical(_) => "LEXICAL",
        DiagnosticKind::Syntax => "SYNTAX",
    };
    (
        kind,
        diagnostic.to_string(),
        diagnostic.start,
        diagnostic.end,
        Some((
            diagnostic.line,
            diagnostic.column,
            diagnostic.found,
            diagnostic.expected.clone(),
        )),
    )
}

type DifferenceRow = (String, &'static str, String, Option<String>);
type ImpliedRow = (String, String, &'static str, Option<String>, bool);

fn difference_row(d: Difference) -> DifferenceRow {
    (d.element_id.to_string(), d.property, d.stated, d.computed)
}

fn implied_row(d: ImpliedDifference) -> ImpliedRow {
    let target = d.target_id.map(|id| id.to_string());
    let [element, owner] = [d.element_id, d.owner_id].map(|id| id.to_string());
    (element, owner, d.kind.name(), target, d.in_file)
}

/// How a completed file that was loaded differs from the model.
#[pyfunction]
pub fn _reopened(batch: &Batch) -> PyResult<(Vec<DifferenceRow>, Vec<ImpliedRow>)> {
    let graph = batch.graph.read()?;
    let found = graph.reopened().cloned().unwrap_or_default();
    Ok((
        found.ends.into_iter().map(difference_row).collect(),
        found.implied.into_iter().map(implied_row).collect(),
    ))
}

type Report = (
    Vec<DifferenceRow>,
    Vec<ImpliedRow>,
    Vec<(String, String)>,
    Vec<(String, &'static str, String, String)>,
    bool,
);

/// Load textual sources, from a path or from bytes, and add standard JSON
/// files. The flag marks the sources of used projects, which a shared library
/// precedes.
#[pyfunction]
pub fn _load_exchange(
    py: Python<'_>,
    texts: Vec<(PathBuf, Option<Bound<'_, PyBytes>>, bool)>,
    files: Vec<(PathBuf, Bound<'_, PyBytes>, bool)>,
    shared: Option<Bound<'_, Library>>,
    editable: bool,
) -> PyResult<(Batch, Report)> {
    let shared = shared.as_ref().map(Bound::get);
    let role = |used| match used {
        true => SourceRole::Library,
        false => SourceRole::Model,
    };
    let texts: Vec<_> = texts
        .iter()
        .map(|(path, data, used)| (path, data.as_ref().map(|d| d.as_bytes()), *used))
        .collect();
    let files: Vec<_> = files
        .iter()
        .map(|(path, data, used)| StandardFile {
            source: Source {
                path: path.clone(),
                role: role(*used),
                entry: "json",
            },
            data: data.as_bytes(),
        })
        .collect();
    py.detach(move || {
        let refused = |error: String| PyValueError::new_err(error);
        let mut records = Vec::new();
        for used in [true, false] {
            let chosen = || texts.iter().filter(move |t| t.2 == used);
            let paths: Vec<_> = chosen()
                .filter(|t| t.1.is_none())
                .map(|t| t.0.clone())
                .collect();
            let (libraries, models) = if used {
                (paths, vec![])
            } else {
                (vec![], paths)
            };
            let read = prepare_files(&libraries, &models, 0);
            records.extend(read.map_err(|e| refused(e.to_string()))?);
            let buffers: Vec<_> = chosen().filter_map(|t| Some((t.0, t.1?))).collect();
            let read = prepare_buffers(&buffers, role(used), 0);
            records.extend(read.map_err(|e| refused(e.to_string()))?);
        }
        let graph = match shared {
            Some(library) => library.0.load_prepared(records),
            None => Graph::from_prepared(records),
        };
        let graph = graph.map_err(|e| refused(e.to_string()))?;
        let (graph, reading) = graph
            .read_standard(files)
            .map_err(|e| refused(e.to_string()))?;
        let differences = reading.differences.into_iter();
        let implied = reading.implied.into_iter();
        let unknown = reading.unknown_members.into_iter();
        let positional = reading.positional.into_iter();
        let report = (
            differences.map(difference_row).collect(),
            implied.map(implied_row).collect(),
            unknown.map(|(id, key)| (id.to_string(), key)).collect(),
            positional
                .map(|r| {
                    let [element, target] = [r.element_id, r.target_id].map(|id| id.to_string());
                    (element, r.property, target, r.found)
                })
                .collect(),
            reading.unchecked,
        );
        Ok((wrap_model(graph, false, editable)?, report))
    })
}

/// The sources without problems, and what is to be said about each source.
fn admit(records: Vec<PreparedSource>) -> (Vec<PreparedSource>, Catalog) {
    let mut catalog = Vec::with_capacity(records.len());
    let mut successful = Vec::with_capacity(records.len());
    for record in records {
        if let Some(failure) = record.parse_failure() {
            if !failure.diagnostics.is_empty() {
                let issues = failure.diagnostics.iter().map(syntax_issue).collect();
                catalog.push((issues, failure.truncated, 0));
                continue;
            }
        }
        let mut dropped = 0;
        let issues = match &record.record().outcome {
            Err(SourceError::Unreadable(error)) => {
                vec![("READ", error.to_string(), 0, 0, None)]
            }
            Err(SourceError::Rejected(sysml_syntax::Error(reason, offset))) => {
                vec![("CONSTRUCTION", reason.to_string(), *offset, *offset, None)]
            }
            Ok(build) => {
                dropped = build.dropped_references;
                build
                    .issues
                    .iter()
                    .map(|issue| {
                        let span = issue.span;
                        let (start, end) = if span == SourceSpan::ABSENT {
                            (0, 0)
                        } else {
                            (span.start as usize, span.end as usize)
                        };
                        ("CONSTRUCTION", issue.reason.to_string(), start, end, None)
                    })
                    .collect()
            }
        };
        if issues.is_empty() {
            successful.push(record);
        }
        catalog.push((issues, false, dropped));
    }
    (successful, catalog)
}

fn invalid(error: impl ToString) -> PyErr {
    PyValueError::new_err(error.to_string())
}

/// A bound library that any number of models start from.
#[pyclass(frozen, module = "sysml_rs")]
pub struct Library(BoundLibrary);

fn clean_catalog(dropped: Vec<usize>) -> Catalog {
    dropped
        .into_iter()
        .map(|n| (Vec::new(), false, n))
        .collect()
}

// A partial load keeps the rejected source slots but cannot be a snapshot.
fn snapshot_counts(catalog: &Catalog) -> Option<Vec<usize>> {
    catalog
        .iter()
        .map(|(issues, truncated, count)| (issues.is_empty() && !truncated).then_some(*count))
        .collect()
}

fn bind_library(input: LibraryInput, threads: usize) -> PyResult<(BoundLibrary, Catalog)> {
    match input {
        LibraryInput::Cached(library, dropped) => Ok((library, clean_catalog(dropped))),
        LibraryInput::Parsed(records, cache) => {
            let (records, catalog) = admit(records);
            let mut library = BoundLibrary::bind_prepared(records, threads).map_err(invalid)?;
            if let Some(cache) = cache {
                if let Some(counts) = snapshot_counts(&catalog) {
                    let _ = cache.store(&library, &counts);
                    library = cache.identify(library, &counts);
                }
            }
            Ok((library, catalog))
        }
    }
}

#[pyfunction]
pub fn _load_library(
    py: Python<'_>,
    paths: Vec<PathBuf>,
    threads: usize,
    prepare: bool,
) -> PyResult<(Library, Catalog)> {
    py.detach(move || {
        let (library, catalog) = if prepare {
            let (library, dropped) = BoundLibrary::prepare_with_counts(&paths, threads).map_err(
                |error| match error {
                    LoadError::Source(path, SourceError::Unreadable(e)) => path_error(&path, e),
                    LoadError::Input(e) if e.kind() != std::io::ErrorKind::InvalidInput => e.into(),
                    error => invalid(error),
                },
            )?;
            (library, clean_catalog(dropped))
        } else {
            bind_library(
                BoundLibrary::cached_files(&paths, threads).map_err(invalid)?,
                threads,
            )?
        };
        Ok((Library(library), catalog))
    })
}

#[pyfunction]
pub fn _library_status(py: Python<'_>) -> PyResult<(Option<PathBuf>, usize, u64)> {
    let status = py.detach(sysml_engine::library_cache::status)?;
    Ok((status.directory, status.entries, status.bytes))
}

#[pyfunction]
pub fn _library_clear(py: Python<'_>) -> PyResult<usize> {
    Ok(py.detach(sysml_engine::library_cache::clear)?)
}

/// The catalog has the library files unless they are in a shared library.
#[pyfunction]
#[allow(clippy::too_many_arguments)]
pub fn _load_model(
    py: Python<'_>,
    paths: Vec<PathBuf>,
    libraries: Vec<PathBuf>,
    shared: Option<Bound<'_, Library>>,
    threads: usize,
    expand: bool,
    editable: bool,
    memory: Vec<(PathBuf, Bound<'_, PyBytes>)>,
    complete_input: bool,
) -> PyResult<(Batch, Catalog)> {
    let buffers: Vec<_> = memory
        .iter()
        .map(|(name, data)| (name, data.as_bytes()))
        .collect();
    let shared = shared.as_ref().map(Bound::get);
    py.detach(move || {
        // A preloaded library represents the original bytes, even if its files
        // have since changed. In-memory labels need not refer to files at all.
        let (library, records, cache) = if complete_input && !paths.is_empty() && buffers.is_empty()
        {
            let input = match shared {
                Some(library) => library.0.cached_model(&paths, threads),
                None => Graph::cached_files(&paths, &libraries, threads),
            };
            match input.map_err(invalid)? {
                ModelInput::Cached(graph, counts) => {
                    return Ok((wrap_model(*graph, expand, editable)?, clean_catalog(counts)));
                }
                ModelInput::Parsed {
                    library,
                    models,
                    cache,
                } => (library, models, cache),
            }
        } else {
            let library = if libraries.is_empty() {
                None
            } else {
                Some(BoundLibrary::cached_files(&libraries, threads).map_err(invalid)?)
            };
            let mut records = prepare_files(&[], &paths, threads).map_err(invalid)?;
            if !buffers.is_empty() {
                records.extend(
                    prepare_buffers(&buffers, SourceRole::Model, threads).map_err(invalid)?,
                );
            }
            (library, records, None)
        };
        let (records, mut catalog) = admit(records);
        let graph = if let Some(library) = shared {
            let counts = cache.as_ref().and_then(|_| snapshot_counts(&catalog));
            let snapshot = cache.as_deref().zip(counts.as_deref());
            library.0.bind_model(records, threads, snapshot)
        } else {
            let bound = if let Some(input) = library {
                let (library, mut files) = bind_library(input, threads)?;
                files.extend(catalog);
                catalog = files;
                Some(library)
            } else {
                None
            };
            let counts = cache.as_ref().and_then(|_| snapshot_counts(&catalog));
            Graph::bind_snapshot(
                bound,
                records,
                threads,
                cache.as_deref().zip(counts.as_deref()),
            )
        };
        let graph = graph.map_err(|error| match error {
            LoadError::Engine(error) => failure(error),
            error => invalid(error),
        })?;
        Ok((wrap_model(graph, expand, editable)?, catalog))
    })
}

/// The files of a folder, and the folders below it that cannot be read.
#[pyfunction]
#[allow(clippy::type_complexity)]
pub fn _readable_paths(root: PathBuf) -> PyResult<(Vec<PathBuf>, Vec<(PathBuf, String)>)> {
    let (files, closed) = discover_readable(&root).map_err(|error| path_error(&root, error))?;
    let reasons = closed
        .into_iter()
        .map(|(path, error)| (path, error.to_string()));
    Ok((files, reasons.collect()))
}

#[pyfunction]
pub fn _library_paths(root: PathBuf) -> PyResult<Vec<PathBuf>> {
    discover_library(&root).map_err(|error| path_error(&root, error))
}
