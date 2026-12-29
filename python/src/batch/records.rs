//! The records that the batch hands to Python.
use super::Shared;
use pyo3::prelude::*;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use sysml_engine::Handle;

#[derive(IntoPyObject)]
pub(super) enum Exponent {
    Integer(i128),
    Real(f64),
}
pub(super) type Quantity = (f64, Vec<(BatchElement, Exponent)>);

#[pyclass(frozen, get_all, module = "sysml_rs")]
pub struct BatchDiagnostic {
    pub(super) code: &'static str,
    pub(super) rule: &'static str,
    pub(super) severity: &'static str,
    pub(super) element: BatchElement,
    pub(super) source: usize,
    pub(super) span: Option<(u32, u32)>,
    pub(super) message: String,
    /// The position in the list of the finding that this one follows from.
    pub(super) cause: Option<usize>,
    pub(super) wrong_type: bool,
    pub(super) rests_on_library: bool,
}

#[pyclass(frozen, get_all, module = "sysml_rs")]
pub struct BatchSource {
    pub(super) path: PathBuf,
    pub(super) language: &'static str,
    pub(super) role: &'static str,
    pub(super) root: BatchElement,
    pub(super) element_count: usize,
}

#[pyclass(frozen, get_all, module = "sysml_rs")]
pub struct BatchReference {
    pub(super) argument_pending: bool,
    pub(super) owner: BatchElement,
    pub(super) field: &'static str,
    pub(super) position: usize,
    pub(super) revision: u32,
    pub(super) expected: &'static str,
    pub(super) text: String,
    pub(super) span: (u32, u32),
    pub(super) target: Option<BatchElement>,
}

/// A read-only element that keeps its graph alive. Equality and hashing use
/// the session-qualified handle. Two loads of one file have distinct elements.
#[pyclass(frozen, eq, hash, module = "sysml_rs")]
#[derive(Clone)]
pub struct BatchElement {
    pub(super) graph: Arc<Shared>,
    pub(super) handle: Handle,
}

impl PartialEq for BatchElement {
    fn eq(&self, other: &Self) -> bool {
        self.handle == other.handle
    }
}

impl Hash for BatchElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.handle.hash(state);
    }
}

impl BatchElement {
    pub(crate) fn related(&self, handle: Handle) -> Self {
        view(&self.graph, handle)
    }

    // Say which name keeps the filters of this package or view undecided.
    pub(super) fn name_filter(&self, py: Python<'_>, error: PyErr) -> PyErr {
        if error.is_instance_of::<crate::PendingQueryError>(py) {
            if let Ok(graph) = self.graph.read() {
                if let Ok(Some(name)) = graph.unresolved_filter(self.handle) {
                    let text = format!("query pending: unresolved name '{name}' in a filter");
                    return crate::PendingQueryError::new_err(text);
                }
            }
        }
        error
    }

    pub(crate) fn unresolved_name(&self) -> PyResult<Option<String>> {
        let graph = self.graph.read()?;
        let name = graph.unresolved_name(self.handle);
        Ok(name.map_err(super::failure)?.map(str::to_owned))
    }
}

pub(super) fn view(graph: &Arc<Shared>, handle: Handle) -> BatchElement {
    BatchElement {
        graph: Arc::clone(graph),
        handle,
    }
}
