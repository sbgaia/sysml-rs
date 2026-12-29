//! One loaded library as the start of many models.
mod cache;
use super::bindings::Bindings;
use super::identity::{Identities, RestoredIds};
use super::inferred::{Inferred, Plan, TriggerReceiver};
use super::load::check_sources;
use super::{Batch, LibraryChange, LoadError};
use crate::handles::HandleMap;
use crate::lists::Lists;
use crate::sources::{discover_paths, prepare_files, PreparedSource, SourceRole};
use crate::store::Node;
use crate::{Handle, Kind, Result, Session};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use uuid::Uuid;

/// A library that is read and bound once, for any number of models. It never
/// changes. Each model starts from a copy of it, so models do not see each
/// other, and can be loaded on several threads.
///
/// ```
/// use sysml_semantics::batch::Library;
/// use sysml_semantics::sources::{prepare_buffers, SourceRole};
///
/// let kit = [("kit.sysml", "package Kit { part def Wheel; }")];
/// let library = Library::from_prepared(prepare_buffers(&kit, SourceRole::Library, 1)?)?;
/// for text in ["part front : Kit::Wheel;", "part rear : Kit::Wheel;"] {
///     let model = prepare_buffers(&[("bike.sysml", text)], SourceRole::Model, 1)?;
///     let model = library.load_prepared(model)?;
///     assert!(model.references()[0].target.is_some());
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone)]
pub struct Library {
    model: Arc<Batch>,
    plan: Arc<LibraryPlan>,
    // Only a saved model needs them.
    identities: Arc<OnceLock<Result<Identities>>>,
}

impl std::fmt::Debug for Library {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "Library of {} sources", self.model.documents.len())
    }
}

/// What the first completed model planned for the elements of the library.
/// Later models take it. The library comes first in the rows of each phase.
pub(super) struct LibraryPlan {
    /// The number of elements of the library.
    slots: usize,
    rows: OnceLock<(LibraryRows, Bindings)>,
}

#[derive(Default)]
pub(super) struct LibraryRows {
    pub featurings: Vec<(Handle, Handle)>,
    /// The features in the context of each Cartesian product.
    pub dependents: Vec<Vec<Handle>>,
    /// The direct rows of role_pairs, then the pairs that it returns.
    pub direct: Vec<Inferred>,
    pub triggers: Vec<TriggerReceiver>,
    pub roles: Vec<(Handle, Handle)>,
    pub defaults: Vec<(Handle, Handle)>,
}

/// The leading rows that belong to the elements before this slot.
pub(super) fn leading<T: Clone>(rows: &[T], slots: usize, of: impl Fn(&T) -> Handle) -> Vec<T> {
    let rows = rows.iter().take_while(|row| of(row).slot() < slots);
    rows.cloned().collect()
}

impl Library {
    /// Read and bind library files and directories as [Batch::load_paths]
    /// does. Zero workers selects available parallelism.
    pub fn load<P: AsRef<Path>>(
        paths: &[P],
        workers: usize,
    ) -> std::result::Result<Self, LoadError> {
        let files = discover_paths(paths).map_err(LoadError::Input)?;
        let records = prepare_files(&files, &[], workers).map_err(LoadError::Input)?;
        Self::bind_prepared(records, workers)
    }

    /// Bind prepared sources in input order.
    pub fn from_prepared(records: Vec<PreparedSource>) -> std::result::Result<Self, LoadError> {
        Self::bind_prepared(records, 0)
    }

    /// Like [Self::from_prepared] with this limit of [Batch::set_threads],
    /// which the models over this library start with.
    pub fn bind_prepared(
        records: Vec<PreparedSource>,
        workers: usize,
    ) -> std::result::Result<Self, LoadError> {
        let model = Batch::bind_prepared(records, workers)?;
        Ok(Self::from_bound(model))
    }

    fn from_bound(model: Batch) -> Self {
        let plan = Arc::new(LibraryPlan {
            slots: model.details.len(),
            rows: OnceLock::new(),
        });
        Self {
            model: Arc::new(model),
            plan,
            identities: Default::default(),
        }
    }

    /// Share the bound elements, but not a plan that is still open. What the
    /// models of one of the two publish later does not reach the other.
    #[doc(hidden)]
    pub fn isolated(&self) -> Self {
        let mut other = self.clone();
        if self.plan.rows.get().is_none() {
            other.plan = Arc::new(LibraryPlan {
                slots: self.plan.slots,
                rows: OnceLock::new(),
            });
        }
        other
    }

    /// Load model files and directories. The model is the one that
    /// [Batch::load_paths] gives for them and the paths of this library.
    pub fn load_model<P: AsRef<Path>>(
        &self,
        paths: &[P],
        workers: usize,
    ) -> std::result::Result<Batch, LoadError> {
        let files = discover_paths(paths).map_err(LoadError::Input)?;
        let records = prepare_files(&[], &files, workers).map_err(LoadError::Input)?;
        self.load_prepared_with_threads(records, workers)
    }

    /// Bind prepared sources after those of the library using its thread limit.
    pub fn load_prepared(
        &self,
        records: Vec<PreparedSource>,
    ) -> std::result::Result<Batch, LoadError> {
        self.load_prepared_with_threads(records, self.model.threads)
    }

    /// Like [Self::load_prepared] with a thread limit for binding and subsequent
    /// model operations. Zero selects the available parallelism.
    pub fn load_prepared_with_threads(
        &self,
        records: Vec<PreparedSource>,
        workers: usize,
    ) -> std::result::Result<Batch, LoadError> {
        let records = check_sources(records)?;
        self.start(records, workers, &[]).map_err(LoadError::Engine)
    }

    /// Like [Self::load_prepared_with_threads], consuming the library. Reuse
    /// its storage when no other library shares it.
    pub fn into_model(
        self,
        records: Vec<PreparedSource>,
        workers: usize,
    ) -> std::result::Result<Batch, LoadError> {
        self.into_model_incremental(records, workers, &[])
    }

    /// As in [Self::into_model], with direct type candidates from the preceding load.
    #[doc(hidden)]
    pub fn into_model_incremental(
        self,
        records: Vec<PreparedSource>,
        workers: usize,
        hints: &[u8],
    ) -> std::result::Result<Batch, LoadError> {
        let records = check_sources(records)?;
        let from = match Arc::try_unwrap(self.model) {
            Ok(model) => model,
            Err(model) => {
                return Self { model, ..self }
                    .start(records, workers, hints)
                    .map_err(LoadError::Engine);
            }
        };
        let model = Self::prefix_data(from).map_err(LoadError::Engine)?;
        Self::bind_model(model, self.plan, records, workers, hints).map_err(LoadError::Engine)
    }

    fn prefix_data(from: Batch) -> Result<Batch> {
        // Move the same bound data as copy(). Queries may already have
        // populated caches for the library alone. Start those afresh.
        Ok(Batch {
            session: from.session,
            documents: from.documents,
            sites: from.sites,
            settled: from.details.len(),
            details: from.details,
            dependency_tails: from.dependency_tails,
            defaults: from.defaults,
            passed: from.passed,
            ..Batch::assemble(Vec::new())?
        })
    }

    // A copy that has room for more elements and references. Its bound
    // scopes and indexes are made again when it is bound.
    fn copy(&self, more: usize, sites: usize) -> Result<Batch> {
        let from = &self.model;
        let mut copy = Batch::assemble(Vec::new())?;
        copy.session = Session {
            store: from.session.store.fork(more)?,
            scopes: Vec::new(),
            scope_index: Default::default(),
            library_generals: from.session.library_generals.clone(),
            valued: from.session.valued.clone(),
            separate: Default::default(),
            role_redefinitions: from.session.role_redefinitions.clone(),
            scope_names: Default::default(),
        };
        copy.threads = from.threads;
        copy.documents = from.documents.clone();
        copy.sites = Vec::with_capacity(from.sites.len() + sites);
        copy.sites.extend_from_slice(&from.sites);
        copy.details = Vec::with_capacity(from.details.len() + more);
        copy.details.extend_from_slice(&from.details);
        copy.dependency_tails = from.dependency_tails.clone();
        copy.defaults = from.defaults.clone();
        copy.settled = copy.details.len();
        Ok(copy)
    }

    /// Every model of this library has the same handles for its elements.
    pub(super) fn handle(&self, slot: usize) -> Handle {
        self.model.session.store.at(slot).expect("a library slot")
    }

    /// An element of this library with one of its handles.
    #[doc(hidden)]
    pub fn node(&self, h: Handle) -> &Node {
        &self.model.session.store.nodes()[h.slot()]
    }

    #[doc(hidden)]
    pub fn description(&self, h: Handle) -> Result<Option<String>> {
        self.model.description(h)
    }

    pub(super) fn identities(&self) -> Result<&Identities> {
        let known = self.identities.get_or_init(|| self.model.identities());
        known.as_ref().map_err(|&error| error)
    }

    /// A model of this library alone, on which records with these identities
    /// can be mounted. [Self::bind_over] has to follow.
    pub(super) fn open_for(&self, ids: &[Uuid], sites: usize) -> Result<Batch> {
        let own = self.identities()?;
        let mut copy = self.copy(ids.len(), sites)?;
        copy.passed = self.model.passed.clone();
        for (document, paths) in copy.documents.iter_mut().zip(&own.paths) {
            document.ids.clone_from(paths);
        }
        let ids = own.ids.iter().chain(ids).copied();
        copy.supplied_ids = Some(RestoredIds::new(ids.collect()));
        Ok(copy)
    }

    /// Bind records that were mounted on [Self::open_for]. Their ends are
    /// known, so no name in the library can come to mean something else. An
    /// element whose generals the records extend is returned instead.
    pub(super) fn bind_over(&self, model: &mut Batch) -> Result<Option<Handle>> {
        let passed = std::mem::take(&mut model.passed);
        model.bind()?;
        let changed = model.changed_library()?;
        model.passed.extend(passed);
        model.settled = 0;
        model.library_plan = Some(self.plan.clone());
        Ok(match changed {
            Some(LibraryChange::Extended(h)) => Some(h),
            _ => None,
        })
    }

    fn start(&self, records: Vec<PreparedSource>, workers: usize, hints: &[u8]) -> Result<Batch> {
        let (more, sites) = prepared_size(&records);
        let mut model = self.copy(more, sites)?;
        model.passed = self.model.passed.clone();
        Self::bind_model(model, self.plan.clone(), records, workers, hints)
    }

    fn bind_model(
        mut model: Batch,
        plan: Arc<LibraryPlan>,
        records: Vec<PreparedSource>,
        workers: usize,
        hints: &[u8],
    ) -> Result<Batch> {
        let further = records.iter().any(is_library);
        model.set_threads(workers);
        if model.mount_and_bind(records, hints)? && !further {
            model.library_plan = Some(plan);
        }
        Ok(model)
    }
}

pub(super) fn prepared_size(records: &[PreparedSource]) -> (usize, usize) {
    records
        .iter()
        .filter_map(|r| r.record.outcome.as_ref().ok())
        .fold((0, 0), |(nodes, sites), b| {
            (nodes + b.nodes.len(), sites + b.references.len())
        })
}

fn is_library(source: &PreparedSource) -> bool {
    source.record.source.role == SourceRole::Library
}

impl Batch {
    /// Bind the leading library files before the others are mounted. They do
    /// not see a model, so every model over them gets the same library, unless
    /// it reaches into it. False if one does, or if there is no library.
    pub(super) fn mount_and_bind(
        &mut self,
        mut library: Vec<PreparedSource>,
        hints: &[u8],
    ) -> Result<bool> {
        let leading = library.iter().take_while(|r| is_library(r)).count();
        let rest = library.split_off(leading);
        // The names of the library can mean something in further files.
        if leading > 0 {
            self.open_library()?;
            self.mount_sources(library)?;
            self.bind()?;
            if rest.is_empty() {
                return Ok(true);
            }
            self.settled = self.details.len();
            self.bound = false;
        }
        let late = rest.iter().any(is_library);
        self.mount_sources(rest)?;
        if late {
            self.open_library()?;
        }
        let passed = std::mem::take(&mut self.passed);
        self.bind_with_hints(hints)?;
        if self.settled > 0 && self.reaches_into_settled()? {
            self.open_library()?;
            self.bind()?;
        }
        let same = self.settled > 0;
        if same {
            self.passed.extend(passed);
        }
        self.settled = 0;
        Ok(same)
    }

    /// The elements that binding has to look at, by slot.
    pub(super) fn open_nodes(&self) -> impl DoubleEndedIterator<Item = (usize, &Node)> {
        let nodes = self.session.store.nodes().iter();
        nodes.enumerate().skip(self.settled)
    }

    /// What an earlier binding found for the settled elements.
    pub(super) fn settled_part<T: Clone>(&self, all: &HandleMap<T>) -> HandleMap<T> {
        if self.settled == 0 {
            return HandleMap::default();
        }
        let settled = all.iter().filter(|(h, _)| h.slot() < self.settled);
        settled.map(|(&h, value)| (h, value.clone())).collect()
    }

    /// A list for each element, filled for the settled ones.
    pub(super) fn settled_generals(&self) -> Lists {
        let count = self.details.len();
        if self.settled == 0 {
            return Lists::new(count);
        }
        let mut lists = self.session.library_generals.clone();
        lists.resize(self.settled);
        lists.resize(count);
        lists
    }

    /// What an earlier model planned for the settled elements.
    pub(super) fn library_rows(&self) -> Option<&(LibraryRows, Bindings)> {
        let plan = self.library_plan.as_ref().filter(|_| self.settled > 0);
        plan.and_then(|plan| plan.rows.get())
    }

    /// Settle the library while completion is planned, if its rows are known.
    /// Otherwise the number of its elements, whose rows can be kept then.
    pub(super) fn settle_library(&mut self) -> Result<usize> {
        let Some(plan) = self.library_plan.clone() else {
            return Ok(0);
        };
        self.settled = plan.slots;
        let reaches = match self.reaches_into_settled() {
            Ok(false) => self.binds_settled_subject(),
            reaches => reaches,
        };
        if reaches == Ok(false) && plan.rows.get().is_some() {
            return Ok(0);
        }
        self.settled = 0;
        Ok(if reaches? { 0 } else { plan.slots })
    }

    pub(super) fn keep_library_rows(&self, slots: usize, plan: &mut Plan, bindings: &Bindings) {
        if let (Some(shared), Some(rows)) = (
            &self.library_plan,
            Self::reusable_rows(slots, plan, bindings),
        ) {
            let _ = shared.rows.set(rows);
        }
    }

    /// A model can affect the rows if a name is missing in the library,
    /// and the binding order if the library has no snapshot.
    pub(super) fn reusable_rows(
        slots: usize,
        plan: &mut Plan,
        bindings: &Bindings,
    ) -> Option<(LibraryRows, Bindings)> {
        let rows = plan.library.take()?;
        let bindings = bindings.leading(slots);
        (!plan.deferred.reaches(slots) && bindings.has_snapshots()).then_some((rows, bindings))
    }

    // A declaration of the model can add a general or a domain to a library
    // type or hide one of its members. Names in the library can then mean
    // something else. A type is conjugated only by a relationship of its own.
    fn reaches_into_settled(&self) -> Result<bool> {
        let settled = |h: Handle| h.slot() < self.settled;
        for (_, node) in self.open_nodes() {
            let reaches = node.kind.is_a(Kind::Specialization) || node.kind == Kind::TypeFeaturing;
            if reaches && node.source.is_some_and(settled) {
                return Ok(true);
            }
        }
        Ok(self.semantic_generals()?.into_keys().any(settled))
    }

    // A binding of a subject replaces the one that a usage in the library
    // implies (SysML 7.21.2 and 7.25.3).
    fn binds_settled_subject(&self) -> Result<bool> {
        for (i, node) in self.open_nodes() {
            if node.kind.is_a(Kind::BindingConnector) {
                let bound = self.subjects_at(self.session.store.at(i)?)?;
                if bound.iter().any(|(owner, _)| owner.slot() < self.settled) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    // Withdraw every reference, as if the text had just been mounted.
    fn open_library(&mut self) -> Result<()> {
        self.bound = false;
        self.share_path_ids();
        for file in 0..self.documents.len() {
            self.text_ids(file)?;
        }
        self.settled = 0;
        self.session.library_generals = Lists::default();
        self.session.valued.clear();
        self.session.role_redefinitions.clear();
        self.passed.clear();
        for i in 0..self.sites.len() {
            self.invalidate_link(i);
            self.respell_naming_edge(i);
            self.sites[i].revision = 0;
        }
        for document in &mut self.documents {
            document.resolved.take();
            document.altered = true;
        }
        Ok(())
    }
}

impl Library {
    #[doc(hidden)]
    pub fn find_identity(&self, id: &Uuid) -> Result<Option<Handle>> {
        Ok(self.identities()?.slot(id).map(|slot| self.handle(slot)))
    }

    #[doc(hidden)]
    pub fn stored_identity(&self, h: Handle) -> Result<Uuid> {
        self.model.kind(h)?;
        Ok(self.identities()?.ids[h.slot()])
    }

    #[doc(hidden)]
    pub fn check_identities(&self) -> Result<()> {
        self.identities().map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::prepare_buffers;

    fn library() -> Library {
        let kit = [(
            "kit.kerml",
            "package Kit { classifier Wheel; feature wheel : Wheel; }",
        )];
        Library::from_prepared(prepare_buffers(&kit, SourceRole::Library, 1).unwrap()).unwrap()
    }

    fn model(text: &str) -> Vec<PreparedSource> {
        prepare_buffers(&[("model.kerml", text)], SourceRole::Model, 1).unwrap()
    }

    #[test]
    fn consuming_library_preserves_references_conflicts_and_ids() {
        let fresh = library();
        let cached = Library::decode_cache(&fresh.encode_cache().unwrap(), 1).unwrap();
        let text = "package User { private import Kit::*;
                        feature x : Wheel; feature y : Kit::Missing; }";
        for library in [fresh, cached] {
            library.check_identities().unwrap();
            let wheel = library.model.find("Kit::Wheel").unwrap().unwrap();
            assert!(!library.node(wheel).name.is_empty());
            let name = library.node(wheel).name.as_ptr();
            let expected = library.load_prepared(model(text)).unwrap();
            let actual = library.into_model(model(text), 2).unwrap();
            assert_eq!(actual.thread_limit(), 2);
            assert_eq!(actual.node(wheel).unwrap().name.as_ptr(), name);
            assert!(actual.library_plan.is_some());
            let targets = |batch: &Batch| {
                batch
                    .references()
                    .iter()
                    .map(|site| site.target.map(Handle::slot))
                    .collect::<Vec<_>>()
            };
            assert_eq!(targets(&actual), targets(&expected));
            let conflicts = actual.reference_conflicts().unwrap();
            assert!(!conflicts.is_empty());
            assert_eq!(conflicts, expected.reference_conflicts().unwrap());
            assert_eq!(
                actual.identities().unwrap().ids,
                expected.identities().unwrap().ids
            );
            assert_eq!(
                actual.expand().unwrap().generated().len(),
                expected.expand().unwrap().generated().len()
            );
        }
    }

    #[test]
    fn consuming_a_clone_isolates_library_extensions() {
        let library = library();
        let text = "classifier Extra; typing Kit::wheel : Extra;";
        let first = library.clone().into_model(model(text), 1).unwrap();
        assert!(first.library_plan.is_none());
        let next = library
            .into_model(model("classifier Different;"), 1)
            .unwrap();
        assert!(next.library_plan.is_some());
        assert!(next.find("Extra").unwrap().is_none());
        assert!(next.kind(first.documents()[1].root).is_err());
        assert!(first.kind(next.documents()[1].root).is_err());
    }

    #[test]
    fn isolated_libraries_share_elements_but_no_open_plan() {
        let library = library();
        let other = library.isolated();
        assert!(Arc::ptr_eq(&library.model, &other.model));
        assert!(!Arc::ptr_eq(&library.plan, &other.plan));
        assert_eq!(library.plan.slots, other.plan.slots);
        library.encode_cache().unwrap();
        assert!(other.plan.rows.get().is_none());
        assert_eq!(
            Arc::ptr_eq(&library.plan, &library.isolated().plan),
            library.plan.rows.get().is_some()
        );
    }

    #[test]
    fn shared_library_binds_with_hints_as_an_owned_one() {
        let text = "package User { feature x : Kit::Wheel; feature y : Kit::Missing; }";
        let shared = library();
        let plain = shared.clone().into_model(model(text), 1).unwrap();
        let hints = plain.resolution_hints();
        assert!(!hints.is_empty());
        let copied = shared
            .clone()
            .into_model_incremental(model(text), 1, &hints)
            .unwrap();
        let moved = library()
            .into_model_incremental(model(text), 1, &hints)
            .unwrap();
        for other in [&copied, &moved] {
            assert_eq!(other.encode_cache(), plain.encode_cache());
            assert_eq!(other.resolution_hints(), hints);
        }
        assert!(copied.kind(plain.documents()[1].root).is_err());
    }
}
