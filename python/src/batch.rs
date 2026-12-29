//! Shared access to finalized sources, model edits and current bindings.
mod access;
mod counts;
mod domains;
mod element;
mod errors;
mod export;
mod load;
mod records;
mod session;
pub use access::_removed_targets;
use access::reference_field;
pub use domains::{
    _as_cartesian_product, _can_access, _direction_of, _is_cartesian_product, _is_compatible_with,
    _is_featured_within, _is_featuring_type, _multiplicities, _subsets_chain,
};
use errors::{edit_failure, error_text, failure, unset};
pub use export::_standard_json;
pub(crate) use export::python_bytes;
pub use load::{
    _library_clear, _library_paths, _library_status, _load_exchange, _load_library, _load_model,
    _readable_paths, _reopened, load_batch, load_json_batch, Library,
};
use pyo3::exceptions::{PyIndexError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;
use records::{view, Exponent, Quantity};
pub use records::{BatchDiagnostic, BatchElement, BatchReference, BatchSource};
pub use session::{ElementBase, Session};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock, RwLockReadGuard};
use sysml_engine::batch::properties as links;
use sysml_engine::batch::validation::{self, Code};
use sysml_engine::batch::Batch as Graph;
use sysml_engine::batch::{Edit, ListEdit};
use sysml_engine::builder::Field;
use sysml_engine::sources::SourceRole;
use sysml_engine::Error;

/// A load with optional model editing. Unresolved references retain their source text.
#[pyclass(frozen, module = "sysml_rs")]
pub struct Batch {
    graph: Arc<Shared>,
    #[pyo3(get)]
    editable: bool,
}

// Hold a lock only while accessing Rust data. Never call Python or
// reacquire the interpreter while holding a graph guard.
struct Shared(RwLock<Graph>);

fn poisoned<T>(_: std::sync::PoisonError<T>) -> PyErr {
    pyo3::exceptions::PyRuntimeError::new_err("model unavailable after internal error")
}

impl Shared {
    fn read(&self) -> PyResult<RwLockReadGuard<'_, Graph>> {
        self.0.read().map_err(poisoned)
    }
}

type Conflict = (String, String, Option<usize>, bool, Option<String>);
type PathEdit<'py> = (
    PyRef<'py, BatchElement>,
    String,
    usize,
    (u32, u32),
    u32,
    String,
);
type Exclusions<'py> = (
    Vec<PyRef<'py, BatchElement>>,
    Vec<PyRef<'py, BatchElement>>,
    bool,
);
#[pymethods]
impl Batch {
    #[getter]
    fn is_bound(&self) -> PyResult<bool> {
        Ok(self.graph.read()?.is_bound())
    }

    #[getter]
    fn is_expanded(&self) -> PyResult<bool> {
        Ok(self.graph.read()?.is_expanded())
    }

    #[getter]
    fn is_partially_expanded(&self) -> PyResult<bool> {
        Ok(self.graph.read()?.is_partially_expanded())
    }

    #[pyo3(signature = (*, report=false))]
    fn complete(&self, py: Python<'_>, report: bool) -> PyResult<Option<counts::Totals>> {
        self.require_editable()?;
        py.detach(|| {
            let mut graph = self.graph.0.write().map_err(poisoned)?;
            if !graph.is_bound() {
                return Err(failure(Error::Dirty));
            }
            counts::complete(&mut graph, report).map_err(failure)
        })
    }

    /// Create a detached record in the same graph as the parsed elements.
    fn create(&self, py: Python<'_>, metaclass: &str) -> PyResult<BatchElement> {
        self.require_editable()?;
        let kind = sysml_engine::Kind::from_name(metaclass)
            .ok_or_else(|| PyValueError::new_err("unknown metaclass"))?;
        let handle = py.detach(|| {
            self.graph
                .0
                .write()
                .map_err(poisoned)?
                .create(kind)
                .map_err(|error| match error {
                    Error::WrongKind => {
                        PyValueError::new_err(format!("not a concrete metaclass: {metaclass}"))
                    }
                    other => edit_failure(other),
                })
        })?;
        Ok(view(&self.graph, handle))
    }

    /// Apply a decoded declaration name. Bound references follow their targets.
    fn rename(&self, py: Python<'_>, element: &BatchElement, name: &str) -> PyResult<()> {
        self.update(py, Edit::Name(element.handle, name))
    }

    #[pyo3(signature = (element, name, *, short=false))]
    fn set_name(
        &self,
        py: Python<'_>,
        element: &BatchElement,
        name: Option<&str>,
        short: bool,
    ) -> PyResult<()> {
        let change = if short {
            Edit::DeclaredShortName(element.handle, name)
        } else {
            Edit::DeclaredName(element.handle, name)
        };
        self.update(py, change)
    }

    #[pyo3(signature = (member, name, *, short=false))]
    fn set_member_name(
        &self,
        py: Python<'_>,
        member: &BatchElement,
        name: Option<&str>,
        short: bool,
    ) -> PyResult<()> {
        self.update(
            py,
            if short {
                Edit::MemberShortName(member.handle, name)
            } else {
                Edit::MemberName(member.handle, name)
            },
        )
    }

    fn set_alias_ids(
        &self,
        py: Python<'_>,
        element: &BatchElement,
        values: Vec<String>,
    ) -> PyResult<()> {
        self.update(py, Edit::AliasIds(element.handle, &values))
    }

    fn set_source(
        &self,
        py: Python<'_>,
        edge: &BatchElement,
        source: Option<&BatchElement>,
    ) -> PyResult<()> {
        self.update(py, Edit::Source(edge.handle, source.map(|e| e.handle)))
    }

    /// Assign or clear a singular target by object identity.
    #[pyo3(signature = (edge, target))]
    fn set_target(
        &self,
        py: Python<'_>,
        edge: &BatchElement,
        target: Option<&BatchElement>,
    ) -> PyResult<()> {
        let edit = match target {
            Some(target) => Edit::Target(edge.handle, target.handle),
            None => Edit::ClearTarget(edge.handle),
        };
        self.update(py, edit)
    }

    /// The name of the metaclass that a stored end needs.
    fn end_kind(&self, edge: &BatchElement, side: &str) -> PyResult<Option<&'static str>> {
        let field = if side == "source" {
            Field::Source
        } else {
            Field::Target
        };
        let kind = self.graph.read()?.end_kind(edge.handle, field);
        Ok(kind.map_err(failure)?.map(|kind| kind.name()))
    }

    #[pyo3(signature = (owner, edge, *, add, related=false))]
    fn edit_owned_relationship(
        &self,
        py: Python<'_>,
        owner: &BatchElement,
        edge: Option<&BatchElement>,
        add: bool,
        related: bool,
    ) -> PyResult<()> {
        let handle = edge.map(|e| e.handle);
        let edit = if add {
            ListEdit::Add(handle)
        } else {
            ListEdit::Remove(handle)
        };
        self.containment(py, owner.handle, related, edit)
    }

    #[pyo3(signature = (owner, children, *, related))]
    fn set_containment(
        &self,
        py: Python<'_>,
        owner: &BatchElement,
        children: Vec<PyRef<'_, BatchElement>>,
        related: bool,
    ) -> PyResult<()> {
        let handles: Vec<_> = children.iter().map(|e| e.handle).collect();
        self.containment(py, owner.handle, related, ListEdit::Replace(&handles))
    }

    #[pyo3(signature = (edge, values, *, source, append))]
    fn edit_end(
        &self,
        py: Python<'_>,
        edge: &BatchElement,
        values: Vec<PyRef<'_, BatchElement>>,
        source: bool,
        append: bool,
    ) -> PyResult<()> {
        self.require_editable()?;
        let handles: Vec<_> = values.iter().map(|e| e.handle).collect();
        let field = if source { Field::Source } else { Field::Target };
        let edit = match (append, handles.as_slice()) {
            (false, list) => ListEdit::Replace(list),
            (true, [only]) => ListEdit::Add(Some(*only)),
            _ => return Err(PyValueError::new_err("expected one element to append")),
        };
        py.detach(|| {
            self.graph
                .0
                .write()
                .map_err(poisoned)?
                .edit_end(edge.handle, field, edit)
                .map_err(edit_failure)
        })
    }

    /// Reopen a feature typing for resolution with a new source path.
    fn set_typing_path(&self, py: Python<'_>, edge: &BatchElement, path: &str) -> PyResult<()> {
        self.update(py, Edit::Typing(edge.handle, path))
    }

    fn _retarget_many(
        &self,
        py: Python<'_>,
        paths: Vec<PathEdit<'_>>,
        rebind_all: bool,
    ) -> PyResult<()> {
        let graph = self.graph.read()?;
        let mut edits = Vec::with_capacity(paths.len());
        for (edge, slot, position, (start, end), revision, path) in &paths {
            let field = reference_field(&graph, edge.handle, slot)?;
            edits.push(Edit::RetargetSite {
                owner: edge.handle,
                field,
                position: *position,
                span: sysml_engine::builder::SourceSpan {
                    start: *start,
                    end: *end,
                },
                revision: *revision,
                path,
            });
        }
        drop(graph);
        self.update_group(py, &edits, rebind_all)
    }

    #[pyo3(signature = (element, slot, value))]
    fn _set_text(
        &self,
        py: Python<'_>,
        element: &BatchElement,
        slot: usize,
        value: Option<&str>,
    ) -> PyResult<()> {
        let &(_, field) = access::entry(links::TEXTS, slot)?;
        self.update(py, Edit::Text(element.handle, field, value))
    }

    fn set_rational(&self, py: Python<'_>, element: &BatchElement, value: f64) -> PyResult<()> {
        self.update(py, Edit::Real(element.handle, value))
    }

    fn _set_boolean(
        &self,
        py: Python<'_>,
        element: &BatchElement,
        slot: usize,
        value: bool,
    ) -> PyResult<()> {
        let &(_, field) = access::entry(links::BOOLEANS, slot)?;
        // These two describe what completion did, which an assignment cannot
        // change. A copy of all properties can write back the present value.
        let text = match field {
            Field::IsImplied => "is_implied tells whether the relationship was derived rather than stated, so it cannot be set",
            Field::IsImpliedIncluded => "is_implied_included tells whether the element holds its implied relationships, so it cannot be set. complete() adds them and explicit_snapshot() leaves them out",
            _ => return self.update(py, Edit::Flag(element.handle, field, value)),
        };
        self.require_editable()?;
        match element._boolean(slot) {
            Ok(present) if present == value => Ok(()),
            _ => Err(PyValueError::new_err(text)),
        }
    }

    fn _enumerator(
        &self,
        py: Python<'_>,
        element: &BatchElement,
        slot: usize,
    ) -> PyResult<Option<usize>> {
        self.enumerator(py, element.handle, slot)
    }

    #[pyo3(signature = (element, visited))]
    fn _model_level_evaluable(
        &self,
        py: Python<'_>,
        element: &BatchElement,
        visited: Option<Vec<PyRef<'_, BatchElement>>>,
    ) -> PyResult<bool> {
        self.model_level_evaluable(py, element.handle, visited)
    }

    #[pyo3(signature = (element, slot, value))]
    fn _set_enumerator(
        &self,
        py: Python<'_>,
        element: &BatchElement,
        slot: usize,
        value: Option<usize>,
    ) -> PyResult<()> {
        let &(_, field) = access::entry(links::ENUMERATIONS, slot)?;
        self.update(py, Edit::Enumeration(element.handle, field, value))
    }

    fn set_composite(&self, py: Python<'_>, feature: &BatchElement, value: bool) -> PyResult<()> {
        self.update(py, Edit::Composite(feature.handle, value))
    }

    fn set_literal(
        &self,
        py: Python<'_>,
        element: &BatchElement,
        value: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        use pyo3::types::{PyBool, PyFloat, PyInt, PyString};
        let h = element.handle;
        // Extract before taking the write lock. Python bool is a subclass of int.
        let text;
        let change = if value.is_instance_of::<PyBool>() {
            Edit::Boolean(h, value.extract()?)
        } else if value.is_instance_of::<PyInt>() {
            match value.extract::<i128>() {
                Ok(n) => Edit::Integer(h, n),
                Err(e) if e.is_instance_of::<pyo3::exceptions::PyOverflowError>(py) => {
                    // Decimal also handles ints above Python's limit on int-to-str.
                    let decimal = py.import("decimal")?.getattr("Decimal")?;
                    text = decimal.call1((value,))?.str()?.extract::<String>()?;
                    Edit::IntegerText(h, &text)
                }
                Err(e) => return Err(e),
            }
        } else if value.is_instance_of::<PyFloat>() {
            Edit::Real(h, value.extract()?)
        } else if value.is_instance_of::<PyString>() {
            text = value.extract::<String>()?;
            Edit::String(h, &text)
        } else {
            return Err(pyo3::exceptions::PyTypeError::new_err(
                "expected bool, int, float or str",
            ));
        };
        self.update(py, change)
    }

    /// Rebind after edits. None restores prior completion after library edits.
    #[pyo3(signature = (*, expand=Some(false)))]
    fn refresh(&self, py: Python<'_>, expand: Option<bool>) -> PyResult<()> {
        self.require_editable()?;
        py.detach(|| {
            let mut graph = self.graph.0.write().map_err(poisoned)?;
            match expand {
                None => graph.refresh(),
                Some(false) => graph.bind(),
                Some(true) => graph.bind().and_then(|()| graph.complete()),
            }
            .map_err(failure)
        })
    }

    /// Only these checks participate in validate().
    #[staticmethod]
    fn implemented_checks() -> Vec<(&'static str, &'static str)> {
        Code::ALL
            .iter()
            .map(|code| (code.rule(), code.name()))
            .collect()
    }

    /// An editable graph first installs what the selected sources need. A
    /// frozen one is checked as it was loaded.
    #[pyo3(signature = (*, model_sources=false, warnings_as_errors=false))]
    fn validate(
        &self,
        py: Python<'_>,
        model_sources: bool,
        warnings_as_errors: bool,
    ) -> PyResult<Vec<BatchDiagnostic>> {
        let mut findings = py.detach(|| {
            if self.editable {
                let mut graph = self.graph.0.write().map_err(poisoned)?;
                // Another thread can edit after the caller has checked this.
                if !graph.is_bound() {
                    return Err(failure(Error::Dirty));
                }
                return if model_sources {
                    graph.validate_model_sources()
                } else {
                    graph.complete().and_then(|()| graph.validate())
                }
                .map_err(failure);
            }
            let graph = self.graph.read()?;
            let own = |i: usize| graph.documents()[i].source.role == SourceRole::Model;
            graph
                .validate_documents(|i| !model_sources || own(i))
                .map_err(failure)
        })?;
        if warnings_as_errors {
            validation::warnings_as_errors(&mut findings);
        }
        let causes = self.graph.read()?.causes(&findings).map_err(failure)?;
        Ok(findings
            .into_iter()
            .zip(causes)
            .map(|(d, cause)| BatchDiagnostic {
                cause,
                wrong_type: d.is_wrong_type(),
                rests_on_library: d.rests_on_library(),
                code: d.code.name(),
                rule: d.code.rule(),
                severity: d.severity.name(),
                element: view(&self.graph, d.element),
                source: d.source,
                span: d.span.map(|s| (s.start, s.end)),
                message: d.message,
            })
            .collect())
    }

    /// Stream one complete snapshot to a new file owned by the caller.
    #[pyo3(signature = (path, *, allow_unresolved=false, references=None, include_libraries=true, destination=None))]
    fn _write_json(
        &self,
        py: Python<'_>,
        path: PathBuf,
        allow_unresolved: bool,
        references: Option<bool>,
        include_libraries: bool,
        destination: Option<(PathBuf, bool)>,
    ) -> PyResult<()> {
        let content = export::Content::current(include_libraries);
        py.detach(|| self.write_file(path, allow_unresolved, references, content, destination))
    }

    /// Return the current graph with the same snapshot policy as file export.
    #[pyo3(signature = (*, allow_unresolved=false, references=None, include_libraries=true))]
    fn _to_json<'py>(
        &self,
        py: Python<'py>,
        allow_unresolved: bool,
        references: Option<bool>,
        include_libraries: bool,
    ) -> PyResult<Bound<'py, PyBytes>> {
        let content = export::Content::current(include_libraries);
        self.export(py, allow_unresolved, references, content)
    }

    /// Include generated records. The load must have requested expansion.
    #[pyo3(signature = (*, allow_unresolved=false, references=None))]
    fn expanded_json<'py>(
        &self,
        py: Python<'py>,
        allow_unresolved: bool,
        references: Option<bool>,
    ) -> PyResult<Bound<'py, PyBytes>> {
        self.export(py, allow_unresolved, references, export::Content::Expanded)
    }

    /// Independent copy of the explicit model, retaining the current edit policy.
    #[pyo3(signature = (*, references=None))]
    fn explicit_snapshot(&self, py: Python<'_>, references: Option<bool>) -> PyResult<Self> {
        py.detach(|| {
            let copy = export::snapshot(&*self.graph.read()?, references)?;
            load::wrap_model(copy, false, self.editable)
        })
    }

    /// Source interchange omits generated records and, unless requested, the
    /// text of references.
    #[pyo3(signature = (*, allow_unresolved=false, references=None))]
    fn source_json<'py>(
        &self,
        py: Python<'py>,
        allow_unresolved: bool,
        references: Option<bool>,
    ) -> PyResult<Bound<'py, PyBytes>> {
        self.export(py, allow_unresolved, references, export::Content::Source)
    }

    #[getter]
    fn source_count(&self) -> PyResult<usize> {
        Ok(self.graph.read()?.documents().len())
    }

    /// Save separately with the layout for exact creation after load_json_batch.
    fn creation_cursor(&self) -> PyResult<usize> {
        Ok(self.graph.read()?.creation_cursor())
    }

    fn _edit_state(&self, include_libraries: bool) -> PyResult<export::EditRows> {
        let graph = self.graph.read()?;
        Ok(export::edit_rows(match include_libraries {
            true => graph.edit_state(),
            false => graph.model_edit_state().map_err(export::export_error)?,
        }))
    }

    fn _json_root_index(&self, index: usize) -> PyResult<Option<usize>> {
        self.graph.read()?.json_root_index(index).map_err(failure)
    }

    fn source(&self, index: usize) -> PyResult<BatchSource> {
        let graph = self.graph.read()?;
        let doc = graph
            .documents()
            .get(index)
            .ok_or_else(|| PyIndexError::new_err(index))?;
        Ok(BatchSource {
            path: doc.source.path.clone(),
            language: doc.source.entry,
            role: match doc.source.role {
                SourceRole::Library => "library",
                SourceRole::Model => "model",
            },
            root: view(&self.graph, doc.root),
            element_count: doc.element_count(),
        })
    }

    fn element(&self, source: usize, index: usize) -> PyResult<BatchElement> {
        let h = self
            .graph
            .read()?
            .element(source, index)
            .map_err(|error| match error {
                Error::Missing => PyIndexError::new_err((source, index)),
                other => failure(other),
            })?;
        Ok(view(&self.graph, h))
    }

    #[getter]
    fn element_count(&self) -> PyResult<usize> {
        Ok(self.graph.read()?.elements().len())
    }

    fn element_at(&self, index: usize) -> PyResult<BatchElement> {
        let graph = self.graph.read()?;
        let h = graph.element_at(index).map_err(|error| match error {
            Error::Missing => PyIndexError::new_err(index),
            other => failure(other),
        })?;
        Ok(view(&self.graph, h))
    }

    fn resolve_global(&self, name: &str) -> PyResult<Option<BatchElement>> {
        self.graph
            .read()?
            .resolve_global(name)
            .map(|pair| pair.map(|(_, member)| view(&self.graph, member)))
            .map_err(|error| element::resolution_error(name, error))
    }

    /// A missing name that keeps the lookup of a global name open.
    fn _missing_name_of_lookup(&self, name: &str) -> PyResult<Option<String>> {
        let graph = self.graph.read()?;
        let missing = graph.missing_name_of_lookup(None, name);
        Ok(missing.map_err(failure)?.map(str::to_owned))
    }

    #[pyo3(signature=(name, *, root=None))]
    fn of_kind(&self, name: &str, root: Option<&BatchElement>) -> PyResult<Vec<BatchElement>> {
        let handles = self.handles_of_kind(name, root)?;
        Ok(handles.into_iter().map(|h| view(&self.graph, h)).collect())
    }

    #[staticmethod]
    fn _completion_queries() -> Vec<usize> {
        links::READS
            .iter()
            .enumerate()
            .filter_map(|(slot, property)| property.may_require_completion().then_some(slot))
            .collect()
    }

    fn _inherited_memberships(
        &self,
        py: Python<'_>,
        receiver: &BatchElement,
        excluded: Exclusions<'_>,
    ) -> PyResult<Vec<BatchElement>> {
        self.membership_views(py, receiver.handle, excluded, Graph::inherited_memberships)
    }

    fn _inheritable_memberships(
        &self,
        py: Python<'_>,
        receiver: &BatchElement,
        excluded: Exclusions<'_>,
    ) -> PyResult<Vec<BatchElement>> {
        self.membership_views(
            py,
            receiver.handle,
            excluded,
            Graph::inheritable_memberships,
        )
    }

    fn _non_private_memberships(
        &self,
        py: Python<'_>,
        receiver: &BatchElement,
        excluded: Exclusions<'_>,
    ) -> PyResult<Vec<BatchElement>> {
        self.membership_views(
            py,
            receiver.handle,
            excluded,
            Graph::non_private_memberships,
        )
    }

    fn _supertypes(
        &self,
        py: Python<'_>,
        receiver: &BatchElement,
        exclude_implied: bool,
    ) -> PyResult<Vec<BatchElement>> {
        let read = |g: &Graph, h| g.supertypes(h, exclude_implied);
        self.known_views(py, receiver.handle, read, Graph::known_supertypes)
    }

    fn _all_supertypes(
        &self,
        py: Python<'_>,
        receiver: &BatchElement,
    ) -> PyResult<Vec<BatchElement>> {
        let known = Graph::known_all_supertypes;
        self.known_views(py, receiver.handle, Graph::all_supertypes, known)
    }

    fn _specializes(
        &self,
        py: Python<'_>,
        receiver: &BatchElement,
        general: &BatchElement,
    ) -> PyResult<bool> {
        self.type_answer(py, receiver, |g, h| {
            g.specializes_in_scope(h, general.handle)
        })
    }

    fn _specializes_from_library(
        &self,
        py: Python<'_>,
        receiver: &BatchElement,
        name: &str,
    ) -> PyResult<bool> {
        self.type_answer(py, receiver, |g, h| g.specializes_from_library(h, name))
    }

    fn _all_redefined_features(
        &self,
        py: Python<'_>,
        receiver: &BatchElement,
    ) -> PyResult<Vec<BatchElement>> {
        let known = Graph::known_all_redefined_features;
        self.known_views(py, receiver.handle, Graph::all_redefined_features, known)
    }

    fn _attached_connector(
        &self,
        py: Python<'_>,
        receiver: &BatchElement,
    ) -> PyResult<Vec<BatchElement>> {
        let known = Graph::known_attached_connectors;
        self.known_views(py, receiver.handle, Graph::attached_connectors, known)
    }

    fn _all_redefined_features_of(
        &self,
        py: Python<'_>,
        receiver: &BatchElement,
        membership: &BatchElement,
    ) -> PyResult<Vec<BatchElement>> {
        self.type_views(py, receiver.handle, |g| {
            g.all_redefined_features_of(receiver.handle, membership.handle)
        })
    }

    fn _remove_redefined_features(
        &self,
        py: Python<'_>,
        receiver: &BatchElement,
        memberships: Vec<PyRef<'_, BatchElement>>,
    ) -> PyResult<Vec<BatchElement>> {
        let ids: Vec<_> = memberships.iter().map(|n| n.handle).collect();
        self.type_views(py, receiver.handle, |g| {
            g.remove_redefined_features(receiver.handle, &ids)
        })
    }

    fn _redefines(
        &self,
        py: Python<'_>,
        receiver: &BatchElement,
        feature: &BatchElement,
    ) -> PyResult<bool> {
        self.type_answer(py, receiver, |g, h| g.redefines(h, feature.handle))
    }

    fn _redefines_from_library(
        &self,
        py: Python<'_>,
        receiver: &BatchElement,
        name: &str,
    ) -> PyResult<bool> {
        self.type_answer(py, receiver, |g, h| g.redefines_from_library(h, name))
    }

    fn _names_of(
        &self,
        py: Python<'_>,
        receiver: &BatchElement,
        element: &BatchElement,
    ) -> PyResult<Vec<String>> {
        self.type_answer(py, receiver, |g, _| receiver.names_in(g, element))
    }

    fn _include_as_exposed(
        &self,
        py: Python<'_>,
        receiver: &BatchElement,
        element: &BatchElement,
    ) -> PyResult<bool> {
        py.detach(|| self.query(|g| g.include_as_exposed(receiver.handle, element.handle)))
            .map_err(|error| receiver.name_filter(py, error))
    }

    fn _is_semantic(&self, py: Python<'_>, feature: &BatchElement) -> PyResult<bool> {
        self.type_answer(py, feature, Graph::is_semantic)
    }

    fn _is_syntactic(&self, py: Python<'_>, feature: &BatchElement) -> PyResult<bool> {
        self.type_answer(py, feature, Graph::is_syntactic)
    }

    /// Number of records added by optional expansion.
    #[getter]
    fn generated_count(&self) -> PyResult<usize> {
        Ok(self.graph.read()?.generated().len())
    }

    /// Look up an added record without allocating wrappers for the entire model.
    fn generated(&self, index: usize) -> PyResult<BatchElement> {
        let h = self
            .graph
            .read()?
            .generated_at(index)
            .map_err(|error| match error {
                Error::Missing => PyIndexError::new_err(index),
                other => failure(other),
            })?;
        Ok(view(&self.graph, h))
    }

    #[getter]
    fn unbound_indices(&self) -> PyResult<Vec<usize>> {
        let graph = self.graph.read()?;
        let unbound = graph.unbound_references().map_err(failure)?;
        Ok(unbound.map(|(index, _)| index).collect())
    }

    fn _reference_conflicts(&self, py: Python<'_>) -> PyResult<BTreeMap<usize, Vec<Conflict>>> {
        let report = py.detach(|| self.graph.read()?.reference_conflicts().map_err(failure))?;
        let mut result = BTreeMap::new();
        for (index, causes) in report {
            let values = causes
                .into_iter()
                .map(|cause| {
                    let message = cause.to_string();
                    (
                        cause.scope,
                        message,
                        cause.waits_for,
                        cause.nowhere,
                        cause.package,
                    )
                })
                .collect();
            result.insert(index, values);
        }
        Ok(result)
    }

    fn _has_standard_library(&self) -> PyResult<bool> {
        self.graph.read()?.has_standard_library().map_err(failure)
    }

    /// The packages, one for each reference, that a library can have.
    fn _absent_packages(&self, references: Vec<usize>) -> PyResult<Vec<Option<String>>> {
        let graph = self.graph.read()?;
        let reasons = graph.reference_conflicts().map_err(failure)?;
        let package = |index| {
            let reasons = reasons.get(&index).map_or(&[][..], Vec::as_slice);
            graph
                .absent_package(index, reasons)
                .map(|name| name.map(str::to_owned))
        };
        references
            .into_iter()
            .map(package)
            .collect::<Result<_, _>>()
            .map_err(failure)
    }

    /// The type whose generals are searched for a redefined feature.
    fn _redefining_type(&self, reference: usize) -> PyResult<Option<BatchElement>> {
        let owner = self.graph.read()?.redefining_type(reference);
        Ok(owner.map_err(failure)?.map(|h| view(&self.graph, h)))
    }

    /// For each element the index of a missing name that keeps its answers open.
    fn _missing_references(
        &self,
        elements: Vec<PyRef<'_, BatchElement>>,
    ) -> PyResult<Vec<Option<usize>>> {
        let handles: Vec<_> = elements.iter().map(|element| element.handle).collect();
        let graph = self.graph.read()?;
        graph.missing_references(&handles).map_err(failure)
    }

    #[getter]
    fn reference_count(&self) -> PyResult<usize> {
        Ok(self.graph.read()?.references().len())
    }

    fn _reference_range(&self, document: usize) -> PyResult<(usize, usize)> {
        let range = self
            .graph
            .read()?
            .reference_range(document)
            .map_err(|_| PyIndexError::new_err(document))?;
        Ok((range.start, range.end))
    }

    fn reference(&self, index: usize) -> PyResult<BatchReference> {
        let graph = self.graph.read()?;
        let site = graph
            .references()
            .get(index)
            .ok_or_else(|| PyIndexError::new_err(index))?;
        Ok(BatchReference {
            argument_pending: graph.argument_pending(index).map_err(failure)?,
            owner: view(&self.graph, site.owner),
            field: site.field.name(),
            position: site.position,
            revision: site.revision,
            expected: site.expected.name(),
            text: site.text.clone(),
            span: (site.span.start, site.span.end),
            target: site.target.map(|target| view(&self.graph, target)),
        })
    }
}
