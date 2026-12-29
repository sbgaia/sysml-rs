//! Errors of the engine as Python exceptions.
use super::{view, Graph, Shared};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyTuple;
use std::sync::Arc;
use sysml_engine::{Error, Handle};

// Keep the reason tokens used by existing Python callers alongside the
// engine's explanation. Syntax errors already include their byte offset.
pub(super) fn error_text(error: Error) -> String {
    match error {
        Error::Syntax(..) => format!("{error} (Syntax)"),
        Error::Foreign => {
            format!("{error} (Foreign). Check for a stale element or a different model.")
        }
        other => format!("{other} ({other:?})"),
    }
}

pub(super) fn failure(error: Error) -> PyErr {
    match error {
        Error::Dirty => PyValueError::new_err("call refresh() after editing"),
        Error::Pending => crate::PendingQueryError::new_err("query pending"),
        e => PyValueError::new_err(error_text(e)),
    }
}

// An edit that resolves every name again takes no other edits before refresh.
pub(super) fn edit_failure(error: Error) -> PyErr {
    match error {
        Error::Pending => failure(Error::Dirty),
        e => failure(e),
    }
}

// Reading a required value that was never set is an unavailable answer.
pub(super) fn unset(error: Error) -> PyErr {
    match error {
        Error::Missing => crate::PendingQueryError::new_err(error_text(error)),
        e => failure(e),
    }
}

/// Add what is known of a pending list to its error. The second read runs
/// only when the first one failed, after its lock was released.
pub(super) fn with_known(
    py: Python<'_>,
    graph: &Arc<Shared>,
    error: PyErr,
    read: impl FnOnce(&Graph) -> sysml_engine::Result<Vec<Handle>>,
) -> PyErr {
    if !error.is_instance_of::<crate::PendingQueryError>(py) {
        return error;
    }
    let known = graph.read().and_then(|g| read(&g).map_err(failure));
    let added = known.and_then(|handles| {
        let views = handles.into_iter().map(|h| view(graph, h));
        let views = PyTuple::new(py, views.collect::<Vec<_>>())?;
        error.value(py).setattr("known", views)
    });
    added.err().unwrap_or(error)
}
