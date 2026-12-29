//! The Python objects of a typed model, one for each element that the
//! program holds.
use super::{element, failure, links, poisoned, view, Batch, BatchElement};
use pyo3::exceptions::PyTypeError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyTuple, PyType, PyWeakrefMethods, PyWeakrefReference};
use std::collections::HashMap;
use std::sync::Mutex;
use sysml_engine::{Error, Handle};

/// What the elements of one load share.
#[pyclass(frozen, subclass, module = "sysml_rs")]
pub struct Session {
    #[pyo3(get)]
    batch: Py<Batch>,
    // In the order of the metaclass discriminants.
    classes: Vec<Py<PyType>>,
    // An entry leaves with its object. Never run Python code with the lock
    // held, since that can release or request an element.
    live: Mutex<HashMap<Handle, Py<PyWeakrefReference>>>,
}

type Object = Py<PyAny>;

impl Session {
    fn held(&self, py: Python<'_>, handle: Handle) -> PyResult<Option<Object>> {
        let live = self.live.lock().map_err(poisoned)?;
        let object = live.get(&handle).and_then(|held| held.bind(py).upgrade());
        Ok(object.map(Bound::unbind))
    }

    fn object(slf: &Bound<'_, Self>, handle: Handle) -> PyResult<Object> {
        let (py, this) = (slf.py(), slf.get());
        if let Some(object) = this.held(py, handle)? {
            return Ok(object);
        }
        let graph = &this.batch.get().graph;
        let kind = graph.read()?.kind(handle).map_err(failure)?;
        let class = this.classes[kind as usize].bind(py);
        let made = class.call1((slf, view(graph, handle)))?;
        let reference = PyWeakrefReference::new(&made)?.unbind();
        let mut live = this.live.lock().map_err(poisoned)?;
        // Allocation can collect garbage, and a finalizer can have asked for
        // the same element. Its object is the one that others hold.
        let held = live.get(&handle).and_then(|held| held.bind(py).upgrade());
        if let Some(object) = held {
            drop(live);
            return Ok(object.unbind());
        }
        let old = live.insert(handle, reference);
        drop(live);
        drop(old);
        Ok(made.unbind())
    }

    fn objects(
        slf: &Bound<'_, Self>,
        handles: impl IntoIterator<Item = Handle>,
    ) -> PyResult<Vec<Object>> {
        handles.into_iter().map(|h| Self::object(slf, h)).collect()
    }
}

#[pymethods]
impl Session {
    #[new]
    fn new(batch: Py<Batch>, classes: Vec<Py<PyType>>) -> Self {
        Self {
            batch,
            classes,
            live: Mutex::default(),
        }
    }

    fn wrap(slf: &Bound<'_, Self>, handle: Option<&BatchElement>) -> PyResult<Option<Object>> {
        handle.map(|h| Self::object(slf, h.handle)).transpose()
    }

    fn wrap_all(
        slf: &Bound<'_, Self>,
        handles: Vec<PyRef<'_, BatchElement>>,
    ) -> PyResult<Vec<Object>> {
        Self::objects(slf, handles.iter().map(|h| h.handle))
    }

    #[pyo3(signature = (name, root=None))]
    fn of_kind(
        slf: &Bound<'_, Self>,
        name: &str,
        root: Option<&BatchElement>,
    ) -> PyResult<Vec<Object>> {
        let handles = slf.get().batch.get().handles_of_kind(name, root)?;
        Self::objects(slf, handles)
    }
}

/// The native part of each element class of the typed model.
#[pyclass(frozen, subclass, weakref, module = "sysml_rs")]
pub struct ElementBase {
    #[pyo3(get, name = "_session")]
    session: Py<Session>,
    handle: Handle,
}

impl ElementBase {
    fn view(&self) -> BatchElement {
        view(&self.session.get().batch.get().graph, self.handle)
    }
}

#[pymethods]
impl ElementBase {
    #[new]
    #[pyo3(signature = (*args, **_named))]
    fn new(args: &Bound<'_, PyTuple>, _named: Option<&Bound<'_, PyDict>>) -> PyResult<Self> {
        let parts: PyResult<(Py<Session>, PyRef<'_, BatchElement>)> = args.extract();
        let Ok((session, element)) = parts else {
            return Err(PyTypeError::new_err("elements belong to a loaded model"));
        };
        Ok(Self {
            session,
            handle: element.handle,
        })
    }

    #[getter]
    fn _handle(&self) -> BatchElement {
        self.view()
    }

    #[getter]
    fn _containing_document(&self) -> PyResult<Option<usize>> {
        self.view().containing_document()
    }

    fn _link(&self, py: Python<'_>, slot: usize) -> PyResult<Option<Object>> {
        let target = self.view().direct_link(slot, |graph, property| {
            property.answer_one(graph, self.handle)
        })?;
        let session = self.session.bind(py);
        target.map(|h| Session::object(session, h)).transpose()
    }

    fn _links(&self, py: Python<'_>, slot: usize) -> PyResult<Vec<Object>> {
        let element = self.view();
        let targets = element
            .direct_link(slot, |graph, property| property.answer(graph, self.handle))
            .map_err(|error| element.with_known_links(py, slot, error))?;
        Session::objects(self.session.bind(py), targets)
    }

    fn _query_links(&self, py: Python<'_>, slot: usize) -> PyResult<Vec<Object>> {
        let property = super::access::entry(links::READS, slot)?;
        let batch = self.session.get().batch.get();
        let targets = py
            .detach(|| {
                // A sole explicit typing is readable immediately after assignment.
                // A result needing inference must wait for refresh before completion.
                batch.read_or_complete(
                    |graph| {
                        if batch.editable && property.needs_type_completion(graph, self.handle)? {
                            return Err(Error::Pending);
                        }
                        property.answer(graph, self.handle)
                    },
                    element::name_error,
                    |graph| property.complete_for(graph, self.handle),
                )
            })
            .map_err(|error| self.view().with_known_links(py, slot, error))?;
        Session::objects(self.session.bind(py), targets)
    }
}

impl Drop for ElementBase {
    fn drop(&mut self) {
        Python::attach(|py| {
            let Ok(mut live) = self.session.get().live.lock() else {
                return;
            };
            // Another object can already stand for this element.
            let held = live.get(&self.handle);
            if held.is_some_and(|held| held.bind(py).upgrade().is_none()) {
                live.remove(&self.handle);
            }
        });
    }
}
