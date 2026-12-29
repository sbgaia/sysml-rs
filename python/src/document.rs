//! Source-local data before reference resolution. IDs are indices into one
//! document and cannot be passed to a semantic session.
use pyo3::exceptions::{PyIndexError, PyValueError};
use pyo3::prelude::*;
use sysml_engine::builder::{build, Build, Field, SourceSpan};
use sysml_syntax::Error;

#[pyclass(frozen, module = "sysml_rs")]
pub struct Document(Build);

#[pyclass(frozen, get_all, module = "sysml_rs")]
pub struct SourceElement {
    kind: &'static str,
    owner: Option<u32>,
    declared_name: Option<String>,
    declared_short_name: Option<String>,
    member_name: Option<String>,
    member_short_name: Option<String>,
    span: Option<(u32, u32)>,
}

#[pyclass(frozen, get_all, module = "sysml_rs")]
pub struct ReferenceSite {
    owner: u32,
    field: &'static str,
    expected: &'static str,
    text: String,
    span: (u32, u32),
}

#[pymethods]
impl Document {
    #[getter]
    fn finalized(&self) -> bool {
        self.0.is_finished()
    }
    #[getter]
    fn root(&self) -> Option<u32> {
        self.0.root.map(|id| id.0)
    }
    #[getter]
    fn element_count(&self) -> usize {
        self.0.nodes.len()
    }
    #[getter]
    fn reference_count(&self) -> usize {
        self.0.references.len()
    }
    fn element(&self, index: usize) -> PyResult<SourceElement> {
        let n = self
            .0
            .nodes
            .get(index)
            .ok_or_else(|| PyIndexError::new_err(index))?;
        Ok(SourceElement {
            kind: n.kind.name(),
            owner: n.owner.map(|id| id.0),
            declared_name: n.text(Field::DeclaredName).map(str::to_owned),
            declared_short_name: n.text(Field::DeclaredShortName).map(str::to_owned),
            member_name: n.text(Field::MemberName).map(str::to_owned),
            member_short_name: n.text(Field::MemberShortName).map(str::to_owned),
            span: (n.span != SourceSpan::ABSENT).then_some((n.span.start, n.span.end)),
        })
    }
    fn reference(&self, index: usize) -> PyResult<ReferenceSite> {
        let r = self
            .0
            .references
            .get(index)
            .ok_or_else(|| PyIndexError::new_err(index))?;
        Ok(ReferenceSite {
            owner: r.owner.0,
            field: r.field.name(),
            expected: r.expected.name(),
            text: r.text.clone(),
            span: (r.span.start, r.span.end),
        })
    }
}

/// Construct a single document and retain authored, unresolved references.
#[pyfunction(signature = (language, source, *, finalize=false))]
pub fn build_document(
    py: Python<'_>,
    language: &str,
    source: &[u8],
    finalize: bool,
) -> PyResult<Document> {
    let model = py
        .detach(|| {
            let mut model = build(language, source)?;
            if finalize {
                model.finish();
            }
            Ok(model)
        })
        .map_err(|Error(reason, offset)| PyValueError::new_err((reason, offset)))?;
    if let Some(issue) = model.issues.first() {
        return Err(PyValueError::new_err((
            issue.reason,
            issue.span.start,
            issue.rule,
        )));
    }
    Ok(Document(model))
}
