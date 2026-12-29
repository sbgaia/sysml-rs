//! Candidate relationships between elements already in the source graph.
//! Keep phase inputs distinct from generated records and explicit edges.
use super::{
    cross::{ControlCrosses, Crossing, Product},
    shared::{leading, LibraryRows},
    Batch,
};
use crate::handles::{HandleHasher, HandleSet};
use crate::lists::Lists;
use crate::{Error, Handle, Kind, Result};
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasherDefault;
use std::thread;

/// A proposed relationship by semantic endpoints. Its owner is normally
/// its source, except for a connector relating two features of another type.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Inferred {
    pub owner: Handle,
    pub kind: Kind,
    pub source: Handle,
    pub target: Handle,
}

#[derive(Clone, Copy)]
pub(super) struct TriggerReceiver {
    pub owner: Handle,
    pub call: Handle,
    pub receiver: Handle,
    pub role: Handle,
}

pub(super) struct Plan {
    pub triggers: Vec<TriggerReceiver>,
    pub deferred: Deferred,
    pub direct: Vec<Inferred>,
    pub crossings: Vec<Crossing>,
    pub products: Vec<Product>,
    pub control: ControlCrosses,
    pub chains: Vec<(Handle, [Handle; 2])>,
    /// The rows of a library, if later models can take them.
    pub library: Option<LibraryRows>,
}

type Pairs = Vec<(Handle, Handle)>;

/// What an open name can still change on a subject whose implied
/// relationships are withheld. KerML 8.3.2.1.2 allows all or none of them
/// in the graph, but the settled ones still answer queries.
#[derive(Clone, Copy, Default)]
struct Open {
    generals: Option<Undecided>,
    domain: bool,
    features: bool,
    parameters: bool,
}

/// The generals that a missing name can still add. Each case includes the
/// ones before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Undecided {
    /// A cross subsetting, which supplies no type.
    Crossing,
    /// The happens-before link of a control node, which a succession subsets.
    /// Such a link is no occurrence, so the domains of the ends are settled.
    Link,
    General,
    Redefinition,
}

#[derive(Default)]
pub(super) struct Deferred {
    subjects: HashMap<Handle, Open>,
    // Completed as far as known, while a missing name can still add a
    // general or show that a feature needs another featuring type.
    undecided_generals: HashMap<Handle, Undecided>,
    undecided_domains: HashSet<Handle>,
    undecided_bindings: HashSet<Handle>,
}

impl Deferred {
    /// Nothing implied on this subject is settled.
    pub(super) fn insert(&mut self, h: Handle) {
        let all = Open {
            generals: Some(Undecided::Redefinition),
            domain: true,
            features: true,
            parameters: true,
        };
        self.subjects.insert(h, all);
    }

    /// An implied typing, subsetting or redefinition is missing.
    pub(super) fn generals(&mut self, h: Handle) {
        self.general(h, Undecided::Redefinition);
    }

    pub(super) fn general(&mut self, h: Handle, case: Undecided) {
        let open = self.subjects.entry(h).or_default();
        open.generals = open.generals.max(Some(case));
    }

    /// An implied featuring type is missing.
    pub(super) fn domain(&mut self, h: Handle) {
        self.subjects.entry(h).or_default().domain = true;
    }

    /// Whether the feature needs another featuring type is not known.
    pub(super) fn undecided_domain(&mut self, h: Handle) {
        self.undecided_domains.insert(h);
    }

    /// The subject that this usage can share, or the referent that binds the
    /// result of this expression, is not known.
    pub(super) fn undecided_binding(&mut self, h: Handle) {
        self.undecided_bindings.insert(h);
    }

    pub(super) fn is_undecided_binding(&self, h: Handle) -> bool {
        self.undecided_bindings.contains(&h)
    }

    /// A missing name can still imply another general.
    pub(super) fn undecided_general(&mut self, h: Handle, case: Undecided) {
        let known = self.undecided_generals.entry(h).or_insert(case);
        *known = case.max(*known);
    }

    /// A binding connector among the owned features is missing.
    pub(super) fn feature(&mut self, h: Handle) {
        self.subjects.entry(h).or_default().features = true;
    }

    /// A generated parameter is missing.
    pub(super) fn parameter(&mut self, h: Handle) {
        let open = self.subjects.entry(h).or_default();
        (open.features, open.parameters) = (true, true);
    }

    /// Only a binding connector outside the owned features is missing.
    pub(super) fn binding(&mut self, h: Handle) {
        self.subjects.entry(h).or_default();
    }

    pub(super) fn contains(&self, h: Handle) -> bool {
        self.subjects.contains_key(&h)
    }

    pub(super) fn open_generals(&self, h: Handle) -> bool {
        self.is_undecided(h) || self.withheld_generals(h)
    }

    /// Settled generals of this subject are missing from the graph.
    pub(super) fn withheld_generals(&self, h: Handle) -> bool {
        self.withheld(h).is_some()
    }

    fn withheld(&self, h: Handle) -> Option<Undecided> {
        self.subjects.get(&h).and_then(|open| open.generals)
    }

    pub(super) fn withheld_redefinitions(&self, h: Handle) -> bool {
        self.withheld(h) == Some(Undecided::Redefinition)
    }

    pub(super) fn open_redefinitions(&self, h: Handle) -> bool {
        self.undecided_generals.get(&h) == Some(&Undecided::Redefinition)
            || self.withheld_redefinitions(h)
    }

    /// A general other than a cross subsetting is missing.
    pub(super) fn open_typing(&self, h: Handle) -> bool {
        self.undecided_generals
            .get(&h)
            .copied()
            .max(self.withheld(h))
            > Some(Undecided::Crossing)
    }

    pub(super) fn open_domain(&self, h: Handle) -> bool {
        self.undecided_domains.contains(&h) || self.subjects.get(&h).is_some_and(|open| open.domain)
    }

    pub(super) fn is_undecided(&self, h: Handle) -> bool {
        self.undecided_generals.contains_key(&h)
    }

    /// A missing name can still add a general of any type.
    pub(super) fn is_undecided_type(&self, h: Handle) -> bool {
        self.undecided_generals.get(&h) > Some(&Undecided::Link)
    }

    pub(super) fn has_undecided(&self) -> bool {
        !self.undecided_generals.is_empty() || !self.undecided_domains.is_empty()
    }

    pub(super) fn open_features(&self, h: Handle) -> bool {
        self.subjects.get(&h).is_some_and(|open| open.features)
    }

    /// Unlike a binding connector, a parameter has a direction.
    pub(super) fn open_parameters(&self, h: Handle) -> bool {
        self.subjects.get(&h).is_some_and(|open| open.parameters)
    }

    /// Whether this concerns an element before this slot.
    pub(super) fn reaches(&self, slot: usize) -> bool {
        let open = self.subjects.keys().chain(self.undecided_generals.keys());
        let open = open.chain(&self.undecided_domains);
        open.chain(&self.undecided_bindings)
            .any(|h| h.slot() < slot)
    }

    pub(super) fn subjects(&self) -> impl Iterator<Item = Handle> + '_ {
        self.subjects.keys().copied()
    }

    pub(super) fn len(&self) -> usize {
        self.subjects.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.subjects.is_empty()
    }
}

impl Plan {
    // A withheld product also withholds every relationship that names it.
    pub(super) fn defer_products(&self, deferred: &mut Deferred) {
        let planned: HashSet<_> = self.products.iter().map(|p| p.cross).collect();
        let missing =
            |h: &Handle, deferred: &Deferred| planned.contains(h) && deferred.contains(*h);
        loop {
            let before = deferred.len();
            for p in &self.products {
                if p.generals.iter().any(|h| missing(h, deferred)) {
                    deferred.domain(p.cross);
                }
                if deferred.contains(p.cross) {
                    for &h in &p.dependents {
                        deferred.domain(h);
                    }
                }
            }
            if deferred.len() == before {
                break;
            }
        }
        for c in &self.crossings {
            if c.first.is_none() && missing(&c.cross, deferred) {
                deferred.general(c.end, Undecided::Crossing);
            }
        }
    }
}

impl Inferred {
    pub(super) fn direct(kind: Kind, source: Handle, target: Handle) -> Self {
        Self {
            owner: source,
            kind,
            source,
            target,
        }
    }

    /// The targets of the relationships of this kind, by the slot of the source.
    pub(super) fn targets(batch: &Batch, rows: &[Self], kind: Kind) -> Lists {
        let pairs = rows.iter().filter(|row| row.kind.is_a(kind));
        let pairs = pairs.map(|row| (row.source, row.target)).collect();
        Lists::grouped(batch.session.store.nodes().len(), pairs)
    }

    fn from_pairs(kind: Kind, pairs: Pairs) -> impl Iterator<Item = Self> {
        pairs
            .into_iter()
            .map(move |(h, t)| Self::direct(kind, h, t))
    }
}

impl Batch {
    #[doc(hidden)]
    pub fn specializes(&self, from: Handle, target: Handle) -> Result<bool> {
        self.specializes_apart(from, target, &mut HandleSet::default())
    }

    /// The same for one of many elements with the same target. Those in
    /// `apart` do not lead to it, and all that this search finds are added.
    /// After an error it also holds elements that were not followed to the
    /// end, so the caller must not use it again.
    pub(super) fn specializes_apart(
        &self,
        from: Handle,
        target: Handle,
        apart: &mut HandleSet,
    ) -> Result<bool> {
        let mut seen = Vec::new();
        let mut todo = vec![from];
        while let Some(h) = todo.pop() {
            if h == target {
                for h in seen {
                    apart.remove(&h);
                }
                return Ok(true);
            }
            if apart.insert(h) {
                seen.push(h);
                todo.extend(self.session.inheritance_generals(h)?);
            }
        }
        Ok(false)
    }

    // Several rules can propose the same redefinition. Retain the first,
    // respecting explicit choices and preserving declaration order.
    fn redefinitions(&self, pairs: Pairs, rows: &mut Vec<Inferred>) -> Result<()> {
        let mut chosen = HashSet::<_, BuildHasherDefault<HandleHasher>>::default();
        'next: for (source, target) in pairs {
            if source == target || !chosen.insert((source, target)) {
                continue;
            }
            for id in self.related_children(source, false) {
                let edge = self.session.store.get(id)?;
                if edge.kind.is_a(Kind::Redefinition)
                    && edge.source == Some(source)
                    && edge.target == Some(target)
                {
                    continue 'next;
                }
            }
            rows.push(Inferred::direct(Kind::Redefinition, source, target));
        }
        Ok(())
    }

    /// Project the currently known direct relationships without changing
    /// the batch. Pending rules and relationships through generated elements
    /// are omitted. Absence here is not a negative semantic decision.
    pub fn inferred(&self) -> Result<Vec<Inferred>> {
        Ok(self.plan(0, self.threads)?.direct)
    }

    /// Also keeps the rows of the elements before this slot, if any. The
    /// limit has the meaning of [Self::set_threads].
    pub(super) fn plan(&self, library: usize, limit: usize) -> Result<Plan> {
        if self.generated_flags.is_some() {
            return Err(Error::Unsupported);
        }
        if !self.bound {
            return Err(Error::Pending);
        }
        let typings = self.implied_typings()?;
        let shorthand = self.succession_references()?;
        let references = shorthand.iter().copied().collect();
        let chains = self.chained_subsettings(&references)?;
        let mut chain_roles = Vec::new();
        // A control succession also specializes each inferred link chain.
        // Its terminal feature provides the chain's positional ends.
        for &(owner, [_, tail]) in &chains {
            if self.kind(owner)?.is_a(Kind::Succession) {
                chain_roles.extend(self.implied_end_redefinitions(owner, [tail])?);
            }
        }
        let mut crosses = self.cross_facts(&typings, &chain_roles, &references)?;

        // Featuring and default selection read the same bound graph. Only
        // featuring updates the products. Reserve one worker for it on large
        // passes and keep the serial error order when joining the results.
        let mut domains = || self.direct_featurings(&crosses.featurings, &mut crosses.products);
        let rules = |threads| {
            let invoked = typings.iter().copied().collect();
            let mut undecided = Vec::new();
            let defaults = self.default_candidates(&invoked, &mut undecided, threads)?;
            Ok::<_, Error>((invoked, defaults, undecided))
        };
        let threads = if self.details.len() - self.settled >= 16_384 {
            crate::sources::available(limit)
        } else {
            1
        };
        let parallel = if threads > 1 {
            thread::scope(|scope| {
                let worker = thread::Builder::new()
                    .spawn_scoped(scope, &mut domains)
                    .ok()?;
                let defaults = rules(threads - 1);
                Some((worker.join().unwrap(), defaults))
            })
        } else {
            None
        };
        let (mut featuring, (invoked, mut defaults, undecided)) = match parallel {
            Some((features, candidates)) => (features?, candidates?),
            None => (domains()?, rules(threads)?),
        };

        let products = leading(&crosses.products, library, |p| p.cross);
        let mut kept = LibraryRows {
            featurings: leading(&featuring, library, |&(h, _)| h),
            dependents: products.into_iter().map(|p| p.dependents).collect(),
            ..LibraryRows::default()
        };
        for feature in [&crosses.typings, &crosses.subsettings, &crosses.featurings]
            .into_iter()
            .flatten()
            .map(|&(feature, _)| feature)
            .chain(crosses.products.iter().map(|p| p.cross))
        {
            if feature.slot() < defaults.len() {
                defaults.clear(feature.slot());
            }
        }
        featuring.extend(crosses.featurings);
        let mut rows: Vec<_> = Inferred::from_pairs(Kind::TypeFeaturing, featuring).collect();
        rows.extend(Inferred::from_pairs(Kind::FeatureTyping, crosses.typings));
        rows.extend(Inferred::from_pairs(Kind::Subsetting, crosses.subsettings));
        rows.extend(Inferred::from_pairs(Kind::ReferenceSubsetting, shorthand));
        rows.extend(Inferred::from_pairs(Kind::FeatureTyping, typings));

        let mut deferred = Deferred::default();
        for end in crosses.undecided {
            deferred.undecided_general(end, Undecided::Crossing);
        }
        for cross in crosses.undomained {
            deferred.undecided_domain(cross);
        }
        let mut plan = Plan {
            direct: rows,
            crossings: crosses.crossings,
            products: crosses.products,
            control: crosses.control,
            chains,
            triggers: Vec::new(),
            deferred: Deferred::default(),
            library: None,
        };
        let start = plan.direct.len();
        let mut pairs = self.role_pairs(invoked, Some(&mut plan), &mut deferred)?;
        kept.direct = leading(&plan.direct[start..], library, |row| row.owner);
        kept.triggers = leading(&plan.triggers, library, |t| t.owner);
        kept.roles = leading(&pairs, library, |&(h, _)| h);
        pairs.extend(chain_roles);
        self.redefinitions(pairs, &mut plan.direct)?;
        let start = plan.direct.len();
        self.project_defaults(
            defaults,
            &plan.crossings,
            &plan.control,
            &plan.chains,
            &mut plan.direct,
        )?;
        self.undecided_generals(&plan.direct, undecided, &mut deferred)?;
        let defaults = leading(&plan.direct[start..], library, |row| row.source);
        kept.defaults = defaults.iter().map(|r| (r.source, r.target)).collect();
        plan.library = (library > 0).then_some(kept);
        plan.deferred = deferred;
        Ok(plan)
    }

    // Name queries need the same parameter ordering as expansion,
    // independent of result bindings, chains and library defaults.
    pub(super) fn naming_roles(&self) -> Result<HashMap<Handle, Handle>> {
        let invoked = self.implied_typings()?.into_iter().collect();
        let pairs = self.role_pairs(invoked, None, &mut Deferred::default())?;
        let mut first = HashMap::new();
        // An explicit redefinition, if present, takes priority at read time.
        for (source, target) in pairs {
            if source != target {
                first.entry(source).or_insert(target);
            }
        }
        Ok(first)
    }

    fn defer_arguments(&self, constructor: Handle, deferred: &mut Deferred) -> Result<()> {
        let Some(result) = self.result_parameter(constructor)? else {
            return Ok(());
        };
        for m in self.owned_relationships(result, Kind::FeatureMembership) {
            if let Some(argument) = self.session.store.get(m)?.target {
                if !self.named_argument(argument)? {
                    deferred.generals(argument);
                }
            }
        }
        Ok(())
    }

    fn role_pairs(
        &self,
        mut invoked: HashMap<Handle, Handle>,
        mut results: Option<&mut Plan>,
        deferred: &mut Deferred,
    ) -> Result<Pairs> {
        let mut pairs = Vec::new();
        let mut settled = 0;
        if let (Some(plan), Some((rows, _))) = (&mut results, self.library_rows()) {
            plan.direct.extend_from_slice(&rows.direct);
            plan.triggers.extend_from_slice(&rows.triggers);
            pairs.extend_from_slice(&rows.roles);
            settled = self.settled;
        }
        let mut late = Vec::new();
        let mut positions = Default::default();
        let bound = Default::default();
        let chain_target = self.standard_target(&["ControlFunctions", ".", "source", "target"])?;
        let array = self.standard_target(&["Collections", "Array"])?;
        for (slot, node) in self.session.store.nodes().iter().enumerate().skip(settled) {
            let k = node.kind;
            if !k.is_a(Kind::Type) {
                continue;
            }
            let h = self.session.store.at(slot)?;
            match k {
                Kind::ConstructorExpression => {
                    let rows = results.as_mut().map(|plan| &mut plan.direct);
                    match self.constructor_arguments(h, rows, &mut pairs) {
                        // Which features the arguments redefine is not known.
                        Err(Error::Pending) => self.defer_arguments(h, deferred)?,
                        result => result?,
                    }
                }
                Kind::FeatureChainExpression => {
                    match self.chain_roles(h, chain_target, &mut pairs, deferred) {
                        Err(Error::Pending) => {
                            // A newly created chain may still lack its source parameter.
                            deferred.generals(h);
                        }
                        result => result?,
                    }
                }
                Kind::InvocationExpression
                    if !invoked.contains_key(&h) && !self.explicit_specialization(h)? =>
                {
                    if let Some(t) = self.feature_referent(h)? {
                        invoked.insert(h, t);
                        if let Some(plan) = &mut results {
                            plan.direct.push(Inferred::direct(Kind::Subsetting, h, t));
                        }
                    }
                }
                _ => {}
            }
            if let Some(plan) = &mut results {
                let rows = &mut plan.direct;
                if k.is_a(Kind::Usage) {
                    if let Some(owner) = self.variant_general(h, Kind::Usage)? {
                        rows.push(Inferred::direct(Kind::Subsetting, h, owner));
                    }
                }
                match k {
                    Kind::TransitionUsage => self.transition_bindings(h, rows)?,
                    Kind::AcceptActionUsage => self.trigger_binding(h, rows, &mut plan.triggers)?,
                    Kind::SatisfyRequirementUsage => self.satisfy_binding(h, rows)?,
                    Kind::IncludeUseCaseUsage => self.owned_subject_binding(h, &bound, rows)?,
                    _ => {}
                }
                self.result_binding(h, rows, deferred)?;
                if k.is_a(Kind::Expression) {
                    self.result_edges(h, k, array, rows, deferred)?;
                }
            }
            if k.is_a(Kind::Behavior) || k.is_a(Kind::Step) {
                let invoked = invoked.get(&h).copied();
                self.expression_parameters(h, invoked, &mut pairs, deferred, &mut positions)?;
            }
            if let Some(extra) = self.session.role_redefinitions.get(&h) {
                // The first redefinition names the parameter. Its owner chooses
                // before it does, even if an edit created the owner later.
                let owner = self.owning_type(h)?;
                let list = match owner.is_some_and(|owner| owner.slot() > slot) {
                    true => &mut late,
                    false => &mut pairs,
                };
                list.extend(extra.iter().map(|&g| (h, g)));
            }
        }
        pairs.extend(late);
        Ok(pairs)
    }
}
