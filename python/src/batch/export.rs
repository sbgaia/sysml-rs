//! Stream a single locked graph snapshot, or return it as Python bytes.
use super::{failure, poisoned, Batch, Graph};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyBytes;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use sysml_engine::batch::{Contents, Derived, EditState, OpenReferences};
use sysml_engine::builder::Field;
use sysml_engine::sources::SourceRole;

/// What an export has.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Content {
    /// All elements in the present state of completion.
    Current,
    /// Likewise, without those of the library sources.
    Model,
    Source,
    Expanded,
}

impl Content {
    pub(super) fn current(include_libraries: bool) -> Self {
        match include_libraries {
            true => Self::Current,
            false => Self::Model,
        }
    }
}

// The final flush is part of the promotion transaction. Publish only after
// the complete JSON has reached the staging file.
struct StagedFile<'a> {
    file: std::fs::File,
    path: &'a Path,
    destination: Option<(PathBuf, bool)>,
}

fn named(path: &Path) -> impl Fn(io::Error) -> io::Error + '_ {
    move |error| io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

impl Write for StagedFile<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.file.write(data).map_err(|error| {
            // A new file is staged beside its target, which is what the caller knows.
            let path = match &self.destination {
                Some((target, false)) => target,
                _ => self.path,
            };
            named(path)(error)
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()?;
        if let Some((target, existing)) = self.destination.take() {
            if existing {
                // Preserve permissions and follow links, as for an in-place write.
                let mut input = std::fs::File::open(self.path).map_err(named(self.path))?;
                let mut output = std::fs::File::create(&target).map_err(named(&target))?;
                io::copy(&mut input, &mut output).map_err(named(&target))?;
            } else {
                std::fs::rename(self.path, &target).map_err(named(&target))?;
            }
        }
        Ok(())
    }
}

impl Batch {
    pub(super) fn write_file(
        &self,
        path: PathBuf,
        allow_unresolved: bool,
        references: Option<bool>,
        content: Content,
        destination: Option<(PathBuf, bool)>,
    ) -> PyResult<()> {
        // An unavailable destination must not promote a partial graph.
        let file = std::fs::File::create_new(&path).map_err(named(&path))?;
        let staged = StagedFile {
            file,
            path: &path,
            destination,
        };
        let result = self.export_graph(
            &mut BufWriter::new(staged),
            allow_unresolved,
            references,
            content,
        );
        if result.is_err() {
            // Report the original error even if the new file cannot be removed.
            let _ = std::fs::remove_file(&path);
        }
        result
    }

    fn export_graph(
        &self,
        out: &mut impl Write,
        allow_unresolved: bool,
        references: Option<bool>,
        content: Content,
    ) -> PyResult<()> {
        let graph = self.graph.read()?;
        let open = treatment(&graph, allow_unresolved, references, content)?;
        let promotes = content != Content::Source && graph.is_partially_expanded();
        if content != Content::Model && !promotes {
            return write_json(&graph, out, open, content);
        }
        drop(graph);
        let mut graph = self.graph.0.write().map_err(poisoned)?;
        let open = treatment(&graph, allow_unresolved, references, content)?;
        if content == Content::Model {
            let written = graph.write_model_json(out, open);
            return written.and_then(|_| out.flush()).map_err(export_error);
        }
        if graph.is_partially_expanded() {
            graph
                .write_promoted_json_as(out, open)
                .map(drop)
                .map_err(export_error)
        } else {
            write_json(&graph, out, open, content)
        }
    }

    pub(super) fn export<'py>(
        &self,
        py: Python<'py>,
        allow_unresolved: bool,
        references: Option<bool>,
        content: Content,
    ) -> PyResult<Bound<'py, PyBytes>> {
        let bytes = py.detach(|| {
            let mut out = Vec::new();
            self.export_graph(&mut out, allow_unresolved, references, content)?;
            Ok::<_, PyErr>(out)
        })?;
        python_bytes(py, &bytes)
    }
}

/// A MemoryError if there is no room for them, where [PyBytes::new] panics.
pub(crate) fn python_bytes<'py>(py: Python<'py>, data: &[u8]) -> PyResult<Bound<'py, PyBytes>> {
    PyBytes::new_with(py, data.len(), |out| {
        out.copy_from_slice(data);
        Ok(())
    })
}

fn is_open(graph: &Graph) -> bool {
    graph.references().iter().any(|site| site.target.is_none())
}

fn has_open_models(graph: &Graph) -> bool {
    let sources = graph.documents().iter().enumerate();
    let mut models = sources.filter(|(_, doc)| doc.source.role == SourceRole::Model);
    models.any(|(file, _)| {
        let sites = graph.reference_range(file).unwrap_or_default();
        let sites = &graph.references()[sites];
        sites.iter().any(|site| site.target.is_none())
    })
}

// A closed model is written in the strict format unless text is requested. If
// completion left something undecided, no text can tell why, but flags that
// depend on it have no answer. Without the library, the texts tell which
// element another library lacks, and its open names are not lost.
fn treatment(
    graph: &Graph,
    allow_unresolved: bool,
    references: Option<bool>,
    content: Content,
) -> PyResult<OpenReferences> {
    Ok(match references {
        Some(true) => OpenReferences::Kept,
        None if content == Content::Model && !allow_unresolved => OpenReferences::Kept,
        _ if content == Content::Model && is_open(graph) && !has_open_models(graph) => {
            OpenReferences::Dropped
        }
        _ if !is_open(graph) && graph.is_undecided() => OpenReferences::Dropped,
        _ if !is_open(graph) => OpenReferences::Strict,
        _ if allow_unresolved => OpenReferences::Dropped,
        None => OpenReferences::Kept,
        Some(false) => {
            return Err(PyValueError::new_err(
                "unresolved references would lose their spelling",
            ))
        }
    })
}

fn write_json(
    graph: &Graph,
    out: &mut impl Write,
    open: OpenReferences,
    content: Content,
) -> PyResult<()> {
    // Read the completion state under the same guard as the export.
    if content == Content::Expanded || content != Content::Source && graph.is_expanded() {
        graph.write_expanded_json_as(out, open)
    } else {
        graph.write_source_json_as(out, open)
    }
    .and_then(|_| out.flush())
    .map_err(export_error)
}

pub(super) fn export_error(error: io::Error) -> PyErr {
    if error.kind() == io::ErrorKind::InvalidData {
        PyValueError::new_err(error.to_string())
    } else {
        error.into()
    }
}

pub(super) fn snapshot(graph: &Graph, references: Option<bool>) -> PyResult<Graph> {
    if references.unwrap_or_else(|| is_open(graph)) {
        graph.explicit_snapshot_with_references()
    } else {
        graph.explicit_snapshot()
    }
    .map_err(failure)
}

/// Implicit multiplicities by position, then the positions and ends that
/// wait for an assignment.
pub(super) type EditRows = (Vec<[usize; 3]>, Vec<(usize, String)>);

pub(super) fn edit_rows(state: EditState) -> EditRows {
    let ends = state.empty_ends.into_iter();
    (
        state.implicit_multiplicities,
        ends.map(|(i, field)| (i, field.name().to_owned()))
            .collect(),
    )
}

pub(super) fn edits(rows: Option<EditRows>) -> PyResult<EditState> {
    let (implicit_multiplicities, ends) = rows.unwrap_or_default();
    let end = |(index, name): (usize, String)| match name.as_str() {
        "source" => Ok((index, Field::Source)),
        "target" => Ok((index, Field::Target)),
        _ => Err(PyValueError::new_err("an empty end is source or target")),
    };
    Ok(EditState {
        implicit_multiplicities,
        empty_ends: ends.into_iter().map(end).collect::<PyResult<_>>()?,
    })
}

/// Write these documents in the standard JSON serialization, each from the
/// same state of the model. `derived` is None to leave out unknown values.
#[pyfunction]
pub fn _standard_json<'py>(
    py: Python<'py>,
    batch: &Batch,
    documents: Vec<usize>,
    derived: Option<bool>,
    implied: bool,
) -> PyResult<Vec<Bound<'py, PyBytes>>> {
    let derived = match derived {
        None => Derived::Known,
        Some(true) => Derived::All,
        Some(false) => Derived::Omitted,
    };
    let files = py.detach(|| {
        let mut graph = batch.graph.0.write().map_err(poisoned)?;
        if implied && !batch.editable && !graph.is_expanded() {
            return Err(PyValueError::new_err(
                "load with expand=True or editable=True to write implied relationships",
            ));
        }
        graph
            .standard_json(Contents { derived, implied }, |standard| {
                let write = |document| {
                    let mut out = Vec::new();
                    standard.write(document, &mut out)?;
                    Ok(out)
                };
                documents
                    .into_iter()
                    .map(write)
                    .collect::<io::Result<Vec<_>>>()
            })
            .map_err(export_error)
    })?;
    files.iter().map(|data| python_bytes(py, data)).collect()
}
