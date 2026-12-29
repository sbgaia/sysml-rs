//! A typed interchange document has identities, storage order and the text
//! of any lexical references, with no source files.
use crate::batch::python_bytes;
use pyo3::exceptions::{PyIndexError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;
use sysml_engine::batch::Interchange as Graph;
use sysml_engine::builder::{BuildRecord, Id};

#[pyclass(frozen, module = "sysml_rs")]
pub struct Interchange(Graph);

impl Interchange {
    fn record(&self, index: usize) -> PyResult<&BuildRecord> {
        self.0
            .records()
            .get(index)
            .ok_or_else(|| PyIndexError::new_err(index))
    }
}

#[pymethods]
impl Interchange {
    fn __len__(&self) -> usize {
        self.0.records().len()
    }

    fn identity(&self, index: usize) -> PyResult<&str> {
        u32::try_from(index)
            .ok()
            .and_then(|i| self.0.identity(Id(i)))
            .ok_or_else(|| PyIndexError::new_err(index))
    }

    fn kind(&self, index: usize) -> PyResult<&'static str> {
        Ok(self.record(index)?.kind.name())
    }

    /// The local index of the containing record, if any.
    fn parent(&self, index: usize) -> PyResult<Option<u32>> {
        Ok(self.record(index)?.owner.map(|id| id.0))
    }

    fn find(&self, identity: &str) -> Option<u32> {
        self.0.find(identity).map(|id| id.0)
    }

    fn to_json<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyBytes>> {
        let bytes = py
            .detach(|| {
                let mut out = Vec::new();
                self.0.write_source_json(&mut out)?;
                Ok::<_, std::io::Error>(out)
            })
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        python_bytes(py, &bytes)
    }
}

/// Read a complete array of element envelopes from UTF-8 bytes. Records may
/// carry the text of their references in a trailing `@unresolved` member.
#[pyfunction]
pub fn read_json(py: Python<'_>, data: &[u8]) -> PyResult<Interchange> {
    py.detach(|| Graph::read_with_references(data))
        .map(Interchange)
        .map_err(|e| PyValueError::new_err(e.to_string()))
}
