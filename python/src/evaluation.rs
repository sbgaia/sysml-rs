//! Preserve the difference between null, an unavailable function and a
//! calculation outside the supported subset.
use super::batch::BatchElement;
use pyo3::prelude::*;
use pyo3::types::PyComplex;
use pyo3::IntoPyObjectExt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use sysml_engine::batch::evaluation::{Evaluation as Answer, Literal, TransientFeature, UnitPower};

#[pyclass(frozen, module = "sysml_rs")]
pub struct Infinity;

#[pymethods]
impl Infinity {
    fn __repr__(&self) -> &'static str {
        "sysml_rs.INFINITY"
    }
}

/// A calculated quantity in the reference units of the model.
#[pyclass(frozen, module = "sysml_rs")]
pub struct EvaluatedQuantity {
    /// An integer or a real number.
    #[pyo3(get)]
    number: Py<PyAny>,
    units: Vec<(BatchElement, Py<PyAny>)>,
}

#[pymethods]
impl EvaluatedQuantity {
    /// Each reference unit with its nonzero power.
    #[getter]
    fn units(&self, py: Python<'_>) -> Vec<(BatchElement, Py<PyAny>)> {
        let units = self.units.iter();
        units
            .map(|(u, power)| (u.clone(), power.clone_ref(py)))
            .collect()
    }
}

#[pyclass(frozen, module = "sysml_rs")]
pub struct EvaluationTarget {
    #[pyo3(get)]
    ty: Option<BatchElement>,
    #[pyo3(get)]
    kind: &'static str,
    data: Option<Arc<TransientFeature>>,
    owner: BatchElement,
}

// Temporary values share an allocation for the lifetime of an answer.
// Keep an opaque key alive while Python wraps the same instance along
// multiple paths. Only the hash of the address crosses the boundary.
#[pyclass(frozen)]
struct InstanceKey(Arc<TransientFeature>);

#[pymethods]
impl InstanceKey {
    fn __eq__(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    fn __hash__(&self) -> u64 {
        let mut state = DefaultHasher::new();
        Arc::as_ptr(&self.0).hash(&mut state);
        state.finish()
    }
}

type FieldValues = (BatchElement, Vec<Py<PyAny>>);

#[pymethods]
impl EvaluationTarget {
    #[getter]
    fn identity(&self) -> Option<InstanceKey> {
        self.data.clone().map(InstanceKey)
    }

    #[getter]
    fn fields(&self, py: Python<'_>) -> PyResult<Vec<FieldValues>> {
        let Some(TransientFeature::Constructed { fields, .. }) = self.data.as_deref() else {
            return Ok(Vec::new());
        };
        fields
            .iter()
            .map(|(field, values)| {
                Ok((
                    self.owner.related(*field),
                    python_values(py, &self.owner, values)?,
                ))
            })
            .collect()
    }

    #[getter]
    fn open_fields(&self) -> Vec<BatchElement> {
        let Some(TransientFeature::Constructed { open, .. }) = self.data.as_deref() else {
            return Vec::new();
        };
        open.iter()
            .map(|&field| self.owner.related(field))
            .collect()
    }

    #[getter]
    fn values(&self, py: Python<'_>) -> PyResult<Vec<Py<PyAny>>> {
        let values = match self.data.as_deref() {
            Some(TransientFeature::Chain(path)) => path.as_slice(),
            Some(TransientFeature::Invocation { argument, .. }) => std::slice::from_ref(argument),
            _ => &[],
        };
        python_values(py, &self.owner, values)
    }
}

#[pyclass(frozen, module = "sysml_rs")]
pub struct MetaclassFeature {
    #[pyo3(get)]
    element: BatchElement,
}

#[pyclass(frozen, module = "sysml_rs")]
pub struct Evaluation(pub Answer, pub BatchElement);

#[pymethods]
impl Evaluation {
    #[getter]
    fn status(&self) -> &'static str {
        match self.0 {
            Answer::Values(_) => "values",
            Answer::Unbounded => "unbounded",
            Answer::NotEvaluable => "not_evaluable",
            Answer::Unresolved(_) => "unresolved",
            Answer::Unsupported => "unsupported",
            Answer::TooClose => "too_close",
        }
    }

    /// Reference with an unbound target. Available for unresolved results.
    #[getter]
    fn unresolved(&self) -> Option<BatchElement> {
        match self.0 {
            Answer::Unresolved(site) => Some(self.1.related(site)),
            _ => None,
        }
    }

    /// The unresolved name as it is written.
    #[getter]
    fn unresolved_name(&self) -> PyResult<Option<String>> {
        match self.0 {
            Answer::Unresolved(site) => self.1.related(site).unresolved_name(),
            _ => Ok(None),
        }
    }

    #[getter]
    fn values(&self, py: Python<'_>) -> PyResult<Option<Vec<Py<PyAny>>>> {
        let Answer::Values(values) = &self.0 else {
            return Ok(None);
        };
        python_values(py, &self.1, values).map(Some)
    }
}

fn python_values(
    py: Python<'_>,
    owner: &BatchElement,
    values: &[Literal],
) -> PyResult<Vec<Py<PyAny>>> {
    values
        .iter()
        .map(|value| match value {
            Literal::Boolean(v) => v.into_py_any(py),
            Literal::Integer(v) => v.into_py_any(py),
            Literal::BigInteger(v) => v.as_ref().into_py_any(py),
            Literal::Real(v) => v.into_py_any(py),
            Literal::Ratio(v) => v.to_f64().into_py_any(py),
            Literal::Complex(v) => {
                let (re, im) = v.to_f64().ok_or_else(|| {
                    pyo3::exceptions::PyOverflowError::new_err("integer too large for complex")
                })?;
                Ok(PyComplex::from_doubles(py, re, im).into_any().unbind())
            }
            Literal::String(v) => v.into_py_any(py),
            Literal::Element(h) => owner.related(*h).into_py_any(py),
            Literal::Metaclass(h) => MetaclassFeature {
                element: owner.related(*h),
            }
            .into_py_any(py),
            Literal::Target(h) => EvaluationTarget {
                ty: Some(owner.related(*h)),
                kind: "TARGET",
                data: None,
                owner: owner.clone(),
            }
            .into_py_any(py),
            Literal::Quantity(value) => {
                let number = python_values(py, owner, std::slice::from_ref(&value.number))?;
                let units = value.units.iter().map(|&(unit, power)| {
                    let power = match power {
                        UnitPower::Integer(n) => n.into_py_any(py)?,
                        UnitPower::Real(n) => n.into_py_any(py)?,
                    };
                    Ok((owner.related(unit), power))
                });
                EvaluatedQuantity {
                    number: number.into_iter().next().unwrap_or_else(|| py.None()),
                    units: units.collect::<PyResult<_>>()?,
                }
                .into_py_any(py)
            }
            Literal::Transient(value) => {
                let (kind, ty) = match value.as_ref() {
                    TransientFeature::EmptyTarget => ("TARGET", None),
                    TransientFeature::Chain(_) => ("CHAIN", None),
                    TransientFeature::Constructed { result, .. } => {
                        ("TARGET", Some(owner.related(*result)))
                    }
                    TransientFeature::Invocation { body, .. } => {
                        ("INVOCATION", Some(owner.related(*body)))
                    }
                };
                EvaluationTarget {
                    ty,
                    kind,
                    data: Some(value.clone()),
                    owner: owner.clone(),
                }
                .into_py_any(py)
            }
            Literal::Infinity => Ok(py.import("sysml_rs._native")?.getattr("INFINITY")?.unbind()),
        })
        .collect()
}
