//! Keep lock acquisition, pending reads and mutation errors consistent
//! across the Python batch methods.
use super::errors::{edit_failure, unset, with_known};
use super::{element, failure, links, poisoned, view, Batch, BatchElement, Exclusions, Graph};
use pyo3::exceptions::{PyIndexError, PyValueError};
use pyo3::prelude::*;
use sysml_engine::batch::{Edit, ListEdit, MembershipExclusions};
use sysml_engine::builder::Field;
use sysml_engine::{Error, Handle};

pub(super) fn entry<T>(table: &'static [T], slot: usize) -> PyResult<&'static T> {
    table.get(slot).ok_or_else(|| PyIndexError::new_err(slot))
}

impl Batch {
    pub(super) fn handles_of_kind(
        &self,
        name: &str,
        root: Option<&BatchElement>,
    ) -> PyResult<Vec<Handle>> {
        let kind = sysml_engine::Kind::from_name(name)
            .ok_or_else(|| PyValueError::new_err("unknown metaclass"))?;
        let graph = self.graph.read()?;
        match root {
            Some(element) => {
                let found = graph.of_kind_in(element.handle, kind).map_err(failure)?;
                Ok(found.collect())
            }
            None => Ok(graph.of_kind(kind).collect()),
        }
    }

    pub(super) fn membership_views(
        &self,
        py: Python<'_>,
        receiver: Handle,
        (namespaces, types, exclude_implied): Exclusions<'_>,
        read: fn(&Graph, Handle, MembershipExclusions<'_>) -> sysml_engine::Result<Vec<Handle>>,
    ) -> PyResult<Vec<BatchElement>> {
        let namespaces: Vec<_> = namespaces.iter().map(|n| n.handle).collect();
        let types: Vec<_> = types.iter().map(|t| t.handle).collect();
        let excluded = MembershipExclusions {
            namespaces: &namespaces,
            types: &types,
            exclude_implied,
        };
        self.type_views(py, receiver, |g| {
            let members = read(g, receiver, excluded)?;
            g.require_inheritance(receiver, &types)?;
            Ok(members)
        })
    }

    // A list of types or features, with what is known of a pending one.
    pub(super) fn known_views(
        &self,
        py: Python<'_>,
        receiver: Handle,
        read: impl Fn(&Graph, Handle) -> sysml_engine::Result<Vec<Handle>> + Send,
        known: impl FnOnce(&Graph, Handle) -> sysml_engine::Result<Vec<Handle>>,
    ) -> PyResult<Vec<BatchElement>> {
        self.type_views(py, receiver, move |g| read(g, receiver))
            .map_err(|error| with_known(py, &self.graph, error, |g| known(g, receiver)))
    }

    // The direction of a feature in a flow end can depend on implicit generals.
    pub(super) fn enumerator(
        &self,
        py: Python<'_>,
        h: Handle,
        slot: usize,
    ) -> PyResult<Option<usize>> {
        let &(owner, field) = entry(links::ENUMERATIONS, slot)?;
        let read = |graph: &Graph| match graph.kind(h)?.is_a(owner) {
            true => graph.enumerator(h, field),
            false => Err(Error::WrongKind),
        };
        py.detach(|| self.read_or_complete(read, unset, Graph::complete))
    }

    // None selects the property on Expression or Function. An explicit
    // sequence selects the operation defined only on Expression.
    pub(super) fn model_level_evaluable(
        &self,
        py: Python<'_>,
        h: Handle,
        visited: Option<Vec<PyRef<'_, BatchElement>>>,
    ) -> PyResult<bool> {
        let path = visited.map(|items| items.iter().map(|item| item.handle).collect::<Vec<_>>());
        let read = |graph: &Graph| match path {
            None => graph.is_model_level_evaluable(h),
            Some(ref handles) => graph.model_level_evaluable(h, handles),
        };
        py.detach(|| self.bound_query(read, failure, Graph::complete))
    }

    pub(super) fn containment(
        &self,
        py: Python<'_>,
        owner: Handle,
        related: bool,
        edit: ListEdit<'_>,
    ) -> PyResult<()> {
        self.require_editable()?;
        let field = if related {
            Field::OwnedRelatedElement
        } else {
            Field::OwnedRelationship
        };
        py.detach(|| {
            let result = self
                .graph
                .0
                .write()
                .map_err(poisoned)?
                .edit_containment(owner, field, edit);
            result.map_err(|error| match error {
                Error::Cycle => crate::InvalidContainmentError::new_err("containment cycle"),
                Error::Duplicate => crate::InvalidContainmentError::new_err("child appears twice"),
                e => edit_failure(e),
            })
        })
    }

    pub(super) fn query_many(
        &self,
        py: Python<'_>,
        read: impl Fn(&Graph) -> sysml_engine::Result<Vec<Handle>> + Send,
    ) -> PyResult<Vec<BatchElement>> {
        let result = py.detach(move || self.query(read))?;
        Ok(result.into_iter().map(|h| view(&self.graph, h)).collect())
    }

    pub(super) fn type_views(
        &self,
        py: Python<'_>,
        receiver: Handle,
        read: impl Fn(&Graph) -> sysml_engine::Result<Vec<Handle>> + Send,
    ) -> PyResult<Vec<BatchElement>> {
        let result = py.detach(move || self.type_query(receiver, read))?;
        Ok(result.into_iter().map(|h| view(&self.graph, h)).collect())
    }

    pub(super) fn type_query<T>(
        &self,
        receiver: Handle,
        read: impl Fn(&Graph) -> sysml_engine::Result<T>,
    ) -> PyResult<T> {
        self.bound_query(read, element::name_error, |graph| {
            if graph.kind(receiver)?.is_a(sysml_engine::Kind::Type) {
                graph.complete_memberships(receiver)
            } else {
                // A namespace need not be a type.
                graph.complete()
            }
        })
    }

    /// The answer about a type or a feature, read without the interpreter.
    pub(super) fn type_answer<T: Send>(
        &self,
        py: Python<'_>,
        receiver: &BatchElement,
        read: impl Fn(&Graph, Handle) -> sysml_engine::Result<T> + Send,
    ) -> PyResult<T> {
        let h = receiver.handle;
        py.detach(move || self.type_query(h, |graph| read(graph, h)))
    }

    pub(super) fn domain_query<T>(
        &self,
        feature: Handle,
        context: Option<Handle>,
        read: impl Fn(&Graph) -> sysml_engine::Result<T>,
    ) -> PyResult<T> {
        self.bound_query(read, element::name_error, |g| {
            g.complete_domain_inputs(feature, context.unwrap_or(feature))
        })
    }

    // A definite answer from explicit edges needs no expansion. Release
    // the read lock before installing the graph, then retry under the write lock.
    pub(super) fn query<T>(&self, read: impl Fn(&Graph) -> sysml_engine::Result<T>) -> PyResult<T> {
        self.query_with_error(read, element::name_error)
    }

    pub(super) fn query_with_error<T>(
        &self,
        read: impl Fn(&Graph) -> sysml_engine::Result<T>,
        report: fn(Error) -> PyErr,
    ) -> PyResult<T> {
        self.bound_query(read, report, Graph::complete)
    }

    pub(super) fn bound_query<T>(
        &self,
        read: impl Fn(&Graph) -> sysml_engine::Result<T>,
        report: fn(Error) -> PyErr,
        complete: impl FnOnce(&mut Graph) -> sysml_engine::Result<()>,
    ) -> PyResult<T> {
        self.read_or_complete(
            |graph| {
                if !graph.is_bound() {
                    return Err(Error::Dirty);
                }
                read(graph)
            },
            report,
            complete,
        )
    }

    pub(super) fn read_or_complete<T>(
        &self,
        read: impl Fn(&Graph) -> sysml_engine::Result<T>,
        report: fn(Error) -> PyErr,
        complete: impl FnOnce(&mut Graph) -> sysml_engine::Result<()>,
    ) -> PyResult<T> {
        let graph = self.graph.read()?;
        let answer = read(&graph);
        if !matches!(answer, Err(Error::Pending)) || !self.editable || graph.is_expanded() {
            return answer.map_err(report);
        }
        drop(graph);
        let mut graph = self.graph.0.write().map_err(poisoned)?;
        if !graph.is_bound() {
            return Err(failure(Error::Dirty));
        }
        complete(&mut graph).map_err(failure)?;
        let answer = read(&graph);
        // An operation can cross into another scope through a supplied
        // membership or a generated chain. Retry on the full graph once.
        if matches!(answer, Err(Error::Pending)) && graph.is_partially_expanded() {
            graph.complete().map_err(failure)?;
            return read(&graph).map_err(report);
        }
        answer.map_err(report)
    }

    pub(super) fn update(&self, py: Python<'_>, change: Edit<'_>) -> PyResult<()> {
        self.update_group(py, std::slice::from_ref(&change), false)
    }

    pub(super) fn update_group(
        &self,
        py: Python<'_>,
        changes: &[Edit<'_>],
        rebind_all: bool,
    ) -> PyResult<()> {
        self.require_editable()?;
        py.detach(|| {
            let mut graph = self.graph.0.write().map_err(poisoned)?;
            let result = if rebind_all {
                graph.edit(changes)
            } else {
                graph.edit_model(changes)
            };
            result.map_err(|error| match (changes, error) {
                ([Edit::RetargetSite { .. }, ..], Error::Duplicate) => {
                    pyo3::exceptions::PyValueError::new_err("duplicate reference position")
                }
                ([Edit::RetargetSite { .. }, ..], Error::Missing) => {
                    pyo3::exceptions::PyValueError::new_err("invalid reference position")
                }
                (_, Error::Pending) if rebind_all => pyo3::exceptions::PyValueError::new_err(
                    "call refresh() after edits before rebinding all references",
                ),
                (_, Error::StaleReference) => pyo3::exceptions::PyValueError::new_err(
                    "stale reference, read the model's references again",
                ),
                ([Edit::Text(_, _, None)], Error::Missing) => {
                    pyo3::exceptions::PyTypeError::new_err("required string cannot be None")
                }
                ([Edit::Enumeration(_, _, None)], Error::Missing) => {
                    pyo3::exceptions::PyTypeError::new_err("required enumeration cannot be None")
                }
                _ => edit_failure(error),
            })
        })
    }

    pub(super) fn require_editable(&self) -> PyResult<()> {
        if self.editable {
            Ok(())
        } else {
            Err(PyValueError::new_err(
                "load with editable=True to change this model",
            ))
        }
    }
}

/// The relationships of the sources that lead to an element outside them, and
/// the position of the reference that has its spelling.
#[pyfunction]
pub fn _removed_targets(
    batch: &Batch,
) -> PyResult<Vec<(BatchElement, BatchElement, Option<usize>)>> {
    let found = batch.graph.read()?.removed_targets();
    let related = |h| view(&batch.graph, h);
    Ok(found
        .into_iter()
        .map(|(edge, end, site)| (related(edge), related(end), site))
        .collect())
}

pub(super) fn reference_field(graph: &Graph, owner: Handle, name: &str) -> PyResult<Field> {
    let (file, _) = graph.location(owner).map_err(failure)?;
    let sites = graph.reference_range(file).map_err(failure)?;
    graph.references()[sites]
        .iter()
        .find(|site| site.owner == owner && site.field.name() == name)
        .map(|site| site.field)
        .ok_or_else(|| PyValueError::new_err("no such reference on this relationship"))
}
