//! Assemble finalized documents in catalog order. Each source retains its
//! local indices and spans. All cross-document edges use session handles.
mod actions;
mod arguments;
mod bind;
mod bindings;
mod chains;
mod codec;
mod conflicts;
mod cross;
mod domains;
mod edit;
pub use edit::{Edit, ListEdit};
mod ends;
pub mod evaluation;
mod expand;
mod expressions;
mod featuring;
mod generals;
mod identity;
mod incomplete;
pub use incomplete::Reach;
mod inferred;
#[doc(hidden)]
pub mod interchange;
mod lazy;
mod literal_patch;
mod load;
mod memberships;
mod metadata;
mod names;
mod operations;
#[cfg(test)]
mod parallel_tests;
mod paths;
#[doc(hidden)]
pub mod properties;
#[doc(hidden)]
pub mod queries;
mod results;
mod roles;
mod shared;
mod snapshot;
mod structure;
mod successions;
mod typings;
pub use conflicts::ImportConflict;
pub use inferred::Inferred;
pub use interchange::{
    Difference, EditState, ImpliedDifference, Layout, MemberName, Reopened, RestoreError,
};
pub use load::LoadError;
pub use memberships::MembershipExclusions;
pub(crate) use memberships::MembershipSelection;
pub use names::Names;
pub use shared::Library;
pub use structure::LinkProperty;

use crate::builder::{
    reference_route, Assignment, Build, Field, Id, QualifiedPath, SourceSpan, Value,
};
use crate::sources::{PreparedSource, Source, SourceRecord, SourceRole};
use crate::store::Visibility;
use crate::{Error, Handle, Kind, Result, Session};
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Arc, OnceLock};
use uuid::Uuid;

#[derive(Clone)]
pub struct Document {
    pub source: Source,
    pub root: Handle,
    slots: Range<usize>,
    // Those that the text gives, once something asks for them. The models of
    // one library share them.
    ids: identity::PathIds,
    // None if the identities from the text still hold after binding.
    resolved: OnceLock<Result<Option<Vec<Option<Uuid>>>>>,
    // A containment or a stored member name differs from the text.
    altered: bool,
    content: OnceLock<Uuid>,
    seed: OnceLock<Uuid>,
}

impl Document {
    fn new(source: Source, root: Handle, slots: Range<usize>, ids: identity::PathIds) -> Self {
        Self {
            source,
            root,
            slots,
            ids,
            resolved: OnceLock::new(),
            altered: false,
            content: OnceLock::new(),
            seed: OnceLock::new(),
        }
    }

    pub fn element_count(&self) -> usize {
        self.slots.len()
    }
}

#[derive(Clone)]
struct SitePath {
    global: bool,
    parts: Vec<String>,
}

impl From<QualifiedPath> for SitePath {
    fn from(path: QualifiedPath) -> Self {
        Self {
            global: path.global,
            parts: path.parts,
        }
    }
}

#[derive(Clone)]
pub struct Site {
    pub owner: Handle,
    pub field: Field,
    pub expected: Kind,
    pub text: String,
    pub span: SourceSpan,
    pub position: usize,
    /// Changes with this site's spelling or target, independently of other sites.
    pub revision: u32,
    pub target: Option<Handle>,
    installed: Option<Field>,
    // An edit gave the target as an element. The text does not decide then.
    given: bool,
    path: Arc<SitePath>,
}

impl Site {
    /// What is missing without a target, for a message.
    #[doc(hidden)]
    pub fn supplier(&self) -> String {
        let what = match self.field {
            Field::ImportedMembership | Field::ImportedNamespace => "import",
            Field::MemberElement => "name",
            _ => "general",
        };
        format!("{what} {}", self.text)
    }

    fn set_target(&mut self, value: Option<Handle>) {
        if self.target != value {
            self.revision = self.revision.saturating_add(1);
            self.target = value;
        }
    }
}

#[derive(Clone)]
struct Extra {
    span: SourceSpan,
    // These are the remaining scalar and local assignments. Ownership and
    // names move to the session store and have only one authoritative copy.
    // Most elements have none. The models of one library share the others,
    // which a restored library decodes when they are first read.
    values: lazy::Values,
}

impl Extra {
    fn new(span: SourceSpan, values: Vec<Assignment>) -> Self {
        Self {
            span,
            values: values.into(),
        }
    }

    fn values(&self) -> &[Assignment] {
        self.values.get()
    }

    fn values_mut(&mut self) -> &mut Vec<Assignment> {
        self.values.get_mut()
    }
}

// Group by current containment when indexing. Most names occur in only
// one group, so only that vector needs storage.
#[derive(Default)]
struct RootMembers {
    library: Vec<Handle>,
    model: Vec<Handle>,
}

/// What a file without the library of its model could not tell.
#[derive(Clone, Copy)]
enum LibraryChange {
    /// An edit of this element.
    Edited(Handle),
    /// Another general or domain that the model gives to this type.
    Extended(Handle),
    /// The library was read from JSON, which does not tell of earlier edits.
    Reopened,
}

pub struct Batch {
    session: Session,
    // Only unresolved imports whose candidates can still affect a query.
    pending_imports: BTreeMap<Handle, Vec<Handle>>,
    bound: bool,
    // Set by the last binding if a reference found no target.
    unresolved: bool,
    // A rebind clears the dirty flags but cannot recover the original text graph.
    edited: bool,
    model_dirty: bool,
    library_dirty: bool,
    name_roles: names::Roles,
    other_featurings: featuring::OtherFeaturings,
    variability: featuring::Variability,
    passed: bind::PassedNames,
    // References without a target when the model was opened for edits, except
    // those that got another text since. In order.
    open_names: Vec<usize>,
    rounds: bind::Rounds,
    documents: Vec<Document>,
    // Stored in interchange order across every source and later creation.
    supplied_ids: Option<Box<identity::RestoredIds>>,
    creations: OnceLock<Uuid>,
    // Read from the bound graph by the first evaluation.
    ties: OnceLock<evaluation::Ties>,
    replaced_names: Box<[(Handle, MemberName)]>,
    reopened: Option<Box<Reopened>>,
    sites: Vec<Site>,
    // Owners and lexical order survive edits, even when targets change.
    sites_by_owner: OnceLock<Vec<usize>>,
    // Ordered dependency endpoints beyond the retained lexical positions.
    // Includes all clients and suppliers of created and restored dependencies.
    dependency_tails: structure::MultiEnds,
    details: Vec<Extra>,
    defaults: edit::Defaults,
    // Filled only while the references are bound.
    rules: generals::RuleTargets,
    generated_flags: Option<expand::Expansion>,
    refresh_request: Option<expand::Request>,
    roots: BTreeMap<String, RootMembers>,
    has_library: bool,
    threads: usize,
    // While references are bound or completion is planned, the number of
    // leading elements that an earlier model settled. They belong to a
    // shared library.
    settled: usize,
    library_plan: Option<std::sync::Arc<shared::LibraryPlan>>,
    // Why the library sources can differ from those of other models.
    library_change: Option<LibraryChange>,
}

impl AsRef<Batch> for Batch {
    fn as_ref(&self) -> &Batch {
        self
    }
}

impl AsMut<Batch> for Batch {
    fn as_mut(&mut self) -> &mut Batch {
        self
    }
}

impl Batch {
    /// All sources must have parsed and constructed successfully. Read or
    /// syntax failures remain available through sources::build_files.
    pub fn assemble(records: Vec<SourceRecord<Build>>) -> Result<Self> {
        Self::assemble_prepared(records.into_iter().map(PreparedSource::from))
    }

    /// Mount the results of sources::prepare_files in their supplied order.
    pub fn assemble_prepared(records: impl IntoIterator<Item = PreparedSource>) -> Result<Self> {
        let records = records.into_iter();
        let mut batch = Self {
            session: Session::new()?,
            pending_imports: BTreeMap::new(),
            bound: false,
            unresolved: false,
            edited: false,
            model_dirty: false,
            library_dirty: false,
            name_roles: names::Roles::new(),
            other_featurings: featuring::OtherFeaturings::new(),
            variability: featuring::Variability::new(),
            passed: bind::PassedNames::new(),
            open_names: vec![],
            rounds: bind::Rounds::default(),
            documents: Vec::with_capacity(records.size_hint().0),
            supplied_ids: None,
            creations: OnceLock::new(),
            ties: OnceLock::new(),
            replaced_names: Box::default(),
            reopened: None,
            sites: vec![],
            sites_by_owner: OnceLock::new(),
            dependency_tails: Default::default(),
            details: vec![],
            defaults: Default::default(),
            rules: Default::default(),
            generated_flags: None,
            refresh_request: None,
            roots: BTreeMap::new(),
            has_library: false,
            threads: 0,
            settled: 0,
            library_plan: None,
            library_change: None,
        };
        batch.mount_sources(records)?;
        Ok(batch)
    }

    /// Limit the threads used for binding, completion, validation and writing
    /// JSON. Zero, the default, selects the available parallelism. File loaders
    /// apply their worker limit before binding. Results are independent of it.
    /// The caller of a JSON writer passes on what these threads make.
    pub fn set_threads(&mut self, threads: usize) {
        self.threads = threads;
    }

    fn mount_sources(&mut self, records: impl IntoIterator<Item = PreparedSource>) -> Result<()> {
        let mut counts = paths::Counts::default();
        for PreparedSource {
            record, checked, ..
        } in records
        {
            let build = record.outcome.map_err(|error| match error {
                crate::sources::SourceError::Unreadable(_) => Error::Missing,
                crate::sources::SourceError::Rejected(e) => Error::Syntax(e.0, e.1),
            })?;
            checked?;
            let start = self.details.len();
            let root = build.root.ok_or(Error::Missing)?;
            let handles = self.mount_counted(build, &[], &mut counts)?;
            let root = *handles.get(root.0 as usize).ok_or(Error::Foreign)?;
            let slots = start..self.details.len();
            let ids = match record.source.role {
                SourceRole::Library => identity::PathIds::default(),
                SourceRole::Model => identity::path_ids([]),
            };
            self.documents
                .push(Document::new(record.source, root, slots, ids));
        }
        counts.report();
        Ok(())
    }

    // Finalized construction and checked interchange both use this storage
    // path. Only construction should synthesize language defaults. The Ids
    // after those of the records stand for the elements outside.
    fn mount_records(&mut self, build: Build, outside: &[Handle]) -> Result<Vec<Handle>> {
        self.mount_counted(build, outside, &mut paths::Counts::default())
    }

    fn mount_counted(
        &mut self,
        build: Build,
        outside: &[Handle],
        counts: &mut paths::Counts,
    ) -> Result<Vec<Handle>> {
        for &h in outside {
            self.session.store.get(h)?;
        }
        let restored = self.supplied_ids.is_some();
        let store = &mut self.session.store;
        let handles = build
            .nodes
            .iter()
            .map(|n| store.create(n.kind, String::new()))
            .collect::<Result<Vec<_>>>()?;
        let handle = |id: Id| {
            let at = id.0 as usize;
            let other = || outside.get(at - handles.len());
            handles
                .get(at)
                .or_else(other)
                .copied()
                .ok_or(Error::Foreign)
        };
        let mut positions = BTreeMap::new();
        self.sites_by_owner.take();
        let mut paths = paths::Paths::new(build.references.len());
        for r in build.references {
            let owner = *handles.get(r.owner.0 as usize).ok_or(Error::Foreign)?;
            let route =
                reference_route(store.get(owner)?.kind, r.field).ok_or(Error::Unsupported)?;
            if route.expected != r.expected {
                return Err(Error::WrongKind);
            }
            let position = positions.entry((owner, r.field)).or_insert(0);
            let path = paths.get(&self.sites, &r)?;
            self.sites.push(Site {
                owner,
                field: r.field,
                expected: r.expected,
                text: r.text,
                span: r.span,
                position: *position,
                revision: 0,
                target: None,
                installed: None,
                given: false,
                path,
            });
            *position += 1;
        }
        counts.add(paths.counts());

        // Preserve the actual containment slot before local assignments
        // are reduced to parent and child handles.
        for (&h, n) in handles.iter().zip(&build.nodes) {
            // Only textual construction proves origin. JSON and API creations
            // can have the same shape and absent spans as an implicit [1..1].
            if !restored && n.kind == Kind::Multiplicity && n.span == SourceSpan::ABSENT {
                if let Some(id) = n.owner {
                    let member = build.nodes.get(id.0 as usize).ok_or(Error::Foreign)?;
                    if let Some(owner) = member.owner.filter(|_| member.span == SourceSpan::ABSENT)
                    {
                        self.defaults.record(handle(owner)?, handle(id)?, h);
                    }
                }
            }
            for attr in &n.values {
                if !matches!(
                    attr.field,
                    Field::OwnedRelationship | Field::OwnedRelatedElement
                ) {
                    continue;
                }
                if let Value::Element(id) = attr.value {
                    let child = handle(id)?;
                    store.push_child(h, child);
                    if attr.field == Field::OwnedRelatedElement {
                        store.nodes_mut()[child.slot()].owned_as_related = true;
                        // What the body of a dependency owns acts as a
                        // supplier. Supplied records list it already.
                        if !restored && n.kind == Kind::Dependency {
                            let key = (h, structure::Side::Target);
                            self.dependency_tails.entry(key).or_default().push(child);
                        }
                    }
                }
            }
        }
        for (h, mut n) in handles.iter().copied().zip(build.nodes) {
            let node = &mut store.nodes_mut()[h.slot()];
            node.parent = n.owner.map(handle).transpose()?;
            node.is_end = n.flag(Field::IsEnd);
            node.visibility = match n.text(Field::Visibility) {
                Some(value) => Visibility::parse(value)?,
                None if n.kind.is_a(Kind::Expose) => Visibility::Protected,
                None if n.kind.is_a(Kind::Import) => Visibility::Private,
                None => Visibility::Public,
            };
            let single = |field| {
                let mut values = n.elements(field);
                let first = values.next().map(handle).transpose()?;
                Ok(if values.next().is_some() { None } else { first })
            };
            if n.kind == Kind::Dependency && restored {
                for (field, side) in [
                    (Field::Source, structure::Side::Source),
                    (Field::Target, structure::Side::Target),
                ] {
                    let targets = n.elements(field).map(handle).collect::<Result<Vec<_>>>()?;
                    self.dependency_tails.insert((h, side), targets);
                }
            } else {
                node.source = single(Field::Source)?;
                node.target = single(Field::Target)?;
            }
            let name_fields = if n.kind.is_a(Kind::Membership) {
                (Field::MemberName, Field::MemberShortName)
            } else {
                (Field::DeclaredName, Field::DeclaredShortName)
            };
            for a in &mut n.values {
                match (a.field, &mut a.value) {
                    (field, Value::Text(name)) if field == name_fields.0 => {
                        node.has_name = true;
                        node.name = std::mem::take(name);
                    }
                    (field, Value::Text(name)) if field == name_fields.1 => {
                        node.short = Some(std::mem::take(name));
                    }
                    _ => {}
                }
            }
            n.values.retain(|a| {
                a.field != name_fields.0
                    && a.field != name_fields.1
                    && !matches!(
                        a.field,
                        Field::OwnedRelationship | Field::OwnedRelatedElement | Field::Visibility
                    )
                    && !matches!(a.value, Value::Projected(_))
                    // A restored document already has authoritative endpoint handles.
                    && !(restored && matches!(a.value, Value::Element(_)))
            });
            self.details.push(Extra::new(n.span, n.values));
        }
        Ok(handles)
    }

    fn index_separate(&mut self, id: Handle) -> Result<()> {
        let edge = self.session.store.get(id)?;
        let Some(source) = edge.source else {
            return Ok(());
        };
        if edge.parent == Some(source)
            || !(edge.kind.is_a(Kind::FeatureTyping) || edge.kind.is_a(Kind::Subsetting))
            || self.containing_document(id)?.is_none()
        {
            return Ok(());
        }
        if edge.kind.is_a(Kind::Redefinition) {
            self.session.may_redefine(source)?;
        }
        // Binding order may differ from declaration order.
        let list = self.session.separate.entry(source).or_default();
        if let Err(at) = list.binary_search(&id) {
            list.insert(at, id);
        }
        Ok(())
    }

    fn index_sources(&mut self) -> Result<()> {
        self.roots.clear();
        self.has_library = false;
        self.session.separate.clear();
        self.session.scope_index.clear();
        self.session.scopes.clear();
        let store = &self.session.store;
        for document in &self.documents {
            self.has_library |= document.source.role == SourceRole::Library;
            // Edits can move memberships across document boundaries.
            for &h in &store.nodes()[document.root.slot()].children {
                let node = &store.nodes()[h.slot()];
                // Only visible memberships enter global resolution (KerML
                // 8.2.3.5.2–3). Lexical lookup still sees local declarations.
                if node.kind.is_a(Kind::Membership)
                    && !node.owned_as_related
                    && node.visibility == Visibility::Public
                {
                    let long = node.name.as_str();
                    let short = node.short.as_deref().filter(|&s| s != long);
                    for key in [Some(long), short]
                        .into_iter()
                        .flatten()
                        .filter(|s| !s.is_empty())
                    {
                        let members = self.roots.entry(key.to_owned()).or_default();
                        match document.source.role {
                            SourceRole::Library => members.library.push(h),
                            SourceRole::Model => members.model.push(h),
                        }
                    }
                }
            }
        }
        // Restore retained endpoints after edits and interchange loading.
        let mut separate = Vec::new();
        for (slot, node) in store.nodes().iter().enumerate() {
            if node.source.is_some()
                && node.source != node.parent
                && node.kind.is_a(Kind::Specialization)
            {
                separate.push(store.at(slot)?);
            }
        }
        for edge in separate {
            self.index_separate(edge)?;
        }
        self.stored_imports()
    }

    /// Binding is required after changing the source or model.
    pub fn is_bound(&self) -> bool {
        self.bound
    }

    /// An installed expansion can be empty or contain deferred subjects.
    pub fn is_expanded(&self) -> bool {
        self.generated_flags
            .as_ref()
            .is_some_and(|x| x.partial.is_none())
    }

    /// A membership or validation query installed a subset of the planned relationships.
    pub fn is_partially_expanded(&self) -> bool {
        self.generated_flags
            .as_ref()
            .is_some_and(|x| x.partial.is_some())
    }

    pub fn documents(&self) -> &[Document] {
        &self.documents
    }
    pub fn references(&self) -> &[Site] {
        &self.sites
    }

    /// Indices in [Self::references] for the given source document.
    /// A site keeps its original document even if its owner moves.
    pub fn reference_range(&self, document: usize) -> Result<Range<usize>> {
        let slots = &self.documents.get(document).ok_or(Error::Missing)?.slots;
        // Mounting appends one document's nodes and sites together. Within
        // a document the owners can be in any order, but every slot from a
        // previous document precedes this one. Edits preserve those slots.
        let boundary = |slot| self.sites.partition_point(|site| site.owner.slot() < slot);
        Ok(boundary(slots.start)..boundary(slots.end))
    }

    /// The references written in this element, with their index in
    /// [Self::references]. A created element has none.
    fn sites_of(&self, h: Handle) -> impl Iterator<Item = (usize, &Site)> {
        let order = self.sites_by_owner.get_or_init(|| {
            let mut order: Vec<_> = (0..self.sites.len()).collect();
            order.sort_by_key(|&i| self.sites[i].owner);
            order
        });
        let start = order.partition_point(|&i| self.sites[i].owner < h);
        order[start..]
            .iter()
            .map(|&i| (i, &self.sites[i]))
            .take_while(move |(_, site)| site.owner == h)
    }

    pub fn kind(&self, h: Handle) -> Result<Kind> {
        self.session.kind(h)
    }
    pub fn name(&self, h: Handle) -> Result<&str> {
        let node = self.session.store.get(h)?;
        // An anonymous rendering can itself be the target of an inherited
        // redefinition. Keep the derived spelling out of declaredName.
        if self.bound && node.kind == Kind::RenderingUsage && !node.has_name {
            return Ok(self.current_names()?.effective_name(h)?.unwrap_or_default());
        }
        Ok(&node.name)
    }
    pub fn parent(&self, h: Handle) -> Result<Option<Handle>> {
        self.session.parent(h)
    }
    pub fn children(&self, h: Handle) -> Result<&[Handle]> {
        Ok(&self.session.store.get(h)?.children)
    }
    pub fn element(&self, file: usize, index: usize) -> Result<Handle> {
        let range = &self.documents.get(file).ok_or(Error::Missing)?.slots;
        if index >= range.len() {
            return Err(Error::Missing);
        }
        self.session.store.at(range.start + index)
    }

    /// The current record at a zero-based index in elements(). Save its handle
    /// for later use. An edit can replace the record at a generated index.
    pub fn element_at(&self, index: usize) -> Result<Handle> {
        self.session.store.at(index)
    }

    /// Current records in model order, including detached and generated elements.
    pub fn elements(&self) -> impl ExactSizeIterator<Item = Handle> + '_ {
        let store = &self.session.store;
        (0..store.nodes().len()).map(|slot| store.at(slot).expect("current model slot"))
    }

    /// Parsed, restored and created elements, excluding the current expansion.
    pub fn explicit_elements(&self) -> impl ExactSizeIterator<Item = Handle> + '_ {
        self.elements().take(self.details.len())
    }

    fn source_slot_count(&self) -> usize {
        self.documents.last().map_or(0, |doc| doc.slots.end)
    }

    /// Created and generated elements have no source-local index and return Error::Missing.
    pub fn location(&self, h: Handle) -> Result<(usize, usize)> {
        self.session.store.get(h)?;
        let file = self.documents.partition_point(|d| d.slots.end <= h.slot());
        let doc = self.documents.get(file).ok_or(Error::Missing)?;
        Ok((file, h.slot() - doc.slots.start))
    }
    /// Current source by containment. The original slot and span remain
    /// available through location() and span() across moves and detaches.
    pub fn containing_document(&self, mut h: Handle) -> Result<Option<usize>> {
        while let Some(parent) = self.parent(h)? {
            h = parent;
        }
        if h.slot() >= self.source_slot_count() {
            return Ok(None);
        }
        let (index, _) = self.location(h)?;
        Ok((self.documents[index].root == h).then_some(index))
    }

    /// Whether the element currently stands in a library source.
    #[doc(hidden)]
    pub fn in_library_source(&self, h: Handle) -> Result<bool> {
        Ok(self
            .containing_document(h)?
            .is_some_and(|index| self.documents[index].source.role == SourceRole::Library))
    }

    /// Whether the element was loaded with a library source.
    #[doc(hidden)]
    pub fn came_with_library(&self, h: Handle) -> bool {
        let file = self.location(h).map(|(file, _)| file);
        file.is_ok_and(|file| self.documents[file].source.role == SourceRole::Library)
    }

    pub fn span(&self, h: Handle) -> Result<Option<SourceSpan>> {
        self.session.store.get(h)?;
        let Some(extra) = self.details.get(h.slot()) else {
            return Ok(None);
        };
        let span = extra.span;
        Ok((span != SourceSpan::ABSENT).then_some(span))
    }
    /// Identity of a source element. It follows from the content of its
    /// document and its index there unless restored from interchange.
    /// A mounted library can supply provisional path IDs before binding.
    /// Use element_id for stable identities, including generated elements.
    pub fn source_id(&self, h: Handle) -> Result<Uuid> {
        let (file, index) = self.location(h)?;
        if let Some(ids) = &self.supplied_ids {
            return ids.values.get(h.slot()).copied().ok_or(Error::Missing);
        }
        if let Some(id) = self.library_id_at(file, index)? {
            return Ok(id);
        }
        let seed = self.document_seed(file);
        Ok(crate::library_ids::numbered_id(seed, index))
    }

    /// Before binding, this uses construction names. Bound libraries use
    /// resolved member names. Generated elements have no source library ID.
    pub fn library_id(&self, h: Handle) -> Result<Option<Uuid>> {
        let (file, index) = match self.location(h) {
            Ok(pos) => pos,
            Err(Error::Missing) => return Ok(None),
            Err(error) => return Err(error),
        };
        self.library_id_at(file, index)
    }
    /// Whether a source or an edit sets this flag. What completion adds has no
    /// flags of its own.
    #[doc(hidden)]
    pub fn flag(&self, h: Handle, field: Field) -> bool {
        self.details.get(h.slot()).is_some_and(|row| {
            let mut values = row.values().iter();
            values.any(|a| a.field == field && a.value == Value::Flag(true))
        })
    }
}
