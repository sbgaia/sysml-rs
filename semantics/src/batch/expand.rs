//! Materialize implied relationships after calculating their endpoints against
//! one immutable graph. Source slots, spellings and byte ranges remain stable.
mod directions;
mod scope;
mod withheld;
pub(super) use directions::direction_excluding;
pub use directions::{direction, direction_of, input, specializes};
pub(super) use scope::Request;

use super::{
    bindings::Bindings,
    cross::{Crossing, Product},
    inferred::Deferred,
    shared::LibraryRows,
    Batch, Field,
};
use crate::{Error, Handle, Kind, Result};
use std::collections::{HashMap, HashSet};

pub(super) struct Expansion {
    // Set to answer from the stated relationships alone.
    omitted: bool,
    pub(super) partial: Option<Box<scope::PartialCompletion>>,
    pub(super) ids: std::sync::OnceLock<Result<Box<[uuid::Uuid]>>>,
    // Plan position and allocated slots for each uninterrupted run of
    // selected steps. Eager completion uses allocation order directly.
    export_runs: Vec<(usize, std::ops::Range<usize>)>,
    implied: Vec<bool>,
    deferred: Deferred,
    withheld: withheld::Withheld,
    pub(super) flow_directions: Vec<Handle>,
}

impl Expansion {
    /// A completion that added nothing. Queries then read the relationships
    /// that are present instead of waiting for implied ones.
    pub(super) fn nothing() -> Self {
        Self {
            omitted: true,
            partial: None,
            ids: Default::default(),
            export_runs: Vec::new(),
            implied: Vec::new(),
            deferred: Deferred::default(),
            withheld: Default::default(),
            flow_directions: Vec::new(),
        }
    }
}

impl Batch {
    /// Whether queries describe the model without its implied relationships.
    pub(super) fn omits_implied(&self) -> bool {
        self.generated_flags.as_ref().is_some_and(|x| x.omitted)
    }

    /// Whether completion left a subject of this document undecided.
    #[doc(hidden)]
    pub fn has_deferred(&self, document: usize) -> bool {
        self.generated_flags.as_ref().is_some_and(|flags| {
            let mut subjects = flags.deferred.subjects();
            subjects.any(|h| self.containing_document(h) == Ok(Some(document)))
        })
    }

    /// Subjects whose bindings prevented installation of their implied links.
    pub fn deferred_types(&self) -> Result<usize> {
        let flags = self.generated_flags.as_ref().ok_or(Error::Pending)?;
        let mut count = 0;
        for h in flags.deferred.subjects() {
            if self.containing_document(h)?.is_some() {
                count += 1;
            }
        }
        Ok(count)
    }

    #[doc(hidden)]
    pub fn export_slots(&self) -> impl Iterator<Item = usize> + Clone + Send + '_ {
        let runs = self
            .generated_flags
            .as_ref()
            .map_or(&[][..], |f| f.export_runs.as_slice());
        let prefix = if runs.is_empty() {
            self.session.store.nodes().len()
        } else {
            self.details.len()
        };
        (0..prefix).chain(runs.iter().flat_map(|(_, slots)| slots.clone()))
    }

    /// Walk only elements created after source construction, including
    /// memberships and chain links which support an implied relationship.
    pub fn generated(&self) -> impl ExactSizeIterator<Item = Handle> + '_ {
        let store = &self.session.store;
        (self.details.len()..store.nodes().len())
            .map(|slot| store.at(slot).expect("slot in the current store"))
    }

    /// Index the current expansion in the same order as `generated()`.
    /// Ask the store for a handle so a reused slot gets its new owner after an edit.
    pub fn generated_at(&self, index: usize) -> Result<Handle> {
        let slot = self
            .details
            .len()
            .checked_add(index)
            .ok_or(Error::Missing)?;
        self.session.store.at(slot)
    }

    /// Whether the current expansion added this record. An edit retires it.
    pub fn is_generated(&self, h: Handle) -> Result<bool> {
        self.kind(h).map(|_| h.slot() >= self.details.len())
    }

    /// Whether completion derived this relationship. That holds for each one
    /// that it adds, also for those inside another, such as the memberships
    /// and references of an implied binding.
    pub fn is_implied(&self, h: Handle) -> Result<bool> {
        if self.is_generated(h)? {
            return Ok(self.kind(h)?.is_a(Kind::Relationship));
        }
        Ok(self.flag(h, Field::IsImplied))
    }

    /// Whether a semantic rule asks for this implied relationship itself. The
    /// others support one that is required, or complete a shorthand.
    pub fn is_required(&self, h: Handle) -> Result<bool> {
        self.session.store.get(h)?;
        let Some(slot) = h.slot().checked_sub(self.details.len()) else {
            return Ok(self.flag(h, Field::IsImplied));
        };
        let flags = self.generated_flags.as_ref();
        flags
            .and_then(|flags| flags.implied.get(slot).copied())
            .ok_or(Error::Missing)
    }

    #[doc(hidden)]
    pub fn completion_deferred(&self, h: Handle) -> bool {
        self.generated_flags
            .as_ref()
            .is_some_and(|flags| flags.deferred.contains(h))
    }

    /// An open name can still add a general to this type.
    #[doc(hidden)]
    pub fn open_generals(&self, h: Handle) -> bool {
        self.generated_flags
            .as_ref()
            .is_some_and(|flags| flags.deferred.open_generals(h))
    }

    /// The installed generals of this type may still gain one of any type.
    pub(super) fn undecided_type(&self, h: Handle) -> bool {
        self.generated_flags
            .as_ref()
            .is_some_and(|flags| flags.deferred.is_undecided_type(h))
    }

    /// An open name can still lead from this type to the target. The links of
    /// a control node are library features.
    pub(super) fn open_route(&self, h: Handle, target: Handle) -> Result<bool> {
        Ok(self.open_generals(h)
            && (self.withheld_generals(h)
                || self.undecided_type(h)
                || self.in_library_source(target)?))
    }

    /// An open name can still add a typing or an ordinary subsetting.
    #[doc(hidden)]
    pub fn open_typing(&self, h: Handle) -> bool {
        self.generated_flags
            .as_ref()
            .is_some_and(|flags| flags.deferred.open_typing(h))
    }

    /// An open name can still make this feature redefine another.
    #[doc(hidden)]
    pub fn open_redefinitions(&self, h: Handle) -> bool {
        self.generated_flags
            .as_ref()
            .is_some_and(|flags| flags.deferred.open_redefinitions(h))
    }

    /// The generals known for a type whose implied relationships are withheld.
    pub(super) fn known_generals(&self, h: Handle) -> impl Iterator<Item = Handle> + '_ {
        self.completion_deferred(h)
            .then(|| {
                let known = self.session.library_generals.get(h).into_iter().flatten();
                known.chain(
                    self.session
                        .role_redefinitions
                        .get(&h)
                        .into_iter()
                        .flatten(),
                )
            })
            .into_iter()
            .flatten()
            .copied()
    }

    /// The implied generals of this type are neither installed nor all known.
    pub(super) fn withheld_generals(&self, h: Handle) -> bool {
        self.generated_flags
            .as_ref()
            .is_some_and(|flags| flags.deferred.withheld_generals(h))
    }

    /// An implied redefinition of this feature is not known.
    pub(super) fn withheld_redefinitions(&self, h: Handle) -> bool {
        self.generated_flags
            .as_ref()
            .is_some_and(|flags| flags.deferred.withheld_redefinitions(h))
    }

    /// An open name can still add a featuring type to this feature.
    pub(super) fn open_domain(&self, h: Handle) -> bool {
        self.generated_flags
            .as_ref()
            .is_some_and(|flags| flags.deferred.open_domain(h))
    }

    /// An open name can still bind the subject of this usage or the result
    /// of this expression.
    pub(super) fn open_binding(&self, h: Handle) -> bool {
        self.generated_flags
            .as_ref()
            .is_some_and(|flags| flags.deferred.is_undecided_binding(h))
    }

    /// Some completed element can still change with an open name.
    pub(super) fn has_undecided(&self) -> bool {
        self.generated_flags
            .as_ref()
            .is_some_and(|flags| flags.deferred.has_undecided())
    }

    /// An open name can still add an owned feature to this type.
    pub(super) fn open_features(&self, h: Handle) -> bool {
        self.generated_flags
            .as_ref()
            .is_some_and(|flags| flags.deferred.open_features(h))
    }

    /// An open name can still add a directed feature to this type.
    #[doc(hidden)]
    pub fn open_parameters(&self, h: Handle) -> bool {
        self.generated_flags
            .as_ref()
            .is_some_and(|flags| flags.deferred.open_parameters(h))
    }

    /// Settled featuring types that cannot be installed yet.
    pub(super) fn withheld_domains(&self, h: Handle) -> &[Handle] {
        self.generated_flags
            .as_ref()
            .map_or(&[], |flags| flags.withheld.domains(h))
    }

    /// The isImpliedIncluded flag. It holds for whatever has an implied
    /// relationship and for each element that completion adds.
    #[doc(hidden)]
    pub fn includes_implied(&self, h: Handle) -> Result<bool> {
        let generated = |h: &Handle| h.slot() >= self.details.len();
        Ok(generated(&h) || self.is_completed(h)? || self.children(h)?.iter().any(generated))
    }

    /// Whether the implied relationships of this element are all there, so
    /// that the absence of one is an answer.
    #[doc(hidden)]
    pub fn is_completed(&self, h: Handle) -> Result<bool> {
        let node = self.session.store.get(h)?;
        if h.slot() >= self.details.len() {
            return Ok(!self.completion_deferred(h));
        }
        // The embedded chain of a specialization is an endpoint. A referenced
        // chain is itself a completion subject. What completion passes over,
        // such as a detached type, keeps its stored value.
        if self.installed(h)
            && node.kind.is_a(Kind::Type)
            && !self.completion_deferred(h)
            && !(node.kind == Kind::Feature && self.embedded_chain(h)?)
        {
            return Ok(true);
        }
        Ok(self.flag(h, Field::IsImpliedIncluded))
    }

    pub fn is_end(&self, h: Handle) -> Result<bool> {
        Ok(self.session.store.get(h)?.is_end)
    }

    /// Singular stored ends, or the two referenced features of a binding.
    /// A missing or non-singleton stored slot has no singular value.
    pub fn ends(&self, h: Handle) -> Result<(Option<Handle>, Option<Handle>)> {
        let node = self.session.store.narrow(h, Kind::Relationship)?;
        if node.kind == Kind::Dependency {
            use super::structure::Side;
            let single = |side| match self.dependency_end(h, side).as_slice() {
                [only] => Some(*only),
                _ => None,
            };
            return Ok((single(Side::Source), single(Side::Target)));
        }
        if node.kind.is_a(Kind::BindingConnector) {
            let [source, target] = self.owned_ends(h)?[..] else {
                return Err(Error::Pending);
            };
            let reference = |end| self.first_target(end, Kind::ReferenceSubsetting).map(Some);
            return Ok((reference(source)?, reference(target)?));
        }
        Ok((node.source, node.target))
    }

    pub(super) fn allocate_generated(&mut self, kind: Kind, implied: bool) -> Result<Handle> {
        let flags = self.generated_flags.as_mut().ok_or(Error::Dirty)?;
        let store = &mut self.session.store;
        let h = store.create(kind, String::new())?;
        flags.implied.push(implied);
        Ok(h)
    }

    pub(super) fn add_generated(
        &mut self,
        parent: Handle,
        kind: Kind,
        implied: bool,
    ) -> Result<Handle> {
        let h = self.allocate_generated(kind, implied)?;
        self.session.store.attach(parent, h)?;
        Ok(h)
    }

    pub(super) fn attach_related(&mut self, edge: Handle, child: Handle) -> Result<()> {
        self.session.store.attach(edge, child)?;
        self.session.store.nodes_mut()[child.slot()].owned_as_related = true;
        Ok(())
    }

    pub(super) fn add_edge(
        &mut self,
        source: Handle,
        kind: Kind,
        target: Handle,
        implied: bool,
    ) -> Result<Handle> {
        let h = self.add_generated(source, kind, implied)?;
        let edge = &mut self.session.store.nodes_mut()[h.slot()];
        edge.source = Some(source);
        edge.target = Some(target);
        Ok(h)
    }

    // The relationship owns the chain, and the chain owns its ordered links.
    pub(super) fn add_chain(
        &mut self,
        source: Handle,
        kind: Kind,
        links: [Handle; 2],
        implied: bool,
    ) -> Result<Handle> {
        let chain = self.add_target(source, kind, implied)?;
        for link in links {
            self.add_edge(chain, Kind::FeatureChaining, link, false)?;
        }
        Ok(chain)
    }

    // A relationship to a new feature that it owns.
    fn add_target(&mut self, source: Handle, kind: Kind, implied: bool) -> Result<Handle> {
        self.add_owned_target(source, kind, Kind::Feature, implied)
    }

    pub(super) fn add_owned_target(
        &mut self,
        source: Handle,
        kind: Kind,
        target_kind: Kind,
        implied: bool,
    ) -> Result<Handle> {
        let edge = self.add_generated(source, kind, implied)?;
        let target = self.allocate_generated(target_kind, false)?;
        self.attach_related(edge, target)?;
        let rel = &mut self.session.store.nodes_mut()[edge.slot()];
        rel.source = Some(source);
        rel.target = Some(target);
        Ok(target)
    }

    // Each feature is typed by the last factor and featured by the product
    // of the preceding factors. A single preceding factor needs no feature.
    // The default is implied unless a corresponding product supplies it.
    fn add_product(&mut self, p: &Product) -> Result<()> {
        let [first, rest @ ..] = &p.factors[..] else {
            return Err(Error::Missing);
        };
        let mut owner = p.cross;
        for (&factor, default) in rest.iter().zip(&p.defaults[1..]).rev() {
            let outer = owner == p.cross;
            owner = self.add_target(owner, Kind::TypeFeaturing, outer)?;
            self.add_edge(owner, Kind::FeatureTyping, factor, false)?;
            if let Some(default) = default.filter(|_| !outer || p.generals.is_empty()) {
                self.add_edge(owner, Kind::Subsetting, default, true)?;
            }
        }
        self.add_edge(owner, Kind::TypeFeaturing, *first, false)?;
        Ok(())
    }

    // The association features the first link, whose values combine the
    // values of all the other ends.
    fn add_crossing(&mut self, crossing: &Crossing) -> Result<()> {
        let &Crossing { end, first, cross } = crossing;
        if let Some(first) = first {
            self.add_chain(end, Kind::CrossSubsetting, [first, cross], true)?;
            return Ok(());
        }
        let owner = self.owning_type(end)?.ok_or(Error::Missing)?;
        let types: Vec<_> = self.featuring_targets(cross).flatten().collect();
        let chain = self.add_target(end, Kind::CrossSubsetting, true)?;
        let first = self.add_target(chain, Kind::FeatureChaining, false)?;
        for t in types {
            self.add_edge(first, Kind::FeatureTyping, t, false)?;
        }
        self.add_edge(first, Kind::TypeFeaturing, owner, false)?;
        self.add_edge(chain, Kind::FeatureChaining, cross, false)?;
        Ok(())
    }

    /// Complete a load and pass the batch on to the caller.
    pub fn expand(mut self) -> Result<Self> {
        self.complete()?;
        Ok(self)
    }

    // Completion starts at document roots. Detached objects can still be
    // referenced, but neither they nor their children receive implicit edges.
    pub(super) fn defer_detached(&self, deferred: &mut Deferred) -> Result<HashSet<Handle>> {
        let store = &self.session.store;
        let mut detached = Vec::new();
        for (i, node) in store.nodes().iter().enumerate() {
            if node.parent.is_none() {
                let h = store.at(i)?;
                if self.containing_document(h)?.is_none() {
                    detached.push(h);
                }
            }
        }
        let mut types = HashSet::new();
        while let Some(h) = detached.pop() {
            let item = &store.nodes()[h.slot()];
            if item.kind.is_a(Kind::Type) {
                deferred.insert(h);
                types.insert(h);
            }
            detached.extend(&item.children);
        }
        Ok(types)
    }

    /// Install implied relationships in place. Repeating the operation
    /// preserves handles. A failed installation leaves the bound graph intact.
    pub fn complete(&mut self) -> Result<()> {
        self.complete_scope(scope::Request::All)
    }

    // All slots belong to the library. There is no model to extend its
    // generals or bind its subjects, so the entire graph can be planned.
    pub(super) fn plan_library(&self, threads: usize) -> Option<(LibraryRows, Bindings)> {
        let slots = self.details.len();
        let mut stage = self.prepare_stage(slots, threads).ok()?;
        Self::reusable_rows(slots, &mut stage.plan, &stage.bindings)
    }

    fn stage(&self, library: usize) -> Result<scope::CompletionPlan> {
        let mut stage = self.prepare_stage(library, self.threads)?;
        self.keep_library_rows(library, &mut stage.plan, &stage.bindings);
        Ok(stage)
    }

    fn prepare_stage(&self, library: usize, threads: usize) -> Result<scope::CompletionPlan> {
        let _index = self.session.index_names();
        let mut plan = self.plan(library, threads)?;
        let mut deferred = std::mem::take(&mut plan.deferred);
        let bindings = self.binding_plan(&plan.direct, &mut deferred, threads)?;
        // An unavailable typing, redefinition or value binding withholds
        // all implied links of its owner. Other owners remain eligible.
        let mut names = HashMap::new();
        plan.defer_products(&mut deferred);
        let withheld = withheld::Withheld::select(self, &plan, &mut deferred)?;
        if !deferred.is_empty() {
            plan.triggers
                .retain(|t| !deferred.contains(t.owner) && !deferred.contains(t.call));
            plan.direct.retain(|row| {
                if !deferred.contains(row.owner) {
                    return true;
                }
                // A missing value binding can block installation of a known
                // parameter role. Keep its first redefinition for name queries.
                if row.kind == Kind::Redefinition {
                    names.entry(row.source).or_insert(row.target);
                }
                false
            });
            plan.chains.retain(|(owner, _)| !deferred.contains(*owner));
            plan.crossings.retain(|c| !deferred.contains(c.end));
            plan.products.retain(|p| !deferred.contains(p.cross));
            plan.control.retain(|h| !deferred.contains(h));
        }
        plan.deferred = deferred;
        Ok(scope::CompletionPlan {
            plan,
            bindings,
            names,
            withheld,
        })
    }

    fn install_completion(
        &mut self,
        stage: &scope::CompletionPlan,
        previous: HashMap<Handle, Handle>,
        mut selected: impl FnMut(Handle, usize) -> bool,
    ) -> Result<HashMap<Handle, Handle>> {
        for row in &stage.plan.direct {
            if row.kind != Kind::BindingConnector
                && selected(row.owner, self.session.store.nodes().len())
            {
                self.add_edge(row.source, row.kind, row.target, true)?;
            }
        }
        for &(source, links) in &stage.plan.chains {
            if selected(source, self.session.store.nodes().len()) {
                self.add_chain(source, Kind::Subsetting, links, true)?;
            }
        }
        for p in &stage.plan.products {
            if selected(p.cross, self.session.store.nodes().len()) {
                self.add_product(p)?;
            }
        }
        for p in &stage.plan.products {
            if selected(p.cross, self.session.store.nodes().len()) {
                let product = self.cross_product(p.cross).ok_or(Error::Missing)?;
                for &general in &p.generals {
                    let target = self.cross_product(general).ok_or(Error::Missing)?;
                    self.add_edge(product, Kind::Subsetting, target, false)?;
                }
            }
            for &h in &p.dependents {
                if selected(h, self.session.store.nodes().len()) {
                    let product = self.cross_product(p.cross).ok_or(Error::Missing)?;
                    self.add_edge(h, Kind::TypeFeaturing, product, true)?;
                }
            }
        }
        for crossing in &stage.plan.crossings {
            if selected(crossing.end, self.session.store.nodes().len()) {
                self.add_crossing(crossing)?;
            }
        }
        self.install_control_crosses(&stage.plan.control, &mut selected)?;
        let installed =
            self.install_bindings(&stage.bindings, &stage.plan.triggers, previous, selected)?;
        self.order_completed_relationships()?;
        Ok(installed)
    }

    /// Paths of appended elements depend on sibling position. Keep the
    /// authored prefix and the order of peers within a phase intact.
    /// Memberships precede end and typing links, then redefinitions and
    /// other specializations. Featuring contexts come last.
    fn order_completed_relationships(&mut self) -> Result<()> {
        let start = self.details.len();
        for slot in 0..start {
            let item = &self.session.store.nodes()[slot];
            // The one generated input of a trigger precedes its return.
            // Only the suffix after the last source edge needs sorting.
            let first = if item.kind == Kind::TriggerInvocationExpression {
                item.children
                    .iter()
                    .rposition(|id| id.slot() < start)
                    .map_or(0, |i| i + 1)
            } else {
                item.children.partition_point(|h| h.slot() < start)
            };
            if item.children.len() - first < 2 {
                continue;
            }
            // An invocation can subset both the library evaluation and the
            // invoked feature. The default comes first in its list of generals.
            let invoked = if item.kind == Kind::InvocationExpression {
                self.feature_referent(self.session.store.at(slot)?)?
            } else {
                None
            };
            let (source, generated) = self.session.store.nodes_mut().split_at_mut(start);
            source[slot].children[first..].sort_by_key(|h| {
                let edge = &generated[h.slot() - start];
                match edge.kind {
                    Kind::OwningMembership | Kind::FeatureMembership => 0,
                    Kind::CrossSubsetting => 1,
                    Kind::FeatureTyping => 2,
                    Kind::Redefinition => 3,
                    Kind::Subsetting if invoked.is_some() && edge.target == invoked => 5,
                    Kind::TypeFeaturing => 6,
                    _ => 4,
                }
            });
        }
        Ok(())
    }
}
