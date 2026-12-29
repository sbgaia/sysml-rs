//! Mount a closed, unexpanded model from strict interchange.
//! Input order and identities are authoritative. Source text, byte ranges
//! and reference spellings do not travel in a strict JSON document.
use super::super::Library;
use super::references::{self, Place};
use super::{Batch, Field, Kind};
use crate::batch::{
    identity::path_ids, identity::RestoredIds, structure::Side, Document, LibraryChange,
};
use crate::builder::{reference_route, Build, BuildRecord, Id};
use crate::sources::{Source, SourceRole};
use crate::{Error, Handle, Result};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use uuid::Uuid;

/// Where the records of an export came from. The array has no place for it.
/// Obtain it from [Batch::layout] when writing the export and supply only
/// trusted metadata when reading.
#[derive(Debug, Clone, Default)]
pub struct Layout {
    /// Each source in order, with its explicit record count and the offset
    /// of its root when a detached Namespace makes that ambiguous.
    pub sources: Vec<(Source, usize, Option<usize>)>,
    /// Explicit records appended after the sources with [Batch::create].
    pub created: usize,
    /// See [Batch::creation_cursor].
    pub cursor: Option<usize>,
    /// Whether generated records follow the explicit ones.
    pub completed: bool,
    pub edits: EditState,
    /// Whether the records alone say what is a library. One that was edited
    /// then keeps the identities that it states.
    pub inferred: bool,
}

/// What earlier edits leave behind that the records cannot tell. Without it
/// a restored model has the same records, but an implicit multiplicity counts
/// as authored and an unfinished relationship is refused as damaged.
/// Records are named by position.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditState {
    /// Each usage with the membership and multiplicity it implies, also while
    /// a subsetting keeps that pair detached.
    pub implicit_multiplicities: Vec<[usize; 3]>,
    /// Relationships whose [Field::Source] or [Field::Target] is still to be
    /// assigned, with no spelling to recover it from.
    pub empty_ends: Vec<(usize, Field)>,
}

/// The first reason why a graph cannot become a live model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreError {
    pub error: Error,
    pub element_id: Option<String>,
    /// Empty if only the error is known.
    pub reason: &'static str,
}

impl std::fmt::Display for RestoreError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(id) = &self.element_id {
            write!(out, "element {id}, ")?;
        }
        match self.reason {
            "" => self.error.fmt(out),
            reason => out.write_str(reason),
        }
    }
}
impl std::error::Error for RestoreError {}

/// A refusal that still names its record by position.
#[derive(Debug)]
pub struct Fault {
    error: Error,
    record: Option<usize>,
    reason: &'static str,
}

impl From<Error> for Fault {
    fn from(error: Error) -> Self {
        Self {
            error,
            record: None,
            reason: "",
        }
    }
}

impl Fault {
    pub fn record(&self) -> Option<usize> {
        self.record
    }

    pub fn at(record: impl Into<Option<usize>>, reason: &'static str) -> Self {
        Self {
            error: Error::Unsupported,
            record: record.into(),
            reason,
        }
    }

    pub fn named(self, id: impl FnOnce(usize) -> Option<String>) -> RestoreError {
        RestoreError {
            error: self.error,
            element_id: self.record.and_then(id),
            reason: self.reason,
        }
    }
}

impl Batch {
    /// The layout to save beside the JSON written from this same state.
    pub fn layout(&self) -> Result<Layout> {
        let sources = self.documents.iter().enumerate().map(|(i, doc)| {
            let source = doc.source.clone();
            Ok((source, doc.element_count(), self.json_root_index(i)?))
        });
        Ok(Layout {
            sources: sources.collect::<Result<_>>()?,
            created: self.details.len() - self.source_slot_count(),
            cursor: Some(self.creation_cursor()),
            completed: self.is_expanded(),
            edits: self.edit_state(),
            inferred: false,
        })
    }

    pub fn edit_state(&self) -> EditState {
        EditState {
            implicit_multiplicities: self.implicit_multiplicities(),
            empty_ends: self.empty_ends(),
        }
    }

    pub(super) fn empty_ends(&self) -> Vec<(usize, Field)> {
        let nodes = &self.session.store.nodes()[..self.details.len()];
        // An open reference has to keep its spelling instead.
        let mut open = HashSet::new();
        for site in self.sites.iter().filter(|site| site.target.is_none()) {
            let route = reference_route(nodes[site.owner.slot()].kind, site.field);
            open.extend(route.map(|route| (site.owner, route.root)));
        }
        let dependencies = self.multi_ends();
        let mut empty_ends = Vec::new();
        for (h, node) in self.explicit_elements().zip(nodes) {
            let k = node.kind;
            if !k.is_a(Kind::Relationship) || k.is_a(Kind::Association) || k.is_a(Kind::Connector) {
                continue;
            }
            let kind = |h: Handle| self.session.store.nodes()[h.slot()].kind;
            let owner = self.owning_related_element(h).map(kind);
            let member = self.related_children(h, true).next().map(kind);
            for (side, field, near) in [
                (Side::Source, Field::Source, owner),
                (Side::Target, Field::Target, member),
            ] {
                let empty = if k == Kind::Dependency {
                    dependencies.get(&(h, side)).is_none_or(Vec::is_empty)
                } else {
                    side.stored(node).is_none()
                };
                if empty && !vacant(k, field, near) && !open.contains(&(h, field)) {
                    empty_ends.push((h.slot(), field));
                }
            }
        }
        empty_ends
    }

    /// Names in the file that differ from what the model derives, by
    /// membership. The derived name counts (KerML 8.3.1, derivation
    /// constraints). Without the implied relationships the other tool can
    /// have used, the records cannot tell whether such a name was correct.
    pub fn replaced_names(&self) -> &[(Handle, MemberName)] {
        &self.replaced_names
    }

    /// Take the names the file supplies for unnamed features. A membership
    /// derives them, and its stored spelling takes part in lookup. As in a
    /// model read from text, only an explicit naming edge may lend one there.
    fn take_member_names(&mut self) -> HashMap<usize, MemberName> {
        let mut supplied = HashMap::new();
        for slot in self.settled..self.session.store.nodes().len() {
            let nodes = self.session.store.nodes();
            let node = &nodes[slot];
            let unnamed = node.kind.is_a(Kind::OwningMembership)
                && node.target.is_some_and(|h| {
                    let item = &nodes[h.slot()];
                    item.kind.is_a(Kind::Feature) && !item.has_name && item.short.is_none()
                });
            if unnamed && !self.saved_transition_link(slot) {
                let node = &mut self.session.store.nodes_mut()[slot];
                let name = std::mem::take(&mut node.name);
                let long = std::mem::take(&mut node.has_name).then_some(name);
                supplied.insert(slot, (long, node.short.take()));
            }
        }
        supplied
    }

    /// Earlier versions saved an unnamed feature in each transition, and only
    /// its membership tells that it redefines transitionLink. The name stays,
    /// so that those files keep their library identities.
    pub(in crate::batch) fn saved_transition_link(&self, slot: usize) -> bool {
        let nodes = self.session.store.nodes();
        let node = &nodes[slot];
        let kind = |h: Option<Handle>| h.map(|h| nodes[h.slot()].kind);
        node.kind == Kind::FeatureMembership
            && node.name == "transitionLink"
            && kind(node.parent) == Some(Kind::TransitionUsage)
            && kind(node.target) == Some(Kind::ReferenceUsage)
            && node.target.is_some_and(|h| {
                let feature = &nodes[h.slot()];
                !feature.has_name && feature.short.is_none() && feature.children.is_empty()
            })
    }

    fn is_root_namespace(&self, slot: usize) -> bool {
        let node = &self.session.store.nodes()[slot];
        node.parent.is_none() && node.kind == Kind::Namespace
    }

    /// The zero-based root offset to include in the layout
    /// when a detached Namespace shares the root's original document.
    pub fn json_root_index(&self, document: usize) -> Result<Option<usize>> {
        let doc = self.documents.get(document).ok_or(Error::Missing)?;
        let root = doc.root.slot();
        let ambiguous = doc
            .slots
            .clone()
            .any(|slot| slot != root && self.is_root_namespace(slot));
        Ok(ambiguous.then_some(root - doc.slots.start))
    }
}

/// A model with the answers of its file, which are still to be checked. Those
/// of a completed export hold after completion.
pub struct Mounted {
    batch: Batch,
    ends: Vec<EndView>,
    /// The slot of the first record. The elements of a library precede it.
    first: usize,
    supplied: HashMap<usize, MemberName>,
    spelled: Option<Spelled>,
}

impl Mounted {
    pub fn first(&self) -> usize {
        self.first
    }
    pub fn complete(&mut self) -> Result<&Batch> {
        self.batch.complete()?;
        self.ends.clear();
        Ok(&self.batch)
    }

    pub fn checked_with(
        self,
        compare: impl FnOnce(&Batch) -> std::result::Result<super::Reopened, Fault>,
    ) -> std::result::Result<Batch, Fault> {
        let mut batch = self.checked()?;
        let found = compare(&batch)?;
        if !found.implied.is_empty() || !found.ends.is_empty() {
            batch.reopened = Some(Box::new(found));
        }
        Ok(batch)
    }

    pub fn checked(mut self) -> std::result::Result<Batch, Fault> {
        let spelled = self.spelled.as_ref();
        let views = (self.ends, self.supplied);
        self.batch.replaced_names = check_views(&self.batch, self.first, views, spelled)?;
        self.batch.drop_derived_flags(self.first)?;
        Ok(self.batch)
    }
}

pub fn mount(
    mut model: Build,
    identities: &[Arc<str>],
    related: &[bool],
    places: &[Place<Id>],
    outside: Option<(&Library, std::result::Result<Vec<Handle>, Kind>)>,
    layout: Layout,
) -> std::result::Result<Mounted, Fault> {
    if identities.len() < model.nodes.len() || places.len() != model.references.len() {
        return Err(COUNTS);
    }
    let created = layout.created;
    let library = |(source, ..): &(Source, _, _)| source.role == SourceRole::Library;
    if outside.is_some() && layout.sources.iter().any(library) {
        let reason = "a file that is read over a library cannot have another one";
        return Err(Fault::at(None, reason));
    }
    let kinds: Vec<_> = model.nodes.iter().map(|n| n.kind).collect();
    let mut open = references::open_ends(&kinds, &model.references);
    open.extend(layout.edits.empty_ends);
    let ends = prepare_records(&mut model.nodes, &kinds, related, &open)?;
    let ids = identities[..kinds.len()]
        .iter()
        .enumerate()
        .map(|(i, text)| {
            Uuid::parse_str(text)
                .ok()
                .filter(|id| !id.is_nil() && id.to_string() == text.as_ref())
                .ok_or(Fault::at(i, "the identity is not a lowercase UUID"))
        })
        .collect::<std::result::Result<Box<[_]>, _>>()?;
    // Mount the complete graph together. Endpoints in one document
    // can refer to records in any other document or to later creations.
    let mut batch = match &outside {
        Some((library, _)) => library.open_for(&ids, model.references.len())?,
        None => {
            let mut batch = Batch::assemble(Vec::new())?;
            batch.supplied_ids = Some(RestoredIds::new(ids));
            batch
        }
    };
    let (first, first_site) = (batch.details.len(), batch.sites.len());
    let (outside, named) = outside.map_or((None, Ok(Vec::new())), |(library, named)| {
        (Some(library), named)
    });
    let named = named.map_err(|_| Error::Foreign)?;
    let handles = batch.mount_records(model, &named)?;
    let element = |id: Id| {
        let at = id.0 as usize;
        let named = || named.get(at - handles.len());
        handles
            .get(at)
            .or_else(named)
            .copied()
            .ok_or(Error::Foreign)
    };
    let ends = ends
        .into_iter()
        .map(|view| view.placed(first, element))
        .collect::<Result<Vec<_>>>()?;
    let places = places
        .iter()
        .map(|place| place.placed(element))
        .collect::<Result<Vec<_>>>()?;
    let lists = batch.attach_references(first_site, &places)?;
    let lists = lists.map_err(|edge| {
        Fault::at(
            edge - first,
            "the position of its name disagrees with its element",
        )
    })?;
    let supplied = batch.take_member_names();
    let spelled = if batch.sites.len() == first_site {
        None
    } else {
        Some(Spelled {
            pending: batch.restore_pending_names()?,
            open: batch.has_open_end(),
        })
    };
    batch.refresh_member_names()?;
    batch
        .restore_implicit_multiplicities(first, &layout.edits.implicit_multiplicities)
        .map_err(|usage| {
            Fault::at(
                usage,
                "the layout names another record as an implicit multiplicity",
            )
        })?;
    batch.note_omitted_multiplicities();
    let mut start = 0usize;
    for (source, count, root_index) in layout.sources {
        if source.role == SourceRole::Library && root_index.is_some() {
            return Err(Fault::at(None, "a library cannot select its root"));
        }
        let end = start.checked_add(count).ok_or(Error::Limit)?;
        let range = handles.get(start..end).ok_or(COUNTS)?;
        let mut roots = range.iter().copied().filter(|h| {
            root_index.is_none_or(|i| h.slot() - first - start == i)
                && batch.is_root_namespace(h.slot())
        });
        let root = roots.next().ok_or(Fault::at(
            None,
            "a source of the layout contains no root Namespace",
        ))?;
        if let Some(other) = roots.next() {
            return Err(Fault::at(
                other.slot() - first,
                "a source of the layout contains another root Namespace",
            ));
        }
        if source.role == SourceRole::Model && !matches!(source.entry, "json" | "sysml" | "kerml") {
            return Err(Fault::at(None, "a source has an unknown language"));
        }
        batch.documents.push(Document::new(
            source,
            root,
            first + start..first + end,
            path_ids([]),
        ));
        start = end;
    }
    if handles.len() - start != created {
        return Err(COUNTS);
    }
    match outside {
        None => batch.bind()?,
        Some(outside) => {
            if let Some(h) = outside.bind_over(&mut batch)? {
                return Err(changes_library(&batch, first, h));
            }
        }
    }
    batch
        .attach_reference_lists(lists, first_site, &places)
        .map_err(|edge| {
            Fault::at(
                edge - first,
                "the positions of its names disagree with the clients or suppliers",
            )
        })?;
    for file in 0..batch.documents.len() {
        if outside.is_none() && batch.documents[file].source.role == SourceRole::Library {
            let restored = match batch.restore_library_ids(file) {
                Err(Error::Unsupported) if layout.inferred => Ok(()),
                restored => restored,
            };
            restored.map_err(|error| Fault {
                error,
                record: Some(batch.documents[file].root.slot()),
                reason: match error {
                    Error::Unsupported => {
                        "an edited library cannot be loaded as a library, load it as a model"
                    }
                    Error::Pending => {
                        "a library has an unnamed feature that redefines a missing name, \
                         so its identities are not known"
                    }
                    _ => "a library does not keep its standard identities or containment",
                },
            })?;
            batch.library_change = Some(LibraryChange::Reopened);
        }
    }
    if let Some(cursor) = layout.cursor {
        let loaded = first + start;
        if cursor < created || cursor > loaded.saturating_mul(3).saturating_add(created) {
            return Err(Fault::at(
                None,
                "the creation cursor does not fit the layout",
            ));
        }
        batch
            .supplied_ids
            .as_mut()
            .ok_or(Error::Missing)?
            .next_birth = cursor;
    }
    Ok(Mounted {
        batch,
        ends,
        first,
        supplied,
        spelled,
    })
}

/// The record that extends a type of the library.
fn changes_library(batch: &Batch, first: usize, h: Handle) -> Fault {
    let nodes = &batch.session.store.nodes()[first..];
    let record = nodes.iter().position(|node| node.source == Some(h));
    Fault::at(
        record,
        "it gives a type of the library another general or another domain, \
         so the model needs a library of its own",
    )
}

const COUNTS: Fault = Fault {
    error: Error::Unsupported,
    record: None,
    reason: "the layout does not account for every record",
};

pub(super) struct EndView<T = Handle> {
    index: usize,
    source: Vec<T>,
    target: Vec<T>,
}

impl EndView<Id> {
    /// The same view in a model whose first record has this slot.
    fn placed(self, first: usize, element: impl Fn(Id) -> Result<Handle>) -> Result<EndView> {
        let placed = |ids: Vec<Id>| ids.into_iter().map(&element).collect::<Result<_>>();
        Ok(EndView {
            index: first + self.index,
            source: placed(self.source)?,
            target: placed(self.target)?,
        })
    }
}

/// The memberName and memberShortName of a membership.
pub type MemberName = (Option<String>, Option<String>);

// The state before binding of a model with lexical references.
struct Spelled {
    // Names an open reference spells, by membership.
    pending: HashMap<usize, String>,
    open: bool,
}

/// Whether containment determines this end and leaves it empty, given the
/// kind of the owner for a source or of the first member for a target.
fn vacant(kind: Kind, field: Field, near: Option<Kind>) -> bool {
    let expected = if field == Field::Source {
        crate::builder::source_owner(kind)
    } else {
        crate::builder::target_member(kind)
    };
    expected.is_some_and(|expected| !near.is_some_and(|k| k.is_a(expected)))
}

pub(super) fn prepare_records(
    nodes: &mut [BuildRecord],
    kinds: &[Kind],
    related: &[bool],
    open: &HashSet<(usize, Field)>,
) -> std::result::Result<Vec<EndView<Id>>, Fault> {
    if related.len() != nodes.len() {
        return Err(COUNTS);
    }
    // A shorthand transition with no state before it has no source. That is
    // its first member. An alias in its body still needs a target.
    let sources: HashSet<usize> = nodes
        .iter()
        .filter(|node| node.kind == Kind::TransitionUsage)
        .filter_map(|node| node.elements(Field::OwnedRelationship).next())
        .map(|id| id.0 as usize)
        .filter(|&index| kinds.get(index) == Some(&Kind::Membership))
        .collect();
    let mut ends = Vec::new();
    for (index, node) in nodes.iter_mut().enumerate() {
        let k = node.kind;
        // An expanded relationship has no trustworthy authored counterpart.
        if node.flag(Field::IsImplied) || node.flag(Field::IsImpliedIncluded) {
            return Err(Fault::at(
                index,
                "a completed export needs its completed layout",
            ));
        }
        if k.is_a(Kind::Association) || k.is_a(Kind::Connector) {
            // Keep these observations outside the live graph so they cannot
            // influence binding. check_views compares them with the ends.
            let [source, target]: [Vec<_>; 2] =
                [Field::Source, Field::Target].map(|f| node.elements(f).collect());
            ends.push(EndView {
                index,
                source,
                target,
            });
            node.values
                .retain(|v| !matches!(v.field, Field::Source | Field::Target));
        } else if k.is_a(Kind::Relationship) {
            // A missing end needs a spelling to recover.
            for field in [Field::Source, Field::Target] {
                // Only ownedRelationship supplies a containment-derived
                // source. An edge in ownedRelatedElement has a parent but
                // no owningRelatedElement, just like a detached edge.
                let near = if field == Field::Source {
                    node.owner.filter(|_| !related[index])
                } else {
                    node.elements(Field::OwnedRelatedElement).next()
                };
                let near = near
                    .map(|id| kinds.get(id.0 as usize).copied().ok_or(Error::Foreign))
                    .transpose()?;
                let vacant = vacant(k, field, near);
                let count = node.elements(field).count();
                let sourceless = field == Field::Target && sources.contains(&index);
                if count == 0 && (sourceless || open.contains(&(index, field))) {
                    continue;
                }
                if (count == 0) != vacant || count > 1 && k != Kind::Dependency {
                    let reason = match field {
                        Field::Source => "the source is missing or repeated",
                        _ => "the target is missing without a spelling, or repeated",
                    };
                    return Err(Fault::at(index, reason));
                }
            }
        }
    }
    Ok(ends)
}

// A feature without a declared name takes the name of its first redefined
// feature (KerML namingFeature), or of a referenced one in some roles. Only an
// explicit edge of that kind settles a supplied name. Any other one comes
// through an implied redefinition, which source records do not contain. Those
// relate features of types, so a plain member cannot have such a name.
fn implied_name(batch: &Batch, member: &crate::store::Node) -> bool {
    let nodes = batch.session.store.nodes();
    let Some(h) = member.target else {
        return false;
    };
    let item = &nodes[h.slot()];
    let refers =
        member.kind == Kind::VariantMembership || item.kind.naming_target(member.kind).is_some();
    member.kind.is_a(Kind::FeatureMembership)
        && !item.children.iter().any(|e| {
            let edge = &nodes[e.slot()];
            !edge.owned_as_related
                && edge.source == Some(h)
                && (edge.kind.is_a(Kind::Redefinition)
                    || refers && edge.kind.is_a(Kind::ReferenceSubsetting))
        })
}

// The live model derives these answers. Refuse an inconsistent record
// rather than silently replacing an explicit value on the next export.
// Beside spelled references an empty end list or an absent name can be a
// withheld answer. So can a false flag while a reference is open. A retry may
// settle any of them. Until then the native exporter names a member by the
// spelling of its reference, or by the default of a result.
fn check_views(
    batch: &Batch,
    first: usize,
    (ends, mut supplied): (Vec<EndView>, HashMap<usize, MemberName>),
    spelled: Option<&Spelled>,
) -> std::result::Result<Box<[(Handle, MemberName)]>, Fault> {
    if !ends.is_empty() {
        let shorthand = batch.succession_references()?.into_iter().collect();
        for view in ends {
            let h = batch.element_at(view.index)?;
            let actual = batch.participants(h, &shorthand, spelled.is_some())?;
            for (side, expected) in [(Side::Source, view.source), (Side::Target, view.target)] {
                let actual = references::end_list(&actual, side).iter().flatten();
                if !(spelled.is_some() && expected.is_empty()) && !actual.eq(&expected) {
                    let reason = match side {
                        Side::Source => "source disagrees with the ends",
                        Side::Target => "target disagrees with the ends",
                    };
                    return Err(Fault::at(view.index - first, reason));
                }
            }
        }
    }
    const NAME: &str = "memberName or memberShortName disagrees with the member";
    let names = batch.names()?;
    let store = &batch.session.store;
    let mut replaced = Vec::new();
    let explicit = batch.details.len();
    for (slot, node) in store.nodes()[..explicit].iter().enumerate().skip(first) {
        let h = store.at(slot)?;
        if node.kind.is_a(Kind::OwningMembership) {
            // Validate against the owned element. The membership can keep a
            // lookup default for an unnamed result, but cannot supply an alias.
            let effective = names.owned_member_names(h);
            let name = supplied.remove(&slot);
            let (long, short) = match &name {
                Some((long, short)) => (long.as_deref(), short.as_deref()),
                None => (
                    node.has_name.then_some(node.name.as_str()),
                    node.short.as_deref(),
                ),
            };
            let result = Some(node)
                .filter(|n| n.kind == Kind::ReturnParameterMembership)
                .and_then(|n| batch.return_member_name(n));
            if let Some(spelled) = spelled {
                let names = references::pending(effective)?.unwrap_or_default();
                let pending = spelled.pending.get(&slot).map(String::as_str);
                // The default stands in for a name that is not known yet.
                let default = result.filter(|_| names.0.is_none() || pending.is_some());
                let agrees = (long.is_none() || [names.0, default, pending].contains(&long))
                    && (short.is_none() || short == names.1);
                if !agrees {
                    match name.filter(|_| implied_name(batch, node)) {
                        Some(name) => replaced.push((h, name)),
                        None => return Err(Fault::at(slot - first, NAME)),
                    }
                }
                continue;
            }
            // Without the library that declares it, the name of a result can
            // stay open in the completed model. The export has none then.
            let effective = references::pending(effective)?.unwrap_or_default();
            let default = effective.0.is_none() && long == result;
            if !default && long != effective.0 || short != effective.1 {
                return Err(Fault::at(slot - first, NAME));
            }
        }
        // A conjugated port reads its computed name from its membership.
        // Compare that spelling independently with the containing port.
        if node.kind == Kind::ConjugatedPortDefinition
            && names.effective_name(h)? != batch.expected_conjugate_name(h).as_deref()
        {
            return Err(Fault::at(
                slot - first,
                "the conjugated port has another name",
            ));
        }
        if node.kind.is_a(Kind::Feature) {
            for (field, reason, value) in [
                (
                    Field::IsVariable,
                    "isVariable disagrees with the owner",
                    batch.is_variable(h),
                ),
                (
                    Field::IsConstant,
                    "isConstant disagrees with the owner",
                    batch.is_constant(h),
                ),
            ] {
                let supplied = batch.flag(h, field);
                // A deleted part can leave a flag open without an open name.
                let agrees = references::pending(value)?.is_none_or(|value| {
                    value == supplied || !supplied && spelled.is_some_and(|s| s.open)
                });
                if !agrees {
                    return Err(Fault::at(slot - first, reason));
                }
            }
        }
    }
    Ok(replaced.into())
}
