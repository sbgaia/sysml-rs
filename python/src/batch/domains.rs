//! The domains, directions and products of features, and what a type can
//! access. Functions, since Python methods of a class share one block.
use super::element::name_error;
use super::errors::with_known;
use super::{Batch, BatchElement};
use pyo3::prelude::*;
use sysml_engine::Kind;

#[pyfunction]
pub fn _direction_of(
    batch: &Batch,
    py: Python<'_>,
    receiver: &BatchElement,
    feature: &BatchElement,
    excluded: Vec<PyRef<'_, BatchElement>>,
) -> PyResult<Option<String>> {
    let excluded: Vec<_> = excluded.iter().map(|n| n.handle).collect();
    py.detach(|| {
        batch.type_query(receiver.handle, |g| {
            g.direction_of_excluding(receiver.handle, feature.handle, &excluded)
                .map(|d| d.map(str::to_owned))
        })
    })
}

#[pyfunction]
pub fn _is_cartesian_product(
    batch: &Batch,
    py: Python<'_>,
    feature: &BatchElement,
) -> PyResult<bool> {
    py.detach(|| batch.type_query(feature.handle, |g| g.answer_is_product(feature.handle)))
}

#[pyfunction]
pub fn _multiplicities(
    batch: &Batch,
    py: Python<'_>,
    owner: &BatchElement,
) -> PyResult<Vec<BatchElement>> {
    batch
        .query_many(py, |g| g.multiplicities(owner.handle))
        .map_err(|e| {
            with_known(py, &batch.graph, e, |g| {
                g.known_multiplicities(owner.handle)
            })
        })
}

#[pyfunction]
pub fn _as_cartesian_product(
    batch: &Batch,
    py: Python<'_>,
    feature: &BatchElement,
) -> PyResult<Vec<BatchElement>> {
    batch.type_views(py, feature.handle, |g| g.answer_product(feature.handle))
}

#[pyfunction]
pub fn _can_access(
    batch: &Batch,
    py: Python<'_>,
    source: &BatchElement,
    target: &BatchElement,
) -> PyResult<bool> {
    py.detach(|| {
        batch.type_query(source.handle, |g| {
            g.can_access(source.handle, target.handle)
        })
    })
}

#[pyfunction]
pub fn _subsets_chain(
    batch: &Batch,
    py: Python<'_>,
    source: &BatchElement,
    first: &BatchElement,
    second: &BatchElement,
) -> PyResult<bool> {
    py.detach(|| {
        batch.type_query(source.handle, |g| {
            g.subsets_chain(source.handle, first.handle, second.handle)
        })
    })
}

#[pyfunction]
pub fn _is_featured_within(
    batch: &Batch,
    py: Python<'_>,
    feature: &BatchElement,
    context: Option<&BatchElement>,
) -> PyResult<bool> {
    py.detach(|| {
        batch.domain_query(feature.handle, context.map(|t| t.handle), |g| {
            g.is_featured_within(feature.handle, context.map(|t| t.handle))
        })
    })
}

#[pyfunction]
pub fn _is_featuring_type(
    batch: &Batch,
    py: Python<'_>,
    feature: &BatchElement,
    candidate: &BatchElement,
) -> PyResult<bool> {
    py.detach(|| {
        batch.domain_query(feature.handle, Some(candidate.handle), |g| {
            g.is_featuring_type(feature.handle, candidate.handle)
        })
    })
}

#[pyfunction]
pub fn _is_compatible_with(
    batch: &Batch,
    py: Python<'_>,
    receiver: &BatchElement,
    other: &BatchElement,
) -> PyResult<bool> {
    py.detach(|| {
        batch.bound_query(
            |g| g.is_compatible_with(receiver.handle, other.handle),
            name_error,
            |g| {
                if g.kind(receiver.handle)?.is_a(Kind::Feature)
                    && g.kind(other.handle)?.is_a(Kind::Feature)
                {
                    g.complete_domain_inputs(receiver.handle, other.handle)
                } else {
                    g.complete_memberships(receiver.handle)
                }
            },
        )
    })
}
