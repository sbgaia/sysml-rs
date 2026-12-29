//! Facts for owned cross features. The chains and Cartesian products that
//! completion generates for them have no identities in the source graph.
mod control;
use super::{ends::EndFeatures, Batch};
use crate::{Error, Handle, Kind, Result};
pub(super) use control::ControlCrosses;

use std::collections::{hash_map::Entry, HashMap, HashSet};

#[derive(Default)]
pub(super) struct CrossFacts {
    pub crossings: Vec<Crossing>,
    pub products: Vec<Product>,
    pub typings: Vec<(Handle, Handle)>,
    pub featurings: Vec<(Handle, Handle)>,
    pub subsettings: Vec<(Handle, Handle)>,
    pub control: ControlCrosses,
    // Ends whose crossing waits for a missing type.
    pub undecided: Vec<Handle>,
    // Cross features whose domain waits for a missing name.
    pub undomained: Vec<Handle>,
}

/// An omitted cross subsetting. Its chain leads to the owned cross feature.
pub(super) struct Crossing {
    pub end: Handle,
    // The opposite end. Among more than two ends the chain owns its first
    // feature, typed by the featuring type of the cross feature.
    pub first: Option<Handle>,
    pub cross: Handle,
}

/// The Cartesian product that features the cross feature of an end among
/// more than two (KerML 8.4.4.5.1).
#[derive(Clone)]
pub(super) struct Product {
    pub cross: Handle,
    pub factors: Vec<Handle>,
    // What a feature with the type of each factor specializes by default.
    pub defaults: Vec<Option<Handle>>,
    // Cross features of redefined ends with corresponding products.
    pub generals: Vec<Handle>,
    // Features that take their context from the cross feature.
    pub dependents: Vec<Handle>,
}

enum Domain {
    // The other ends or their types are undecided.
    Unknown,
    Binary(Handle, Vec<Handle>),
    // No factors remain to be generated for an authored context.
    Product(Vec<Handle>),
}

struct Candidate {
    end: Handle,
    domain: Domain,
    // The domain is unknown because a type is missing.
    pending: bool,
    authored: bool,
    // The range that a control node requires and the source omits.
    ranges: Vec<Handle>,
    types: Vec<Handle>,
    // The cross features of redefined ends, then any library default.
    subsets: Vec<Handle>,
    redefined: usize,
    // Redefined ends without a cross feature in the source graph.
    uncrossed: Vec<Handle>,
}

impl Batch {
    /// Whether a feature is the first eligible member of an association end.
    pub fn is_owned_cross_feature(&self, feature: Handle) -> Result<bool> {
        self.session.store.narrow(feature, Kind::Feature)?;
        let Some(end) = self.structural_owner(feature) else {
            return Ok(false);
        };
        Ok(self.kind(end)?.is_a(Kind::Feature) && self.owned_cross_feature(end)? == Some(feature))
    }

    /// The cross feature owned by an end with an owning type, if any.
    pub fn owned_cross_feature(&self, end: Handle) -> Result<Option<Handle>> {
        let node = self.session.store.narrow(end, Kind::Feature)?;
        if !node.is_end || self.owning_type(end)?.is_none() {
            return Ok(None);
        }
        for id in self.owned_relationships(end, Kind::OwningMembership) {
            let item = self.session.store.get(id)?;
            if item.kind.is_a(Kind::FeatureMembership) || item.kind.is_a(Kind::FeatureValue) {
                continue;
            }
            if let Some(t) = item.target {
                let k = self.kind(t)?;
                if k.is_a(Kind::Feature)
                    && !k.is_a(Kind::Multiplicity)
                    && !k.is_a(Kind::MetadataFeature)
                    && !k.is_a(Kind::BindingConnector)
                {
                    return Ok(Some(t));
                }
            }
        }
        Ok(None)
    }

    /// Whether completion can give this end a crossing that is not written: to
    /// its own cross feature, or for a succession of a control node.
    pub(super) fn omits_crossing(&self, end: Handle) -> Result<bool> {
        if self.owned_cross_feature(end)?.is_some() {
            return Ok(true);
        }
        let Some(owner) = self.owning_type(end)? else {
            return Ok(false);
        };
        if !self.session.store.get(end)?.is_end || !self.kind(owner)?.is_a(Kind::Succession) {
            return Ok(false);
        }
        let references = self.local_succession_references(owner)?;
        let related = self.structural_ends(owner, false, &references)?;
        let nodes = self.session.store.nodes();
        let mut related = related.into_iter().flatten();
        Ok(related.any(|h| nodes[h.slot()].kind.is_a(Kind::ControlNode)))
    }

    // The second position in the chain, including unresolved positions.
    pub(super) fn cross_chain_target(&self, edge: Handle) -> Result<Option<Handle>> {
        let nodes = self.session.store.nodes();
        let chain = nodes[edge.slot()].target.ok_or(Error::Pending)?;
        self.owned_relationships(chain, Kind::FeatureChaining)
            .nth(1)
            .map(|link| nodes[link.slot()].target.ok_or(Error::Pending))
            .transpose()
    }

    /// The feature that represents the context of a cross feature, once
    /// it is authored, restored or installed.
    pub(super) fn cross_product(&self, cross: Handle) -> Option<Handle> {
        self.featuring_targets(cross).flatten().find(|t| {
            self.session.store.nodes()[t.slot()]
                .kind
                .is_a(Kind::Feature)
        })
    }

    // Factors of a product already in the graph. Empty if there is none.
    fn written_product(&self, cross: Handle) -> Result<Vec<Handle>> {
        let mut factors = Vec::new();
        let Some(product) = self.cross_product(cross) else {
            return Ok(factors);
        };
        let featuring = super::featuring::Featuring::new(self)?;
        let mut next = Some(product);
        while let Some(feature) = next.take() {
            let mut contexts = Vec::new();
            if !featuring.collect(feature, &mut contexts)? {
                return Ok(Vec::new());
            }
            let [context] = contexts[..] else {
                return Ok(Vec::new());
            };
            // isCartesianProduct reads Feature::type, including separate
            // declarations and types inherited through subsetting.
            let types = match self.complete_types(feature) {
                Ok(types) => types,
                Err(Error::Pending) => return Ok(Vec::new()),
                Err(e) => return Err(e),
            };
            let [t] = types[..] else {
                return Ok(Vec::new());
            };
            factors.push(t);
            if self.structural_owner(context) == Some(feature) {
                next = Some(context);
            } else {
                factors.push(context);
            }
        }
        factors.reverse();
        Ok(factors)
    }

    // Completion also needs the candidate before its chain is installed.
    #[doc(hidden)]
    pub fn crossed_feature(&self, end: Handle) -> Result<Option<Handle>> {
        match self.owned_relationships(end, Kind::CrossSubsetting).next() {
            Some(edge) => self.cross_chain_target(edge),
            None => self.owned_cross_feature(end),
        }
    }

    fn cross_default(&self, types: &[Handle]) -> Result<Option<Handle>> {
        let mut structure = false;
        let mut class = false;
        let mut data = false;
        for &t in types {
            let kind = self.kind(t)?;
            structure |= kind.is_a(Kind::Structure);
            class |= kind.is_a(Kind::Class);
            data |= kind.is_a(Kind::DataType);
        }
        let path = if structure {
            ["Objects", "objects"]
        } else if class {
            ["Occurrences", "occurrences"]
        } else if data {
            ["Base", "dataValues"]
        } else {
            ["Base", "things"]
        };
        match self.standard_target(&path)? {
            Some(h) if self.kind(h)?.is_a(Kind::Feature) => Ok(Some(h)),
            _ => Ok(None),
        }
    }

    /// Ordered direct inputs to the type closure in the current graph.
    /// A conjugation replaces ordinary subsettings and chaining features.
    pub fn typing_features(&self, feature: Handle) -> Result<Vec<Handle>> {
        self.session.store.narrow(feature, Kind::Feature)?;
        self.require_bound()?;
        let mut next = Vec::new();
        let (last, original) = self.typing_inputs(feature, TypeRead::Complete, &mut next, None)?;
        if let Some(t) = original {
            next.clear();
            if self.kind(t)?.is_a(Kind::Feature) {
                next.push(t);
            }
        } else {
            next.extend(last);
            if next.len() > 1 {
                let mut seen = HashSet::new();
                next.retain(|&t| seen.insert(t));
            }
        }
        Ok(next)
    }

    // Collect ordinary subsettings and direct types in a single scan.
    // The last chaining feature and conjugation control the next step.
    fn typing_inputs(
        &self,
        h: Handle,
        mode: TypeRead,
        stack: &mut Vec<Handle>,
        mut types: Option<&mut Vec<Handle>>,
    ) -> Result<(Option<Handle>, Option<Handle>)> {
        let mut last = None;
        let mut conjugate = None;
        for &id in self
            .children(h)?
            .iter()
            .chain(self.session.separate_edges(h))
        {
            let edge = self.session.store.get(id)?;
            if edge.source.is_some_and(|s| s != h) {
                continue;
            }
            if matches!(mode, TypeRead::Current) && edge.target.is_none() {
                if edge.kind == Kind::FeatureChaining {
                    last = None;
                }
                continue;
            }
            if edge.kind.is_a(Kind::FeatureTyping) {
                if let Some(types) = types.as_mut() {
                    let t = edge.target.ok_or(Error::Pending)?;
                    if !types.contains(&t) {
                        types.push(t);
                    }
                }
            } else if edge.kind.is_a(Kind::Subsetting) && edge.kind != Kind::CrossSubsetting {
                stack.push(edge.target.ok_or(Error::Pending)?);
            } else if edge.kind == Kind::FeatureChaining {
                last = Some(edge.target.ok_or(Error::Pending)?);
            } else if edge.kind.is_a(Kind::Conjugation) {
                conjugate = Some(edge.target.ok_or(Error::Pending)?);
            }
        }
        // A conjugate reads only its original type. Completion gives nothing
        // to a detached feature, so what it states is all there is.
        if !matches!(mode, TypeRead::Current)
            && conjugate.is_none()
            && self.open_typing(h)
            && self.containing_document(h)?.is_some()
        {
            return Err(Error::Pending);
        }
        for t in self.known_generals(h) {
            if self.kind(t)?.is_a(Kind::Feature) {
                stack.push(t);
            } else if let Some(types) = types.as_mut() {
                if !types.contains(&t) {
                    types.push(t);
                }
            }
        }
        Ok((last, conjugate))
    }

    /// Read the known type declarations in the current graph. Missing
    /// references contribute no type. Computations that require complete
    /// evidence continue to use end_types and propagate Pending.
    #[doc(hidden)]
    pub fn current_types(&self, feature: Handle) -> Result<Vec<Handle>> {
        CrossGraph::new(self).typing_closure(feature, TypeRead::Current)
    }

    // Product queries can run after membership installation. Check
    // every input, including separate subsettings outside that scope.
    pub(super) fn product_types(&self, feature: Handle) -> Result<Vec<Handle>> {
        CrossGraph::new(self).typing_closure(feature, TypeRead::Product)
    }

    #[doc(hidden)]
    pub fn complete_types(&self, end: Handle) -> Result<Vec<Handle>> {
        CrossGraph::new(self).typing_closure(end, TypeRead::Complete)
    }

    pub(super) fn cross_facts(
        &self,
        typings: &[(Handle, Handle)],
        chain_roles: &[(Handle, Handle)],
        references: &HashMap<Handle, Handle>,
    ) -> Result<CrossFacts> {
        if !self.bound {
            return Err(Error::Pending);
        }
        let mut graph = CrossGraph::new(self);
        graph.references = Some(references);
        for &(s, t) in typings.iter().chain(chain_roles) {
            graph.added.entry(s).or_default().push(t);
        }
        let mut candidates = Vec::new();
        let mut omitted = HashMap::new();
        let mut order = Vec::new();
        let mut facts = CrossFacts::default();
        // Ends of one association read the same list. None is undecided.
        let mut effective = HashMap::new();
        let mut features = EndFeatures::default();
        for (i, n) in self.session.store.nodes().iter().enumerate() {
            if !n.is_end {
                continue;
            }
            let end = self.session.store.at(i)?;
            let Some(owner) = self.owning_type(end)? else {
                continue;
            };
            let feature = self.owned_cross_feature(end)?;
            let succession = self.kind(owner)?.is_a(Kind::Succession);
            if feature.is_none() && !succession {
                continue;
            }
            let ends = match effective.entry(owner) {
                Entry::Occupied(e) => e.into_mut(),
                Entry::Vacant(e) => e.insert(match features.of(self, owner) {
                    Ok(ends) => Some(ends),
                    Err(Error::Pending) => None,
                    Err(error) => return Err(error),
                }),
            };
            let Some(ends) = ends else { continue };
            let ranges = if succession {
                self.control_ranges(&mut facts.control, end, ends, references)?
            } else {
                Vec::new()
            };
            if feature.is_none() && ranges.is_empty() {
                continue;
            }
            let mut c = match graph.candidate(end, feature, ends) {
                Ok(c) => c,
                Err(Error::Pending) => {
                    // The types of the other ends decide the domain alone.
                    facts.undecided.push(end);
                    if let Some(feature) = feature {
                        match graph.domain(end, Some(feature), ends) {
                            Ok(Domain::Binary(_, types)) => {
                                facts.featurings.extend(types.iter().map(|&t| (feature, t)))
                            }
                            Ok(_) | Err(Error::Pending) => facts.undomained.push(feature),
                            Err(e) => return Err(e),
                        }
                    }
                    continue;
                }
                Err(e) => return Err(e),
            };
            if c.pending && !c.authored {
                facts.undecided.push(end);
            }
            if let Some(feature) = feature {
                candidates.push((feature, c));
            } else if !c.authored && matches!(c.domain, Domain::Binary(..)) {
                c.ranges = ranges;
                order.push(end);
                omitted.insert(end, c);
            }
        }
        // Give every candidate the same view of the inherited crosses.
        // An inherited end can be declared after the end that redefines it.
        for (feature, c) in &candidates {
            graph.added.insert(
                *feature,
                c.subsets.iter().chain(&c.types).copied().collect(),
            );
        }
        // A product only needs the plans of crosses that it redefines.
        let mut planned = HashMap::new();
        for (_, c) in &candidates {
            if matches!(c.domain, Domain::Product(_)) {
                for &general in &c.subsets[..c.redefined] {
                    planned.entry(general).or_insert_with(Vec::new);
                }
            }
        }
        if !planned.is_empty() {
            for (feature, c) in &candidates {
                if let Domain::Product(factors) = &c.domain {
                    if let Some(row) = planned.get_mut(feature) {
                        row.clone_from(factors);
                    }
                }
            }
        }
        for &end in &order {
            let c = &omitted[&end];
            let Domain::Binary(opposite, featuring) = &c.domain else {
                continue;
            };
            let (crosses, defaults) = c.subsets.split_at(c.redefined);
            let others = generated_generals(c, &omitted);
            // The generated feature has no handle. Its end cannot be one
            // of its generals, so excluding the end has no effect.
            let mut subsets = crosses.to_vec();
            subsets.extend(graph.uncovered(c, &others, defaults, end)?);
            facts.control.omitted.push(control::Omitted {
                end,
                opposite: *opposite,
                ranges: c.ranges.clone(),
                types: graph.uncovered(c, &others, &c.types, end)?,
                subsets,
                redefined: c.generated(&omitted).collect(),
                featuring: featuring.clone(),
            });
        }
        for (feature, c) in candidates {
            let (crosses, defaults) = c.subsets.split_at(c.redefined);
            facts
                .control
                .inherited
                .extend(c.generated(&omitted).map(|end| (feature, end)));
            let first = match &c.domain {
                Domain::Unknown => None,
                Domain::Binary(other, types) => {
                    facts.featurings.extend(types.iter().map(|&t| (feature, t)));
                    Some(Some(*other))
                }
                Domain::Product(factors) => {
                    if !factors.is_empty() {
                        let mut generals = Vec::new();
                        for &cross in crosses {
                            if graph.corresponds(factors, cross, &planned)? {
                                generals.push(cross);
                            }
                        }
                        facts.products.push(Product {
                            cross: feature,
                            factors: factors.clone(),
                            defaults: factors
                                .iter()
                                .map(|&t| self.cross_default(&[t]))
                                .collect::<Result<_>>()?,
                            generals,
                            dependents: Vec::new(),
                        });
                    }
                    Some(None)
                }
            };
            if let Some(first) = first.filter(|_| !c.authored) {
                facts.crossings.push(Crossing {
                    end: c.end,
                    first,
                    cross: feature,
                });
            }
            let mut owned = generated_generals(&c, &omitted);
            self.explicit_generals(feature, &mut owned)?;
            // The rule for redefined ends reads ownedSubsetting, so an
            // indirect path does not satisfy it. Types and defaults only
            // need to be specialized directly or indirectly.
            for &target in crosses {
                let present = self
                    .owned_relationships(feature, Kind::Subsetting)
                    .any(|h| self.session.store.nodes()[h.slot()].target == Some(target));
                if !present {
                    facts.subsettings.push((feature, target));
                }
            }
            for (targets, into) in [
                (c.types.as_slice(), &mut facts.typings),
                (defaults, &mut facts.subsettings),
            ] {
                let missing = graph.uncovered(&c, &owned, targets, feature)?;
                into.extend(missing.into_iter().map(|t| (feature, t)));
            }
        }
        Ok(facts)
    }
}

impl Candidate {
    // Redefined ends whose cross features are generated in this plan.
    fn generated<'a>(
        &'a self,
        omitted: &'a HashMap<Handle, Candidate>,
    ) -> impl Iterator<Item = Handle> + 'a {
        self.uncrossed
            .iter()
            .copied()
            .filter(|end| omitted.contains_key(end))
    }
}

// What a cross feature inherits through others that have no handle yet.
fn generated_generals(c: &Candidate, omitted: &HashMap<Handle, Candidate>) -> Vec<Handle> {
    let mut generals = Vec::new();
    let mut todo: Vec<_> = c.generated(omitted).collect();
    let mut seen = HashSet::new();
    while let Some(end) = todo.pop() {
        if end != c.end && seen.insert(end) {
            let general = &omitted[&end];
            generals.extend(general.subsets.iter().chain(&general.types));
            todo.extend(general.generated(omitted));
        }
    }
    generals
}

/// Temporary inferred generals used while computing these families. No
/// inferred edges are installed in the source store.
struct CrossGraph<'a> {
    batch: &'a Batch,
    added: HashMap<Handle, Vec<Handle>>,
    // References that a succession or flow leaves out. They supply types,
    // but a referenced end is not a redefined one.
    references: Option<&'a HashMap<Handle, Handle>>,
    // Each end needs its own types and supplies those of the other ends.
    // Valid only until the candidates join the added generals.
    end_types: HashMap<Handle, Result<Vec<Handle>>>,
}

#[derive(Clone, Copy)]
enum TypeRead {
    Current,
    Complete,
    Product,
}

impl<'a> CrossGraph<'a> {
    fn new(batch: &'a Batch) -> Self {
        Self {
            batch,
            added: HashMap::new(),
            references: None,
            end_types: HashMap::new(),
        }
    }

    fn reference(&self, h: Handle) -> Option<Handle> {
        self.references.and_then(|r| r.get(&h)).copied()
    }

    // The targets that no other general of a cross feature supplies.
    fn uncovered(
        &self,
        c: &Candidate,
        generals: &[Handle],
        targets: &[Handle],
        exclude: Handle,
    ) -> Result<Vec<Handle>> {
        let mut missing = Vec::new();
        for &t in targets {
            let others = generals
                .iter()
                .copied()
                .chain(c.subsets.iter().copied().filter(|&s| s != t));
            if !self.covered(others.collect(), t, exclude)? {
                missing.push(t);
            }
        }
        Ok(missing)
    }

    // Parameter redefinitions also live in the role table. Only positional
    // redefinitions between distinct ends contribute to this closure.
    fn end_roles(&self, h: Handle) -> impl Iterator<Item = Handle> + '_ {
        let session = &self.batch.session;
        session
            .role_redefinitions
            .get(&h)
            .into_iter()
            .flatten()
            .copied()
            .filter(move |&t| {
                h != t
                    && session.store.nodes()[h.slot()].is_end
                    && session.store.nodes()[t.slot()].is_end
            })
    }

    fn covered(&self, mut pending: Vec<Handle>, target: Handle, exclude: Handle) -> Result<bool> {
        if pending.is_empty() {
            return Ok(false);
        }
        let mut seen = HashSet::new();
        while let Some(h) = pending.pop() {
            if h == target {
                return Ok(true);
            }
            if h == exclude || seen.contains(&h) {
                continue;
            }
            let base = pending.len();
            // An intermediate conjugate is itself reachable, and its
            // only supertype is its original (KerML 8.3.3.1.10).
            if let Some(edge) = self.batch.owned_conjugator(h)? {
                pending.extend(self.batch.session.store.get(edge)?.target);
                seen.insert(h);
                continue;
            }
            self.batch.explicit_generals(h, &mut pending)?;
            pending.extend(self.end_roles(h));
            pending.extend(self.reference(h));
            if let Some(items) = self.added.get(&h) {
                pending.extend(items);
            }
            if let Some(items) = self.batch.session.library_generals.get(h) {
                pending.extend(items);
            }
            // Leaves cannot participate in a cycle.
            if pending.len() > base {
                seen.insert(h);
            }
        }
        Ok(false)
    }

    fn end_types(&mut self, end: Handle) -> Result<&[Handle]> {
        if !self.end_types.contains_key(&end) {
            let types = self.typing_closure(end, TypeRead::Complete);
            self.end_types.insert(end, types);
        }
        self.end_types[&end].as_deref().map_err(Clone::clone)
    }

    // Follow the typing features in source order. The last link supplies
    // the type of a chain. A conjugate gets its types from its original.
    fn typing_closure(&self, end: Handle, mode: TypeRead) -> Result<Vec<Handle>> {
        let b = self.batch;
        let mut stack = Vec::new();
        let mut next = Some(end);
        let mut seen = HashSet::new();
        let mut types = Vec::new();
        while let Some(h) = next.take().or_else(|| stack.pop()) {
            if seen.contains(&h) {
                continue;
            }
            if matches!(mode, TypeRead::Product)
                && !b.body_complete(h)
                && h.slot() < b.details.len()
                && (!b.installed(h) || b.completion_deferred(h))
            {
                return Err(Error::Pending);
            }
            let base = stack.len();
            let (last, conjugate) = b.typing_inputs(h, mode, &mut stack, Some(&mut types))?;
            stack.extend(self.end_roles(h));
            stack.extend(self.reference(h));
            if let Some(extra) = self.added.get(&h) {
                for &t in extra {
                    if b.kind(t)?.is_a(Kind::Feature) {
                        stack.push(t);
                    } else if !types.contains(&t) {
                        types.push(t);
                    }
                }
            }
            if let Some(original) = conjugate {
                stack.truncate(base);
                if b.kind(original)?.is_a(Kind::Feature) {
                    stack.push(original);
                }
            } else {
                if let Some(defaults) = b.session.library_generals.get(h) {
                    stack.extend(defaults);
                }
                stack.extend(last);
                stack[base..].reverse();
            }
            if stack.len() > base {
                seen.insert(h);
            }
        }
        // Feature::type compares each pair using Type::specializes. Delegate
        // a conjugate's comparison to its original, retaining the conjugate
        // itself in the answer. Preserve the first equivalent declaration.
        for i in (0..types.len()).rev() {
            let mut others = Vec::with_capacity(types.len() - 1);
            for &other in &types {
                if other == types[i] {
                    continue;
                }
                match b.specialization_source(other) {
                    Ok(original) => others.push(original),
                    Err(Error::Pending | Error::Cycle) => {
                        if !matches!(mode, TypeRead::Current) {
                            return Err(Error::Pending);
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
            if !others.is_empty() && self.covered(others, types[i], end)? {
                types.remove(i);
            }
        }
        Ok(types)
    }

    // Only the crossing and featuring depend on the other ends.
    fn domain(&mut self, end: Handle, feature: Option<Handle>, ends: &[Handle]) -> Result<Domain> {
        let b = self.batch;
        let others = ends.iter().copied().filter(|&h| h != end);
        // An uninstalled chain can add ends beside an inherited one.
        let mut chained = false;
        for &t in self.added.get(&end).into_iter().flatten() {
            chained |= b.is_end(t)?;
        }
        if chained {
            let owner = b.owning_type(end)?;
            for h in others.clone() {
                if b.owning_type(h)? != owner {
                    return Ok(Domain::Unknown);
                }
            }
        }
        let mut contexts = feature.into_iter().flat_map(|h| b.featuring_targets(h));
        let authored = match contexts.next() {
            Some(None) => return Ok(Domain::Unknown),
            Some(Some(_)) if contexts.any(|t| t.is_none()) => return Ok(Domain::Unknown),
            Some(Some(_)) => true,
            None => false,
        };
        let mut iter = others.clone();
        let Some(other) = iter.next() else {
            return Ok(Domain::Unknown);
        };
        if iter.next().is_none() {
            return Ok(Domain::Binary(
                other,
                if authored {
                    Vec::new()
                } else {
                    self.end_types(other)?.to_vec()
                },
            ));
        }
        if authored {
            return Ok(Domain::Product(Vec::new()));
        }
        let mut factors = Vec::with_capacity(ends.len() - 1);
        for h in others {
            let types = self.end_types(h)?;
            if types.is_empty() {
                return Ok(Domain::Unknown);
            }
            factors.extend_from_slice(types);
        }
        Ok(Domain::Product(factors))
    }

    // A product can specialize another only if their factors do so in
    // order. Otherwise it would have two types and represent no product.
    fn corresponds(
        &self,
        factors: &[Handle],
        cross: Handle,
        planned: &HashMap<Handle, Vec<Handle>>,
    ) -> Result<bool> {
        let written;
        let general = match planned.get(&cross).filter(|v| !v.is_empty()) {
            Some(general) => general,
            None => {
                written = self.batch.written_product(cross)?;
                &written
            }
        };
        if factors.len() != general.len() {
            return Ok(false);
        }
        for (&factor, &target) in factors.iter().zip(general) {
            if factor != target && !self.covered(vec![factor], target, cross)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn candidate(
        &mut self,
        end: Handle,
        feature: Option<Handle>,
        ends: &[Handle],
    ) -> Result<Candidate> {
        let b = self.batch;
        for &id in feature.map_or(Ok(&[][..]), |h| b.children(h))? {
            let r = b.session.store.get(id)?;
            if r.kind.is_a(Kind::Specialization) && r.target.is_none() {
                return Err(Error::Pending);
            }
        }
        // A missing opposite type withholds the crossing, but does not
        // change what this end types or directly redefines.
        let (domain, pending) = match self.domain(end, feature, ends) {
            Err(Error::Pending) => (Domain::Unknown, true),
            other => (other?, false),
        };
        let types = self.end_types(end)?.to_vec();
        let mut redefined = Vec::new();
        b.session.direct_redefinitions(end, |t| redefined.push(t))?;
        // Added targets are classifier typings or positional end roles
        // from inferred chains. Only the ends contribute cross features.
        if let Some(targets) = self.added.get(&end) {
            redefined.extend(targets);
        }
        let mut subsets = Vec::new();
        let mut uncrossed = Vec::new();
        for t in redefined {
            if t != end && b.session.store.get(t)?.is_end {
                match b.crossed_feature(t)? {
                    Some(cross) if Some(cross) != feature && !subsets.contains(&cross) => {
                        subsets.push(cross);
                    }
                    None if !uncrossed.contains(&t) => uncrossed.push(t),
                    _ => {}
                }
            }
        }
        let redefined = subsets.len();
        if let Some(default) = b.cross_default(&types)? {
            if !subsets.contains(&default) {
                subsets.push(default);
            }
        }
        let authored = b
            .owned_relationships(end, Kind::CrossSubsetting)
            .next()
            .is_some();
        Ok(Candidate {
            end,
            domain,
            pending,
            authored,
            ranges: Vec::new(),
            types,
            subsets,
            redefined,
            uncrossed,
        })
    }
}
