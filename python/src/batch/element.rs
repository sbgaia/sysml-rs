//! Read access through a session-qualified handle.
use super::{
    errors::with_known, failure, links, unset, view, BatchElement, Exponent, Graph, Quantity,
};
use crate::evaluation;
use pyo3::exceptions::{PyIndexError, PyValueError};
use pyo3::prelude::*;
use sysml_engine::batch::evaluation::{
    Evaluation as Answer, Members, QuantityError, QuantityIssue, ReferenceQuantity, UnitPower,
};
use sysml_engine::batch::{Names, Reach};
use sysml_engine::{Error, Handle, Visibility};

// The literal order of VisibilityKind in the typed model.
const VISIBILITIES: [Visibility; 3] = [
    Visibility::Private,
    Visibility::Protected,
    Visibility::Public,
];

fn evaluation_error(error: Error) -> PyErr {
    match error {
        Error::Limit | Error::Cycle | Error::Unsupported => {
            pyo3::exceptions::PyRuntimeError::new_err(super::error_text(error))
        }
        e => failure(e),
    }
}

pub(super) fn name_error(error: Error) -> PyErr {
    match error {
        Error::Cycle => pyo3::exceptions::PyRuntimeError::new_err("cyclic dependency"),
        other => failure(other),
    }
}

fn quantity_result<T>(result: Result<T, QuantityError>) -> PyResult<Option<T>> {
    use pyo3::exceptions::PyRuntimeError;
    use QuantityError::*;
    use QuantityIssue::*;
    match result {
        Ok(q) => Ok(Some(q)),
        Err(NoValue) => Ok(None),
        Err(
            error @ (ExpectedUnit
            | Model(Error::WrongKind)
            | Arithmetic
            | Incompatible(Dimension | Kind | Role)),
        ) => Err(PyValueError::new_err(error.to_string())),
        Err(Model(error)) => Err(evaluation_error(error)),
        Err(
            error @ (NoConversion
            | AbsoluteScale
            | Precision
            | Close
            | Incompatible(UnknownDimension | UnknownRole)),
        ) => Err(PyRuntimeError::new_err(error.to_string())),
    }
}

impl BatchElement {
    fn projected(&self, quantity: ReferenceQuantity) -> Quantity {
        let units = quantity
            .units
            .into_iter()
            .map(|(h, p)| {
                let exponent = match p {
                    UnitPower::Integer(n) => Exponent::Integer(n),
                    UnitPower::Real(n) => Exponent::Real(n),
                };
                (view(&self.graph, h), exponent)
            })
            .collect();
        (quantity.number, units)
    }

    /// The answer to a question about this element.
    fn ask<T>(&self, query: impl FnOnce(&Graph, Handle) -> sysml_engine::Result<T>) -> PyResult<T> {
        let graph = self.graph.read()?;
        query(&graph, self.handle).map_err(failure)
    }

    fn one(
        &self,
        query: impl FnOnce(&Graph, Handle) -> sysml_engine::Result<Option<Handle>>,
    ) -> PyResult<Option<Self>> {
        Ok(self.ask(query)?.map(|h| self.related(h)))
    }

    fn all(
        &self,
        query: impl FnOnce(&Graph, Handle) -> sysml_engine::Result<Vec<Handle>>,
    ) -> PyResult<Vec<Self>> {
        let found = self.ask(query)?;
        Ok(found.into_iter().map(|h| self.related(h)).collect())
    }

    /// The value of a feature of this element, or None without such a feature.
    fn feature_answer(
        &self,
        py: Python<'_>,
        batch: &super::Batch,
        read: impl Fn(&Graph) -> sysml_engine::Result<Option<Answer>> + Send,
    ) -> PyResult<Option<evaluation::Evaluation>> {
        let answer = py.detach(move || batch.query_with_error(read, evaluation_error))?;
        Ok(answer.map(|value| evaluation::Evaluation(value, self.clone())))
    }

    fn name_of<T>(
        &self,
        read: impl FnOnce(&Names<'_>, Handle) -> sysml_engine::Result<T>,
    ) -> PyResult<T> {
        let graph = self.graph.read()?;
        let names = graph.current_names();
        names
            .and_then(|names| read(&names, self.handle))
            .map_err(name_error)
    }

    fn bound_graph(&self) -> PyResult<super::RwLockReadGuard<'_, Graph>> {
        let graph = self.graph.read()?;
        if !graph.is_bound() {
            return Err(failure(Error::Dirty));
        }
        Ok(graph)
    }

    pub(super) fn names_in(
        &self,
        graph: &Graph,
        element: &Self,
    ) -> sysml_engine::Result<Vec<String>> {
        let names = graph.names()?.bound_only();
        let strings = names.names_of(self.handle, element.handle)?;
        Ok(strings.into_iter().map(str::to_owned).collect())
    }

    pub(super) fn with_known_links(&self, py: Python<'_>, slot: usize, error: PyErr) -> PyErr {
        with_known(py, &self.graph, error, |graph| {
            links::READS[slot].known(graph, self.handle)
        })
    }

    pub(super) fn direct_link<T: Default>(
        &self,
        slot: usize,
        read: impl FnOnce(&Graph, &links::LinkRead) -> sysml_engine::Result<T>,
    ) -> PyResult<T> {
        let property = links::READS
            .get(slot)
            .ok_or_else(|| PyIndexError::new_err(slot))?;
        let graph = self.graph.read()?;
        // A BatchElement always carries the graph that created its handle.
        // Foreign here means that an expansion was retired.
        if property.is_owner_link() && graph.kind(self.handle) == Err(Error::Foreign) {
            return Ok(T::default());
        }
        read(&graph, property).map_err(failure)
    }
}

#[pymethods]
impl BatchElement {
    /// A missing name that keeps answers of this element open.
    fn _missing_name(&self) -> PyResult<Option<String>> {
        self.ask(|graph, h| Ok(graph.missing_name(h)?.map(str::to_owned)))
    }

    /// A missing name that keeps the lookup of a name from here open.
    fn _missing_name_of_lookup(&self, name: &str) -> PyResult<Option<String>> {
        let graph = self.graph.read()?;
        let missing = graph.missing_name_of_lookup(Some(self.handle), name);
        Ok(missing.map_err(failure)?.map(str::to_owned))
    }

    /// Positions of this element's unresolved references in the batch.
    fn _unresolved_references(&self) -> PyResult<Vec<usize>> {
        let graph = self.graph.read()?;
        let open = graph.unresolved_references(self.handle).map_err(failure)?;
        Ok(open.into_iter().map(|(index, _)| index).collect())
    }

    /// True only after the graph has retired this generated element.
    #[getter]
    fn is_stale(&self) -> PyResult<bool> {
        match self.graph.read()?.kind(self.handle) {
            Ok(_) => Ok(false),
            Err(Error::Foreign) => Ok(true),
            Err(error) => Err(failure(error)),
        }
    }

    /// Whether completion added this element, which an edit retires.
    #[getter]
    fn is_generated(&self) -> PyResult<bool> {
        self.ask(Graph::is_generated)
    }

    fn _text(&self, slot: usize) -> PyResult<Option<String>> {
        let graph = self.graph.read()?;
        let &(owner, field) = links::TEXTS
            .get(slot)
            .ok_or_else(|| PyIndexError::new_err(slot))?;
        if !graph.kind(self.handle).map_err(failure)?.is_a(owner) {
            return Err(failure(Error::WrongKind));
        }
        graph
            .text(self.handle, field)
            .map(|s| s.map(str::to_owned))
            .map_err(unset)
    }

    pub(super) fn _boolean(&self, slot: usize) -> PyResult<bool> {
        let graph = self.graph.read()?;
        let &(owner, field) = links::BOOLEANS
            .get(slot)
            .ok_or_else(|| PyIndexError::new_err(slot))?;
        if !graph.kind(self.handle).map_err(failure)?.is_a(owner) {
            return Err(failure(Error::WrongKind));
        }
        graph.answer_boolean(self.handle, field).map_err(unset)
    }

    fn _imported_memberships(
        &self,
        py: Python<'_>,
        excluded: Vec<PyRef<'_, Self>>,
    ) -> PyResult<Vec<Self>> {
        let handles: Vec<_> = excluded.iter().map(|ns| ns.handle).collect();
        let members = py.detach(|| {
            let graph = self.bound_graph()?;
            graph
                .imported_memberships(self.handle, &handles)
                .and_then(|members| {
                    graph.require_imports(self.handle, Reach::ALL, &handles)?;
                    Ok(members)
                })
                .map_err(failure)
        })?;
        Ok(members.into_iter().map(|m| self.related(m)).collect())
    }

    #[getter]
    fn literal_integer_text(&self) -> PyResult<String> {
        self.graph
            .read()?
            .literal_integer_text(self.handle)
            .map(str::to_owned)
            .map_err(unset)
    }

    #[getter]
    fn literal_rational(&self) -> PyResult<f64> {
        self.graph
            .read()?
            .literal_rational(self.handle)
            .map_err(unset)
    }

    #[getter]
    fn literal_string(&self) -> PyResult<String> {
        self.graph
            .read()?
            .literal_string(self.handle)
            .map(str::to_owned)
            .map_err(unset)
    }

    #[getter]
    fn operator(&self) -> PyResult<String> {
        self.graph
            .read()?
            .operator(self.handle)
            .map(str::to_owned)
            .map_err(unset)
    }

    #[getter]
    fn alias_ids(&self) -> PyResult<Vec<String>> {
        let graph = self.graph.read()?;
        Ok(graph
            .alias_ids(self.handle)
            .map_err(failure)?
            .into_iter()
            .map(str::to_owned)
            .collect())
    }

    #[getter]
    fn declared_name(&self) -> PyResult<Option<String>> {
        self.ask(|graph, h| Ok(graph.declared_name(h)?.map(str::to_owned)))
    }

    #[getter]
    fn declared_short_name(&self) -> PyResult<Option<String>> {
        self.ask(|graph, h| Ok(graph.declared_short_name(h)?.map(str::to_owned)))
    }

    #[getter]
    fn qualified_name(&self) -> PyResult<Option<String>> {
        self.graph
            .read()?
            .qualified_name(self.handle)
            .or_else(|error| match error {
                Error::Cycle => Ok(None),
                other => Err(other),
            })
            .map_err(failure)
    }

    fn path(&self) -> PyResult<String> {
        self.name_of(|names, h| names.path(h))
    }

    fn qualification_of(&self, qualified_name: &str) -> PyResult<Option<String>> {
        self.ask(|graph, h| graph.qualification_of(h, qualified_name))
    }

    fn unqualified_name_of(&self, qualified_name: &str) -> PyResult<String> {
        self.ask(|graph, h| graph.unqualified_name_of(h, qualified_name))
    }

    fn escaped_name(&self) -> PyResult<Option<String>> {
        self.name_of(|names, h| names.escaped_name(h))
    }

    #[getter]
    fn element_id(&self) -> PyResult<String> {
        self.ask(|graph, h| Ok(graph.element_id(h)?.to_string()))
    }

    fn member_element_id(&self) -> PyResult<String> {
        self.graph
            .read()?
            .member_element_id(self.handle)
            .map(|id| id.to_string())
            .map_err(|error| match error {
                Error::Missing => PyValueError::new_err("membership has no member element"),
                other => failure(other),
            })
    }

    fn requirement_text(&self) -> PyResult<Vec<String>> {
        self.graph
            .read()?
            .requirement_text(self.handle)
            .map(|bodies| bodies.into_iter().map(str::to_owned).collect())
            .map_err(unset)
    }

    fn input_parameters(&self) -> PyResult<Vec<Self>> {
        self.all(Graph::input_parameters)
    }

    fn input_parameter(&self, i: isize) -> PyResult<Option<Self>> {
        self.one(|graph, h| graph.input_parameter(h, i.max(0) as usize))
    }

    fn action_argument(&self, i: isize) -> PyResult<Option<Self>> {
        self.one(|graph, h| graph.action_argument(h, i.max(0) as usize))
    }

    fn is_subaction_usage(&self) -> PyResult<bool> {
        self.ask(Graph::is_subaction_usage)
    }

    fn is_substate_usage(&self, is_parallel: bool) -> PyResult<bool> {
        self.ask(|graph, h| graph.is_substate_usage(h, is_parallel))
    }

    fn is_trigger_action(&self) -> PyResult<bool> {
        self.ask(Graph::is_trigger_action)
    }

    fn transition_source_feature(&self) -> PyResult<Option<Self>> {
        self.one(Graph::transition_source_feature)
    }

    fn trigger_payload_parameter(&self) -> PyResult<Option<Self>> {
        self.one(Graph::trigger_payload_parameter)
    }

    fn is_owned_cross_feature(&self) -> PyResult<bool> {
        self.ask(Graph::is_owned_cross_feature)
    }

    #[getter]
    fn owned_feature_value(&self) -> PyResult<Option<Self>> {
        self.graph
            .read()?
            .owned_feature_value(self.handle)
            .map(|h| h.map(|id| self.related(id)))
            .map_err(|error| match error {
                Error::Duplicate => PyValueError::new_err("a feature has multiple FeatureValues"),
                other => failure(other),
            })
    }

    fn owned_cross_feature(&self) -> PyResult<Option<Self>> {
        self.one(Graph::owned_cross_feature)
    }

    fn source_target_feature(&self) -> PyResult<Option<Self>> {
        self.one(Graph::source_target_feature)
    }

    fn referenced_feature_target(&self) -> PyResult<Option<Self>> {
        self.one(Graph::answer_referenced_feature)
    }

    fn typing_features(&self, py: Python<'_>) -> PyResult<Vec<Self>> {
        let inputs = self.graph.read()?.answer_typing_features(self.handle);
        let inputs = inputs.map_err(|error| {
            let known = |g: &Graph| g.known_typing_features(self.handle);
            with_known(py, &self.graph, failure(error), known)
        })?;
        Ok(inputs.into_iter().map(|h| self.related(h)).collect())
    }

    fn syntax_element(&self) -> PyResult<Option<Self>> {
        use sysml_engine::batch::evaluation::EvaluatedValue;
        self.one(|graph, h| graph.syntax_element(&EvaluatedValue::Element(h)))
    }

    fn library_namespace(&self) -> PyResult<Option<Self>> {
        self.one(Graph::library_namespace)
    }

    fn parameter_direction(&self) -> PyResult<&'static str> {
        self.ask(Graph::parameter_direction)
    }

    fn naming_feature(&self) -> PyResult<Option<Self>> {
        self.bound_graph()?
            .names()
            .and_then(|names| names.naming_feature(self.handle))
            .map(|h| h.map(|id| self.related(id)))
            .map_err(name_error)
    }

    fn is_distinguishable_from(&self, other: &Self) -> PyResult<bool> {
        self.bound_graph()?
            .names()
            .and_then(|names| names.is_distinguishable_from(self.handle, other.handle))
            .map_err(name_error)
    }

    fn resolve_local(&self, name: &str) -> PyResult<Option<Self>> {
        self.one(|graph, h| Ok(graph.resolve_local(h, name)?.map(|(_, member)| member)))
    }

    fn resolve_global(&self, name: &str) -> PyResult<Option<Self>> {
        // Python clients can use any mounted namespace as an entry point
        // to the graph, including the first (often library) source root.
        // Source references and semantic operations retain their own scope.
        let graph = self.graph.read()?;
        if !graph
            .kind(self.handle)
            .map_err(failure)?
            .is_a(sysml_engine::Kind::Namespace)
        {
            return Err(failure(Error::WrongKind));
        }
        graph
            .resolve_global(name)
            .map(|pair| pair.map(|(_, member)| view(&self.graph, member)))
            .map_err(|error| resolution_error(name, error))
    }

    fn resolve(&self, name: &str) -> PyResult<Option<Self>> {
        self.graph
            .read()?
            .resolve(self.handle, name)
            .map(|pair| pair.map(|(_, member)| view(&self.graph, member)))
            .map_err(|error| resolution_error(name, error))
    }

    fn memberships_of_visibility(
        &self,
        py: Python<'_>,
        visibility: Option<usize>,
        excluded: Vec<PyRef<'_, Self>>,
    ) -> PyResult<Vec<Self>> {
        let visibility = visibility
            .map(|index| {
                VISIBILITIES
                    .get(index)
                    .copied()
                    .ok_or_else(|| PyIndexError::new_err(index))
            })
            .transpose()?;
        let handles: Vec<_> = excluded.iter().map(|ns| ns.handle).collect();
        let members = py.detach(|| {
            let graph = self.bound_graph()?;
            let reach = Reach {
                visibility,
                recursive: false,
            };
            graph
                .memberships_of_visibility(self.handle, visibility, &handles)
                .and_then(|members| {
                    graph.require_imports(self.handle, reach, &handles)?;
                    Ok(members)
                })
                .map_err(failure)
        })?;
        Ok(members.into_iter().map(|m| self.related(m)).collect())
    }

    fn visibility_of(&self, py: Python<'_>, mem: &Self) -> PyResult<usize> {
        let value = py.detach(|| {
            self.bound_graph()?
                .visibility_of(self.handle, mem.handle)
                .map_err(failure)
        })?;
        VISIBILITIES
            .iter()
            .position(|&visibility| value == visibility)
            .ok_or_else(|| failure(Error::WrongKind))
    }

    fn names_of(&self, py: Python<'_>, element: &Self) -> PyResult<Vec<String>> {
        py.detach(|| {
            let graph = self.bound_graph()?;
            self.names_in(&graph, element).map_err(name_error)
        })
    }

    fn visible_memberships(
        &self,
        excluded: Vec<PyRef<'_, BatchElement>>,
        is_recursive: bool,
        include_all: bool,
    ) -> PyResult<Vec<Self>> {
        let handles: Vec<_> = excluded.iter().map(|ns| ns.handle).collect();
        let graph = self.graph.read()?;
        let memberships = graph
            .visible_memberships(self.handle, &handles, is_recursive, include_all)
            .map_err(failure)?;
        let reach = Reach {
            visibility: (!include_all).then_some(Visibility::Public),
            recursive: is_recursive,
        };
        graph
            .require_imports(self.handle, reach, &handles)
            .and_then(|()| graph.require_inheritance(self.handle, &[]))
            .map_err(failure)?;
        Ok(memberships
            .into_iter()
            .map(|h| view(&self.graph, h))
            .collect())
    }

    fn resolve_visible(&self, name: &str) -> PyResult<Option<Self>> {
        self.one(|graph, h| Ok(graph.resolve_visible(h, name)?.map(|(_, member)| member)))
    }

    /// Project this expression into the reference units declared by the model.
    fn quantity_in_reference_unit(&self, py: Python<'_>) -> PyResult<Option<Quantity>> {
        let projection = py.detach(|| {
            self.bound_graph()?
                .quantity_in_reference_unit(self.handle)
                .map_err(failure)
        })?;
        Ok(projection.map(|q| self.projected(q)))
    }

    fn evaluate_quantity(&self, py: Python<'_>) -> PyResult<Option<Quantity>> {
        py.detach(|| quantity_result(self.bound_graph()?.evaluate_quantity(self.handle)))
            .map(|value| value.map(|q| self.projected(q)))
    }

    fn evaluate_quantity_in(&self, py: Python<'_>, unit: &Self) -> PyResult<Option<f64>> {
        py.detach(|| {
            quantity_result(
                self.bound_graph()?
                    .evaluate_quantity_in(self.handle, unit.handle),
            )
        })
    }

    fn evaluate_feature_value(&self, py: Python<'_>) -> PyResult<evaluation::Evaluation> {
        let answer = py.detach(|| self.ask(Graph::evaluate_feature_value))?;
        Ok(evaluation::Evaluation(answer, self.clone()))
    }

    fn include_as_member(&self, py: Python<'_>, element: &Self) -> PyResult<bool> {
        py.detach(|| self.ask(|graph, h| graph.include_as_member(h, element.handle)))
            .map_err(|error| self.name_filter(py, error))
    }

    fn _bound_value(&self, py: Python<'_>, bound: Option<&Self>) -> PyResult<Py<PyAny>> {
        use pyo3::IntoPyObjectExt;
        use sysml_engine::batch::evaluation::UnlimitedNatural;
        let value = py.detach(|| {
            self.bound_graph()?
                .multiplicity_value_of(self.handle, bound.map(|b| b.handle))
                .map_err(evaluation_error)
        })?;
        match value {
            None => Ok(py.None()),
            Some(UnlimitedNatural::Natural(n)) => n.into_py_any(py),
            Some(UnlimitedNatural::Infinity) => {
                Ok(py.import("sysml_rs._native")?.getattr("INFINITY")?.unbind())
            }
        }
    }

    fn _has_bounds(&self, py: Python<'_>, lower: u128, upper: Option<u128>) -> PyResult<bool> {
        use sysml_engine::batch::evaluation::UnlimitedNatural;
        let upper = upper.map_or(UnlimitedNatural::Infinity, UnlimitedNatural::Natural);
        py.detach(|| {
            self.bound_graph()?
                .multiplicity_has_bounds(self.handle, lower, upper)
                .map_err(evaluation_error)
        })
    }

    fn _metaclass_feature(&self) -> PyResult<Option<Self>> {
        self.one(Graph::metaclass_feature)
    }

    fn _reflective_metaclass(&self) -> PyResult<Option<Self>> {
        self.one(Graph::reflective_metaclass)
    }

    fn _evaluate_metaclass_feature(
        &self,
        py: Python<'_>,
        batch: &super::Batch,
        base_feature: &Self,
    ) -> PyResult<Option<evaluation::Evaluation>> {
        self.feature_answer(py, batch, |graph| {
            graph.evaluate_metaclass_feature(self.handle, base_feature.handle)
        })
    }

    fn _evaluate(
        &self,
        py: Python<'_>,
        batch: &super::Batch,
        target: Option<&Self>,
        on_metaclass_feature: bool,
    ) -> PyResult<evaluation::Evaluation> {
        py.detach(|| {
            batch.query_with_error(
                |graph| match target.map(|t| t.handle) {
                    Some(element) if on_metaclass_feature => {
                        graph.evaluate_on_metaclass_feature(self.handle, element)
                    }
                    target => graph.evaluate(self.handle, target),
                },
                evaluation_error,
            )
        })
        .map(|answer| evaluation::Evaluation(answer, self.clone()))
    }

    fn _evaluate_feature(
        &self,
        py: Python<'_>,
        batch: &super::Batch,
        base_feature: &Self,
    ) -> PyResult<Option<evaluation::Evaluation>> {
        self.feature_answer(py, batch, |graph| {
            graph.evaluate_feature(self.handle, base_feature.handle)
        })
    }

    #[pyo3(signature = (all_members_listed, steps=Vec::new()))]
    fn evaluate_calculation(
        &self,
        py: Python<'_>,
        all_members_listed: bool,
        steps: Vec<(usize, PyRef<'_, Self>)>,
    ) -> PyResult<evaluation::Evaluation> {
        let members = if all_members_listed {
            Members::AllListed
        } else {
            Members::MayBeMissing
        };
        let steps: Vec<_> = steps.iter().map(|(i, h)| (*i, h.handle)).collect();
        py.detach(|| {
            let graph = self.graph.read()?;
            let answer = if steps.is_empty() {
                graph.evaluate_calculation_with(self.handle, members)
            } else {
                graph.evaluate_member(self.handle, members, &steps)
            };
            answer.map_err(evaluation_error)
        })
        .map(|answer| evaluation::Evaluation(answer, self.clone()))
    }

    fn open_reason(
        &self,
        py: Python<'_>,
        listed: bool,
    ) -> PyResult<Option<(Self, &'static str, Option<Self>)>> {
        let members = [Members::MayBeMissing, Members::AllListed][usize::from(listed)];
        let reason = py.detach(|| {
            let reason = self.graph.read()?.open_reason(self.handle, members);
            reason.map_err(evaluation_error)
        })?;
        Ok(reason.map(|(element, why, other)| {
            let other = other.map(|h| self.related(h));
            (self.related(element), why, other)
        }))
    }

    fn evaluate_immediate(&self, py: Python<'_>) -> PyResult<evaluation::Evaluation> {
        let answer = py.detach(|| self.ask(Graph::evaluate_immediate))?;
        Ok(evaluation::Evaluation(answer, self.clone()))
    }

    /// The interchange identity, absent for records added during completion.
    #[getter]
    fn source_id(&self) -> PyResult<Option<String>> {
        match self.graph.read()?.source_id(self.handle) {
            Ok(id) => Ok(Some(id.to_string())),
            Err(Error::Missing) => Ok(None),
            Err(error) => Err(failure(error)),
        }
    }

    #[getter]
    fn effective_name(&self) -> PyResult<Option<String>> {
        self.name_of(|names, h| Ok(names.effective_name(h)?.map(str::to_owned)))
    }

    #[getter]
    fn effective_short_name(&self) -> PyResult<Option<String>> {
        self.name_of(|names, h| Ok(names.effective_short_name(h)?.map(str::to_owned)))
    }

    #[getter]
    fn owned_member_names(&self) -> PyResult<(Option<String>, Option<String>)> {
        self.graph
            .read()?
            .current_names()
            .and_then(|names| names.owned_member_names(self.handle))
            .map(|(long, short)| (long.map(str::to_owned), short.map(str::to_owned)))
            .map_err(name_error)
    }

    #[getter]
    fn member_name(&self) -> PyResult<Option<String>> {
        self.ask(|graph, h| Ok(graph.member_names(h)?.0.map(str::to_owned)))
    }

    #[getter]
    fn member_short_name(&self) -> PyResult<Option<String>> {
        self.ask(|graph, h| Ok(graph.member_names(h)?.1.map(str::to_owned)))
    }

    #[getter]
    fn is_conjugated(&self) -> PyResult<bool> {
        self.ask(Graph::is_conjugated)
    }

    #[getter]
    fn is_reference(&self) -> PyResult<bool> {
        self.ask(Graph::is_reference)
    }

    #[getter]
    fn is_variable(&self) -> PyResult<bool> {
        self.ask(Graph::is_variable)
    }

    #[getter]
    fn is_constant(&self) -> PyResult<bool> {
        self.ask(Graph::is_constant)
    }

    #[getter]
    pub(super) fn containing_document(&self) -> PyResult<Option<usize>> {
        self.ask(Graph::containing_document)
    }

    /// The source and local indices, or None for an added record.
    #[getter]
    fn location(&self) -> PyResult<Option<(usize, usize)>> {
        match self.graph.read()?.location(self.handle) {
            Ok(pos) => Ok(Some(pos)),
            Err(Error::Missing) => Ok(None),
            Err(error) => Err(failure(error)),
        }
    }

    #[getter]
    fn is_implied(&self) -> PyResult<bool> {
        self.ask(Graph::is_implied)
    }

    #[getter]
    fn is_end(&self) -> PyResult<bool> {
        self.ask(Graph::is_end)
    }

    /// Get singular relationship endpoints. Binary bindings use their references.
    fn ends(&self) -> PyResult<(Option<Self>, Option<Self>)> {
        let (source, target) = self.graph.read()?.ends(self.handle).map_err(failure)?;
        Ok((
            source.map(|h| view(&self.graph, h)),
            target.map(|h| view(&self.graph, h)),
        ))
    }

    #[getter]
    fn library_id(&self) -> PyResult<Option<String>> {
        self.ask(|graph, h| Ok(graph.library_id(h)?.map(|id| id.to_string())))
    }

    #[getter]
    fn kind(&self) -> PyResult<&'static str> {
        self.ask(|graph, h| Ok(graph.kind(h)?.name()))
    }

    /// The stored declaration or membership name, if present.
    #[getter]
    fn name(&self) -> PyResult<Option<String>> {
        let graph = self.graph.read()?;
        let name = graph.name(self.handle).map_err(failure)?;
        Ok((!name.is_empty()).then(|| name.to_owned()))
    }

    /// Half-open source byte interval, absent for synthesized elements.
    #[getter]
    fn span(&self) -> PyResult<Option<(u32, u32)>> {
        self.ask(|graph, h| Ok(graph.span(h)?.map(|s| (s.start, s.end))))
    }

    #[getter]
    fn parent(&self) -> PyResult<Option<Self>> {
        self.one(Graph::parent)
    }

    #[getter]
    fn children(&self) -> PyResult<Vec<Self>> {
        self.all(|graph, h| Ok(graph.children(h)?.to_vec()))
    }
}

pub(super) fn resolution_error(name: &str, error: Error) -> PyErr {
    match error {
        Error::Syntax(message, at) => PyValueError::new_err(format!(
            "{name:?}: a lookup takes a name in source syntax, such as Pack::part \
             or 'my pack'::part ({message} at byte {at})"
        )),
        other => failure(other),
    }
}
