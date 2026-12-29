//! Implied TypeFeaturing edges between existing batch elements.
//! A variable whose snapshots need construction has no direct target yet.
use super::{cross::Product, generals::Anchor, inferred::Deferred, Batch, Field, Inferred};
use crate::handles::{HandleMap, HandleSet};
use crate::lists::Lists;
use crate::{Error, Handle, Kind, Result};
use std::collections::{BTreeMap, HashMap};
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Mutex,
};

pub(super) type OtherFeaturings = std::sync::OnceLock<BTreeMap<Handle, Vec<Option<Handle>>>>;

#[derive(Clone, Copy)]
enum Context {
    Direct(Handle),
    From(Handle),
    Snapshot,
}

/// The default featuring type of a connector.
#[derive(Clone, Copy)]
enum Common {
    Known(Option<Context>),
    /// Something that decides it is not resolved.
    Open,
    /// This connector is related and needs its own default first.
    After(Handle),
}

/// The library elements that decide whether a feature is variable.
#[derive(Clone, Copy)]
pub(super) struct Library {
    occurrence: Anchor,
    snapshots: Option<Handle>,
    self_link: Anchor,
    happens_link: Anchor,
    action: Anchor,
}

/// Fixed between changes of a bound graph.
pub(super) type Variability = std::sync::OnceLock<Result<Library>>;

impl Library {
    fn of(batch: &Batch) -> Result<Self> {
        Ok(Self {
            occurrence: batch.standard_anchor(&["Occurrences", "Occurrence"])?,
            snapshots: batch.standard_target(&["Occurrences", "Occurrence", "snapshots"])?,
            self_link: batch.standard_anchor(&["Links", "SelfLink"])?,
            happens_link: batch.standard_anchor(&["Occurrences", "HappensLink"])?,
            action: batch.standard_anchor(&["Actions", "Action"])?,
        })
    }
}

#[doc(hidden)]
pub struct Featuring<'a> {
    batch: &'a Batch,
    library: Library,
    occurrence_checks: Vec<AtomicU8>,
    usage_checks: Vec<AtomicU8>,
    crosses: Lists,
    pub(super) redefinitions: Lists,
    /// The defaults of the connectors that were asked for.
    commons: Mutex<HandleMap<Common>>,
}

impl Batch {
    // A separate TypeFeaturing declaration can name a feature in another
    // document. Only these edges need an inverse index. Completion appends
    // edges owned by their source, so only source edits invalidate it.
    fn other_featuring_targets(&self, h: Handle) -> &[Option<Handle>] {
        let index = self.other_featurings.get_or_init(|| {
            let mut index = BTreeMap::<_, Vec<_>>::new();
            for id in self.explicit_elements() {
                let edge = &self.session.store.nodes()[id.slot()];
                if edge.kind != Kind::TypeFeaturing || edge.source == edge.parent {
                    continue;
                }
                // A detached declaration keeps its ends for later reattachment,
                // but no longer contributes to its source's domain.
                let Some(feature) = edge.source else { continue };
                if self
                    .containing_document(id)
                    .expect("current model element")
                    .is_some()
                {
                    index.entry(feature).or_default().push(edge.target);
                }
            }
            index
        });
        index.get(&h).map_or(&[], Vec::as_slice)
    }

    // Use the same order during completion and on the installed graph.
    // Separate declarations precede owned links, including implied ones.
    #[doc(hidden)]
    pub fn featuring_targets(&self, h: Handle) -> impl Iterator<Item = Option<Handle>> + '_ {
        let owned = self.related_children(h, false).filter_map(move |id| {
            let edge = &self.session.store.nodes()[id.slot()];
            (edge.kind == Kind::TypeFeaturing && edge.source == Some(h)).then_some(edge.target)
        });
        self.other_featuring_targets(h).iter().copied().chain(owned)
    }

    #[doc(hidden)]
    pub fn first_chaining_feature(&self, h: Handle) -> Result<Option<Handle>> {
        for id in self.related_children(h, false) {
            let edge = &self.session.store.nodes()[id.slot()];
            if edge.kind == Kind::FeatureChaining {
                return edge.target.map(Some).ok_or(Error::Pending);
            }
        }
        Ok(None)
    }

    /// KerML declares variability explicitly. A Usage derives it from its
    /// owning type and specializations, including when marked constant.
    pub fn is_variable(&self, feature: Handle) -> Result<bool> {
        let node = self.session.store.narrow(feature, Kind::Feature)?;
        if !node.kind.is_a(Kind::Usage) {
            return Ok(feature.slot() < self.details.len() && self.flag(feature, Field::IsVariable));
        }
        let Some(owner) = self.owning_type(feature)? else {
            return Ok(false);
        };
        if !self.bound {
            return Err(Error::Pending);
        }
        Featuring::new(self)?
            .usage_variable(feature, owner)?
            .ok_or(Error::Pending)
    }

    /// The mayTimeVary property of a Usage, which isVariable redefines.
    pub fn may_time_vary(&self, usage: Handle) -> Result<bool> {
        self.session.store.narrow(usage, Kind::Usage)?;
        self.is_variable(usage)
    }

    #[doc(hidden)]
    pub fn excludes_variability(&self, feature: Handle) -> Result<bool> {
        let kind = self.kind(feature)?;
        Ok(
            (feature.slot() < self.details.len() && self.flag(feature, Field::IsPortion))
                || kind.is_a(Kind::BindingConnectorAsUsage)
                || kind.is_a(Kind::SuccessionAsUsage),
        )
    }

    /// Keep authored constancy even if variability is undecided. A variable
    /// Usage declared as an end is implicitly constant.
    pub fn is_constant(&self, feature: Handle) -> Result<bool> {
        let node = self.session.store.narrow(feature, Kind::Feature)?;
        if feature.slot() < self.details.len() && self.flag(feature, Field::IsConstant) {
            return Ok(true);
        }
        Ok(node.kind.is_a(Kind::Usage) && node.is_end && self.is_variable(feature)?)
    }

    /// A file states what a Usage derives as if a user had written it. Drop
    /// that from the records at `first` and later, so that later edits decide
    /// it as in a model read from text (SysML 8.3.6.4, deriveUsageMayTimeVary,
    /// and 8.2.2.6.2, note 1, on ends). A constant end that does not vary, or
    /// not certainly, can only be authored and stays.
    pub(super) fn drop_derived_flags(&mut self, first: usize) -> Result<()> {
        let mut derived = Vec::new();
        for h in self.explicit_elements().skip(first) {
            if !self.kind(h)?.is_a(Kind::Usage) {
                continue;
            }
            if self.flag(h, Field::IsVariable) {
                derived.push((h, Field::IsVariable));
            }
            let constant = self.is_end(h)? && self.flag(h, Field::IsConstant);
            if constant && matches!(self.is_variable(h), Ok(true)) {
                derived.push((h, Field::IsConstant));
            }
        }
        for (h, field) in derived {
            self.details[h.slot()]
                .values_mut()
                .retain(|a| a.field != field);
        }
        Ok(())
    }

    // Cross features already have their own edges. Their multiplicities
    // need those targets; the edges themselves are not repeated here.
    pub(super) fn direct_featurings(
        &self,
        crosses: &[(Handle, Handle)],
        products: &mut [Product],
    ) -> Result<Vec<(Handle, Handle)>> {
        if !self.bound {
            return Err(Error::Pending);
        }
        let mut contexts = Featuring::planning(self)?;
        contexts.crosses = Lists::grouped(self.session.store.nodes().len(), crosses.to_vec());
        let planned: HashMap<_, _> = products
            .iter()
            .enumerate()
            .map(|(i, p)| (p.cross, i))
            .collect();
        let mut pairs = Vec::new();
        if let Some((rows, _)) = self.library_rows() {
            pairs.extend_from_slice(&rows.featurings);
            for (product, dependents) in products.iter_mut().zip(&rows.dependents) {
                product.dependents.clone_from(dependents);
            }
        }
        let mut targets = Vec::new();
        let mut written = Vec::new();
        for (slot, node) in self.open_nodes() {
            if !node.kind.is_a(Kind::Feature) {
                continue;
            }
            let source = self.session.store.at(slot)?;
            targets.clear();
            let mut product = None;
            match contexts.context(source)? {
                Some(Context::Direct(t)) => targets.push(t),
                Some(Context::From(f)) => {
                    contexts.collect(f, &mut targets)?;
                    if !planned.is_empty() {
                        product = planned.get(&contexts.origin(f)?);
                    }
                }
                None | Some(Context::Snapshot) => continue,
            }
            if targets.is_empty() && product.is_none() {
                continue;
            }
            written.clear();
            if contexts.explicit(source, &mut written) {
                for &target in &targets {
                    if !written.contains(&target) {
                        pairs.push((source, target));
                    }
                }
                if let Some(&i) = product {
                    products[i].dependents.push(source);
                }
            }
        }
        Ok(pairs)
    }
}

impl<'a> Featuring<'a> {
    pub fn new(batch: &'a Batch) -> Result<Self> {
        // The names can still change during binding.
        let library = if batch.bound {
            *batch.variability.get_or_init(|| Library::of(batch))
        } else {
            Library::of(batch)
        };
        Ok(Self {
            batch,
            library: library?,
            occurrence_checks: Vec::new(),
            usage_checks: Vec::new(),
            crosses: Lists::default(),
            redefinitions: Lists::default(),
            commons: Mutex::default(),
        })
    }

    // Members of the same type share the occurrence check. A feature's
    // values, bounds and bindings can all repeat its variability check.
    // These answers belong to a single immutable planning pass.
    fn planning(batch: &'a Batch) -> Result<Self> {
        let mut featuring = Self::new(batch)?;
        let len = batch.session.store.nodes().len();
        featuring.occurrence_checks = (0..len).map(|_| AtomicU8::new(0)).collect();
        featuring.usage_checks = (0..len).map(|_| AtomicU8::new(0)).collect();
        Ok(featuring)
    }

    pub(super) fn projected(batch: &'a Batch, rows: &[Inferred]) -> Result<Self> {
        let mut featuring = Self::planning(batch)?;
        featuring.redefinitions = Inferred::targets(batch, rows, Kind::Redefinition);
        Ok(featuring)
    }

    // Feature::isFeaturingType needs the snapshot's own domain, which
    // may still be implicit. Use the projected types before installation.
    fn supplied_snapshot(&self, variable: Handle) -> Result<bool> {
        let Some(snapshots) = self.library.snapshots else {
            return Ok(false);
        };
        let b = self.batch;
        let mut chained = Vec::new();
        match b.first_chaining_feature(variable) {
            Ok(Some(first)) => {
                self.collect(first, &mut chained)?;
            }
            Ok(None) | Err(Error::Pending) => {}
            Err(error) => return Err(error),
        }
        for candidate in b.featuring_targets(variable).flatten().chain(chained) {
            if !b.kind(candidate)?.is_a(Kind::Feature) {
                continue;
            }
            let redefines = b
                .redefinition_targets(candidate)
                .any(|t| t == Some(snapshots))
                || self
                    .redefinitions
                    .get(candidate)
                    .is_some_and(|targets| targets.contains(&snapshots));
            if redefines {
                let owner = b.owning_type(variable)?.ok_or(Error::Missing)?;
                let mut domains = Vec::new();
                self.collect(candidate, &mut domains)?;
                if domains.contains(&owner) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn origin(&self, mut feature: Handle) -> Result<Handle> {
        let mut visited = HandleSet::default();
        while visited.insert(feature) {
            match self.context(feature)? {
                Some(Context::From(h)) => feature = h,
                _ => break,
            }
        }
        Ok(feature)
    }

    // A multiplicity, its bounds and other nested features can draw their
    // context from another feature. Keep that origin for chain traversal.
    pub(super) fn domain_origin(&self, mut feature: Handle) -> Result<(Handle, Option<Handle>)> {
        for _ in 0..self.batch.details.len() {
            match self.context(feature)? {
                Some(Context::From(h)) => feature = h,
                Some(Context::Snapshot) => {
                    let generate = !self.supplied_snapshot(feature)?;
                    return Ok((feature, generate.then_some(feature)));
                }
                // A feature member requires a domain. Undecided variability
                // or an unavailable snapshot cannot establish a global one.
                None if self.batch.owning_type(feature)?.is_some() => return Err(Error::Pending),
                _ => return Ok((feature, None)),
            }
        }
        Err(Error::Cycle)
    }

    // None leaves an unresolved general undecided. Cycles cannot add any
    // new types once a receiver has been visited.
    fn specializes(
        &self,
        receiver: Handle,
        anchors: &[Anchor],
        deferred: Option<&Deferred>,
    ) -> Result<Option<bool>> {
        let session = &self.batch.session;
        let mut visited = HandleSet::default();
        let mut stack = vec![receiver];
        let mut pending = anchors.contains(&Anchor::Ambiguous);
        while let Some(h) = stack.pop() {
            if anchors.contains(&Anchor::Found(h)) {
                return Ok(Some(true));
            }
            if !visited.insert(h) {
                continue;
            }
            let node = session.store.get(h)?;
            let mut last_link = None;
            let index = session.names_in(h);
            let links = index.as_deref().map(|index| index.links());
            for &id in links.unwrap_or(&node.children) {
                let edge = session.store.get(id)?;
                if edge.owned_as_related || edge.source.is_some_and(|s| s != h) {
                    continue;
                }
                if (edge.kind.is_a(Kind::Specialization) && edge.source == Some(h))
                    || edge.kind.is_a(Kind::Conjugation)
                {
                    pending |= edge.target.is_none();
                    stack.extend(edge.target);
                } else if edge.kind == Kind::FeatureChaining {
                    last_link = Some(edge.target);
                }
            }
            // Feature::supertypes adds the final chaining feature, even
            // when a preceding link has a different type.
            if let Some(target) = last_link {
                pending |= target.is_none();
                stack.extend(target);
            }
            // Completion withholds inferred relationships on a deferred
            // type. Its explicit paths can still prove specialization.
            if deferred.is_some_and(|types| types.contains(h)) {
                continue;
            }
            pending |= self.batch.undecided_type(h);
            if let Some(extra) = session.library_generals.get(h) {
                stack.extend(extra);
            }
            if let Some(extra) = self.redefinitions.get(h) {
                stack.extend(extra);
            }
            if let Some(extra) = session.role_redefinitions.get(&h) {
                stack.extend(extra);
            }
        }
        Ok((!pending).then_some(false))
    }

    fn unfiltered(
        &self,
        receiver: Handle,
        anchors: &[Anchor],
        checks: &[AtomicU8],
    ) -> Result<Option<bool>> {
        let Some(check) = checks.get(receiver.slot()) else {
            return self.specializes(receiver, anchors, None);
        };
        // The byte is the entire answer. Concurrent misses can repeat the
        // same immutable query without waiting for another traversal.
        match check.load(Ordering::Relaxed) {
            1 => return Ok(Some(false)),
            2 => return Ok(Some(true)),
            _ => {}
        }
        let value = self.specializes(receiver, anchors, None)?;
        if let Some(answer) = value {
            check.store(1 + u8::from(answer), Ordering::Relaxed);
        }
        Ok(value)
    }

    pub fn occurrence_owner(&self, owner: Handle) -> Result<Option<bool>> {
        if self.library.occurrence == Anchor::Missing {
            return Ok(None);
        }
        let occurrence =
            self.unfiltered(owner, &[self.library.occurrence], &self.occurrence_checks)?;
        // A deferred owner can still have an explicit path. Its missing
        // implied edges cannot establish a negative answer, unless it is
        // detached and completion gives it none.
        if occurrence == Some(false)
            && self.batch.withheld_generals(owner)
            && self.batch.containing_document(owner)?.is_some()
        {
            return Ok(None);
        }
        Ok(occurrence)
    }

    pub(super) fn retains_occurrence(&self, owner: Handle, deferred: &Deferred) -> Result<bool> {
        Ok(self.specializes(owner, &[self.library.occurrence], Some(deferred))? == Some(true))
    }

    fn usage_variable(&self, feature: Handle, owner: Handle) -> Result<Option<bool>> {
        let b = self.batch;
        if self.library.occurrence == Anchor::Missing || b.excludes_variability(feature)? {
            return Ok(Some(false));
        }
        let occurrence = self.occurrence_owner(owner)?;
        if occurrence == Some(false) {
            return Ok(Some(false));
        }
        let action = if b.flag(feature, Field::IsComposite) {
            self.library.action
        } else {
            Anchor::Missing
        };
        match self.unfiltered(
            feature,
            &[self.library.self_link, self.library.happens_link, action],
            &self.usage_checks,
        )? {
            Some(true) => Ok(Some(false)),
            Some(false) => Ok(occurrence),
            None => Ok(None),
        }
    }

    fn member(&self, feature: Handle, owner: Handle) -> Result<Option<Context>> {
        let b = self.batch;
        if b.kind(feature)?.is_a(Kind::Usage) {
            match self.usage_variable(feature, owner)? {
                Some(true) => {}
                Some(false) => return Ok(Some(Context::Direct(owner))),
                None => return Ok(None),
            }
        } else if !b.flag(feature, Field::IsVariable) {
            return Ok(Some(Context::Direct(owner)));
        }
        Ok(self.library.snapshots.map(|snapshots| {
            if Anchor::Found(owner) == self.library.occurrence {
                Context::Direct(snapshots)
            } else {
                Context::Snapshot
            }
        }))
    }

    // A connector can relate other connectors, whose defaults come first. The
    // default of one that is related to itself in this way is left open.
    fn common(&self, connector: Handle) -> Result<Common> {
        let mut waiting = vec![connector];
        let mut entered = HandleSet::default();
        while let Some(&h) = waiting.last() {
            if self.commons.lock().unwrap().contains_key(&h) {
                waiting.pop();
                continue;
            }
            entered.insert(h);
            let found = match self.connector_domain(h) {
                Ok(Common::After(other)) if !entered.contains(&other) => {
                    waiting.push(other);
                    continue;
                }
                Ok(Common::After(_)) | Err(Error::Pending) => Common::Open,
                found => found?,
            };
            self.commons.lock().unwrap().insert(h, found);
        }
        Ok(self.commons.lock().unwrap()[&connector])
    }

    /// Whether the feature is a connector whose default is not known.
    pub(super) fn open_default(&self, feature: Handle) -> Result<bool> {
        Ok(self.takes_default(feature)? && matches!(self.common(feature)?, Common::Open))
    }

    // KerML 8.4.4.1, note 2 to table 11: a connector without an owning type.
    // A member through an ordinary owning membership has none either. The
    // variant of a variation usage takes the domain of that usage instead.
    fn takes_default(&self, feature: Handle) -> Result<bool> {
        let b = self.batch;
        if !b.kind(feature)?.is_a(Kind::Connector) || b.owning_type(feature)?.is_some() {
            return Ok(false);
        }
        let Some(m) = b.owning_relationship(feature) else {
            return Ok(false);
        };
        Ok(b.kind(m)?.is_a(Kind::OwningMembership) && self.variation_of(feature)?.is_none())
    }

    // The variation usage that owns this variant.
    fn variation_of(&self, feature: Handle) -> Result<Option<Handle>> {
        let b = self.batch;
        if !b.kind(feature)?.is_a(Kind::Usage) {
            return Ok(None);
        }
        let owner = b.owner_through(feature, Kind::VariantMembership, Kind::Usage);
        Ok(owner.filter(|&h| b.flag(h, Field::IsVariation)))
    }

    // The feature that a connector end refers to. None if it refers to none.
    fn related(&self, end: Handle, transition: Option<Handle>) -> Result<Option<Handle>> {
        let b = self.batch;
        if let Some(id) = b.owned_relationships(end, Kind::ReferenceSubsetting).next() {
            let target = b.session.store.get(id)?.target;
            return target.map(Some).ok_or(Error::Pending);
        }
        if let Some(t) = transition {
            // A transition from something else than an action has no source.
            return Ok(b.checked_transition_source(t)?.map(|(source, _)| source));
        }
        match b.omitted_succession_reference(end)? {
            None if b.open_flow_end(end)? || b.open_omitted_end(end)? => Err(Error::Pending),
            found => Ok(found),
        }
    }

    // KerML 8.3.4.5.3 and 8.4.4.6.1. The innermost type in which all related
    // features are featured. One without a featuring type is featured in every
    // type. Variables can share the snapshots of the most specific owning type.
    // Project the first chain link's domain before installation.
    fn connector_domain(&self, connector: Handle) -> Result<Common> {
        let b = self.batch;
        if b.featuring_targets(connector).next().is_some() {
            return Ok(Common::Known(None));
        }
        for id in b.related_children(connector, false) {
            let edge = b.session.store.get(id)?;
            if matches!(edge.kind, Kind::FeatureChaining | Kind::Conjugation)
                || edge.kind.is_a(Kind::Specialization) && edge.target.is_none()
            {
                return Ok(Common::Open);
            }
        }
        let transition = if b.kind(connector)?.is_a(Kind::Succession) {
            b.owner_through(connector, Kind::OwningMembership, Kind::TransitionUsage)
        } else {
            None
        };
        let ends = if transition.is_some() {
            b.owned_ends(connector)?
        } else {
            match super::ends::EndFeatures::default().of(b, connector) {
                Err(Error::Cycle) => return Ok(Common::Open),
                ends => ends?,
            }
        };
        if transition.is_some() && ends.len() != 2 {
            return Ok(Common::Open);
        }
        let mut domains = Vec::new();
        let mut structured = false;
        // A value or bound of a variable has its snapshots, but is not
        // featured in its owning type.
        let mut borrowed = false;
        for (i, end) in ends.into_iter().enumerate() {
            let Some(mut f) = self.related(end, transition.filter(|_| i == 0))? else {
                continue;
            };
            let start = domains.len();
            let mut taken = false;
            let mut seen = HandleSet::default();
            loop {
                if !seen.insert(f) {
                    return Ok(Common::Open);
                }
                let context = match b.owning_type(f)? {
                    Some(t) => match self.member(f, t)? {
                        Some(Context::Snapshot) => {
                            // Do not copy a collection of additional authored domains
                            // as if it were the single default featuring type.
                            let mut written = b.featuring_targets(f);
                            if let Some(target) = written.next() {
                                let snapshot = target.ok_or(Error::Pending)?;
                                if written.next().is_some() || !self.supplied_snapshot(f)? {
                                    return Ok(Common::Open);
                                }
                                structured |= b
                                    .owned_relationships(snapshot, Kind::FeatureMembership)
                                    .next()
                                    .is_some();
                            }
                            borrowed |= taken;
                            domains.push((t, Some(f)));
                            Some(Context::Snapshot)
                        }
                        None => return Ok(Common::Open),
                        other => other,
                    },
                    None if self.takes_default(f)? => match self.commons.lock().unwrap().get(&f) {
                        Some(Common::Known(context)) => *context,
                        Some(_) => return Ok(Common::Open),
                        None => return Ok(Common::After(f)),
                    },
                    None => self.context(f)?,
                };
                if !matches!(context, Some(Context::Snapshot)) {
                    let direct = match context {
                        Some(Context::Direct(t)) => Some(t),
                        _ => None,
                    };
                    for t in b.featuring_targets(f).chain(direct.map(Some)) {
                        domains.push((t.ok_or(Error::Pending)?, None));
                    }
                    let crosses = self.crosses.get(f).into_iter().flatten();
                    domains.extend(crosses.map(|&t| (t, None)));
                }
                if let Some(Context::From(h)) = context {
                    taken = true;
                    f = h;
                    continue;
                }
                match b.first_chaining_feature(f)? {
                    Some(head) => f = head,
                    None => break,
                }
            }
            // The product that features a cross feature of several ends is not
            // built yet. A feature that was taken out of the model has no domain.
            if domains.len() == start
                && (b.containing_document(f)?.is_none()
                    || b.owner_through(f, Kind::OwningMembership, Kind::Feature)
                        .map_or(Ok(None), |end| b.owned_cross_feature(end))?
                        == Some(f))
            {
                return Ok(Common::Open);
            }
        }
        let snapshots = domains.iter().all(|(_, variable)| variable.is_some());
        if borrowed && !snapshots {
            return Ok(Common::Known(None));
        }
        let mut common = None;
        'candidate: for &(domain, variable) in &domains {
            for &(required, _) in &domains {
                if domain != required && !b.specializes(domain, required)? {
                    continue 'candidate;
                }
            }
            if let Some(f) = variable.filter(|_| snapshots) {
                // Shared redefinition proves compatibility only for leaves.
                // A structured snapshot needs actual specialization.
                if structured {
                    common.get_or_insert(domain);
                    let candidate = b.featuring_targets(f).next().flatten();
                    for &(_, other) in &domains {
                        let required = other.and_then(|h| b.featuring_targets(h).next().flatten());
                        if !matches!((candidate, required), (Some(a), Some(z)) if b.specializes(a, z)?)
                        {
                            continue 'candidate;
                        }
                    }
                }
                return Ok(Common::Known(Some(Context::From(f))));
            }
            return Ok(Common::Known(Some(Context::Direct(domain))));
        }
        Ok(Common::Known(common.map(Context::Direct)))
    }

    fn context(&self, feature: Handle) -> Result<Option<Context>> {
        let b = self.batch;
        let Some(m) = b.owning_relationship(feature) else {
            return Ok(None);
        };
        let membership = b.kind(m)?;
        if !membership.is_a(Kind::OwningMembership) {
            return Ok(None);
        }
        let Some(owner) = b.owning_related_element(m) else {
            return Ok(None);
        };
        let parent = b.kind(owner)?;
        if membership.is_a(Kind::FeatureMembership) && parent.is_a(Kind::Type) {
            return self.member(feature, owner);
        }
        if self.takes_default(feature)? {
            return Ok(match self.common(feature)? {
                Common::Known(context) => context,
                _ => None,
            });
        }
        let kind = b.kind(feature)?;
        if !parent.is_a(Kind::Feature) {
            return Ok(None);
        }
        if kind.is_a(Kind::Expression) && parent == Kind::MultiplicityRange {
            // A cross multiplicity is evaluated in the context of its end.
            if let Some(cross) = b.owner_through(owner, Kind::OwningMembership, Kind::Feature) {
                if let Some(end) = b.owner_through(cross, Kind::OwningMembership, Kind::Feature) {
                    if b.session.store.get(end)?.is_end
                        && b.owned_cross_feature(end)? == Some(cross)
                    {
                        return Ok(Some(Context::From(end)));
                    }
                }
            }
            return Ok(Some(Context::From(owner)));
        }
        let same = kind.is_a(Kind::Multiplicity)
            || (kind.is_a(Kind::Expression) && membership == Kind::FeatureValue)
            || self.variation_of(feature)?.is_some();
        Ok(same.then_some(Context::From(owner)))
    }

    fn explicit(&self, h: Handle, result: &mut Vec<Handle>) -> bool {
        for target in self.batch.featuring_targets(h) {
            let Some(t) = target else { return false };
            if !result.contains(&t) {
                result.push(t);
            }
        }
        true
    }

    // Featuring types combine explicit and implicit targets with the
    // contexts of the first chaining feature. A chain can refer back to a
    // feature already visited, so keep the walk iterative.
    // The return value says whether the set is complete. An unresolved
    // chain cannot establish that the domain of a feature is empty.
    pub fn collect(&self, root: Handle, result: &mut Vec<Handle>) -> Result<bool> {
        let mut complete = true;
        let mut todo = vec![root];
        let mut visited = HandleSet::default();
        while let Some(h) = todo.pop() {
            if !visited.insert(h) {
                continue;
            }
            if !self.explicit(h, result) {
                result.clear();
                return Ok(false);
            }
            match self.batch.first_chaining_feature(h) {
                Ok(first) => todo.extend(first),
                Err(Error::Pending) => complete = false,
                Err(error) => return Err(error),
            }
            if let Some(crosses) = self.crosses.get(h) {
                for &t in crosses {
                    if !result.contains(&t) {
                        result.push(t);
                    }
                }
            }
            match self.context(h)? {
                Some(Context::Direct(t)) if !result.contains(&t) => result.push(t),
                Some(Context::From(target)) => todo.push(target),
                Some(Context::Snapshot) => complete = false,
                None if self.batch.owning_type(h)?.is_some() => complete = false,
                _ => {}
            }
        }
        Ok(complete)
    }
}
