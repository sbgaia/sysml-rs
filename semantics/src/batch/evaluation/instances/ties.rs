//! What the model says about the values of its features. Every binding,
//! subsetting, redefined chain and feature value ties two features together.
//! A tie with one end gives a feature a value that is not known here: a flow,
//! an assignment or a relationship with an unresolved name.
use super::*;
use crate::batch::{actions::AssignmentReferent, LinkProperty};
use crate::handles::HandleSet;
use std::collections::HashSet;

pub(super) struct Path {
    pub(super) links: Vec<Handle>,
    /// It starts at a name, and not at a computed value.
    pub(super) named: bool,
    /// It is only the first part of a longer path, and names no value itself.
    pub(super) prefix: bool,
}

impl Path {
    fn named(links: Vec<Handle>) -> Self {
        Self {
            links,
            named: true,
            prefix: false,
        }
    }
}

pub(super) struct Tie {
    /// The relationship, the connector or the action.
    pub(super) site: Handle,
    /// The element whose names the paths use.
    pub(super) scope: Handle,
    /// Two paths. For a feature value: the feature, then what the value names.
    /// One path if the value comes from something that is not known.
    pub(super) ends: Vec<Path>,
    /// The first two paths have one value. Those of a subsetting do if there
    /// is one value on each side.
    pub(super) equates: bool,
    /// A default is no equation, but the feature can still be what it names.
    pub(super) default: bool,
    pub(super) value: bool,
    /// Every value of the first feature is one of the second.
    pub(super) subsetting: bool,
    /// It says which one thing the first feature refers to.
    pub(super) reference: bool,
    /// Both paths are single features, so they belong to one holder or to
    /// something around it.
    pub(super) local: bool,
    /// An argument of a call. The performance has a value of its own for the
    /// parameter, but it is the same instance.
    pub(super) argument: bool,
}

impl Tie {
    fn new(site: Handle, scope: Handle, ends: Vec<Path>) -> Self {
        Self {
            site,
            scope,
            ends,
            equates: false,
            default: false,
            value: false,
            subsetting: false,
            reference: false,
            local: false,
            argument: false,
        }
    }

    /// The type or package whose instances have this tie. A feature with a
    /// subsetting or a value is a member of it.
    pub(super) fn holder(&self, batch: &Batch) -> Option<Handle> {
        if self.subsetting {
            Some(self.scope)
        } else {
            batch.structural_owner(self.scope)
        }
    }
}

/// Positions of ties, each with one of its ends.
type Ends = Vec<(usize, usize)>;

#[derive(Default)]
pub(in crate::batch) struct Ties {
    pub(super) ties: Vec<Tie>,
    /// The ends of ties, by the last feature of their path.
    pub(super) ends: HashMap<Handle, Ends>,
    /// The types with a tie whose path leads to or through a feature, and whether it
    /// comes to it through another one.
    pub(super) scopes: HashMap<Handle, HashMap<Handle, bool>>,
    /// The feature values of a feature and of all that redefine it.
    pub(super) values: HashMap<Handle, Vec<Handle>>,
    /// The features that redefine a feature.
    pub(super) redefined: HashMap<Handle, Vec<Handle>>,
    /// The action that a usage or an end refers to: it is one performance of that.
    pub(super) performed: HashMap<Handle, Handle>,
    /// The requirements and included use cases inside a type, with that type.
    pub(super) cases: Vec<(Handle, Handle)>,
    /// The features with an inverse. Its values are not read.
    pub(super) inverted: HashSet<Handle>,
    /// Filled by the first question about a collection.
    pub(super) users: std::sync::OnceLock<super::census::Users>,
    /// The names that assignments use for a feature that is not found.
    pub(super) assigned: HashMap<String, Vec<Handle>>,
    /// The usages of each individual definition, with portions of it.
    pub(super) individuals: Vec<Vec<Handle>>,
    /// The individual definitions that a usage or one of them specializes, by
    /// their position in `individuals`.
    pub(super) lives: HashMap<Handle, Vec<usize>>,
    /// The ties that equate a feature with another one, and at which end it is,
    /// by the step that says so if nothing says that this step is performed.
    pub(super) equations: HashMap<Handle, HashMap<Option<Handle>, Ends>>,
    /// The members of a type or package that say that two paths have one value.
    pub(super) equating: HashMap<Handle, Vec<Handle>>,
    /// The subsettings of a step without a number by one with a number.
    pub(super) numbered: HashMap<Handle, Vec<usize>>,
    /// Whether a type is made of others by intersection, union or difference.
    pub(super) operands: bool,
}

impl Ties {
    /// The usages of the individuals that this one is a usage of, or that this
    /// definition specializes. Each individual has at most one instance.
    pub(super) fn usages_of_life(&self, h: Handle) -> impl Iterator<Item = Handle> + '_ {
        let lives = self.lives.get(&h).into_iter().flatten();
        let usages = lives.flat_map(|&life| self.individuals[life].iter().copied());
        usages.filter(move |&usage| usage != h)
    }

    /// Whether a call has an argument for this parameter.
    pub(super) fn supplies(&self, call: Handle, parameter: Handle) -> bool {
        let ends = self.ends.get(&parameter).into_iter().flatten();
        let mut ties = ends.map(|&(tie, end)| (&self.ties[tie], end));
        ties.any(|(tie, end)| tie.argument && end == 0 && tie.scope == call)
    }

    /// The feature and all that redefine it or another one of these.
    pub(super) fn redefining(&self, roles: &[Handle]) -> Vec<Handle> {
        let mut found = roles.to_vec();
        let mut seen: HashSet<Handle> = roles.iter().copied().collect();
        let mut next = 0;
        while let Some(h) = found.get(next) {
            next += 1;
            let redefined = self.redefined.get(h).into_iter().flatten();
            let new: Vec<_> = redefined.copied().filter(|&h| seen.insert(h)).collect();
            found.extend(new);
        }
        found
    }
}

impl Batch {
    // The feature and all that it redefines, and whether every name among
    // them is resolved.
    pub(super) fn value_roles(&self, feature: Handle) -> Answer<(Vec<Handle>, bool)> {
        let mut roles = Vec::new();
        let mut all = true;
        let mut todo = vec![feature];
        while let Some(h) = todo.pop() {
            if roles.contains(&h) {
                continue;
            }
            roles.push(h);
            match self.resolved_generals(h) {
                Ok(generals) => todo.extend(generals),
                Err(Error::Pending) => {
                    all = false;
                    // The others are still known.
                    let _ = self.session.direct_redefinitions(h, |next| todo.push(next));
                }
                Err(error) => return Err(binding_error(error)),
            }
        }
        Ok((roles, all))
    }

    /// Everything in the model that can give a feature a value. It does not
    /// change while the graph is bound, so all queries share it.
    pub(super) fn ties(&self) -> Answer<&Ties> {
        if let Some(known) = self.ties.get() {
            return Ok(known);
        }
        let ties = self.collect_ties()?;
        Ok(self.ties.get_or_init(|| ties))
    }

    fn collect_ties(&self) -> Answer<Ties> {
        let mut ties = Ties::default();
        let link = self.standard_target(&["Links", "SelfLink"])?;
        let mut occurrences = Vec::new();
        let mut individuals = Vec::new();
        for root in self.model_roots()? {
            for h in self.of_kind_in(root, Kind::Element)? {
                let kind = self.kind(h)?;
                if kind.is_a(Kind::OccurrenceUsage) {
                    occurrences.push(h);
                } else if kind.is_a(Kind::OccurrenceDefinition) && self.flag(h, Field::IsIndividual)
                {
                    individuals.push(h);
                }
                let role = self.parent(h)?.map(|edge| self.kind(edge)).transpose()?;
                if kind.is_a(Kind::Feature)
                    && (self.is_end(h)?
                        || self.scalar_text(h, Field::Direction).is_some()
                        || matches!(
                            role,
                            Some(
                                Kind::ObjectiveMembership
                                    | Kind::StateSubactionMembership
                                    | Kind::ViewRenderingMembership
                            )
                        ))
                {
                    // These also redefine the one with the same role in the general:
                    // an end, a parameter, an objective, `entry action`, `render`.
                    for role in self.value_roles(h)?.0.into_iter().skip(1) {
                        ties.redefined.entry(role).or_default().push(h);
                    }
                }
                if kind.is_a(Kind::RequirementUsage) || kind == Kind::IncludeUseCaseUsage {
                    ties.cases
                        .extend(self.owning_type(h)?.map(|around| (h, around)));
                }
                if kind == Kind::FeatureInverting {
                    let item = self.session.store.get(h)?;
                    let source = item.source.or(self.owning_related_element(h));
                    ties.inverted.extend(source.into_iter().chain(item.target));
                }
                if kind == Kind::FeatureValue || kind.is_a(Kind::Subsetting) {
                    self.relationship_tie(&mut ties, h, kind)?;
                } else if kind.is_a(Kind::BindingConnector)
                    || kind.is_a(Kind::Connector) && self.links_to_self(h, link)?
                {
                    self.binding_tie(&mut ties, h)?;
                } else if let Kind::Intersecting | Kind::Unioning | Kind::Differencing = kind {
                    self.operand_tie(&mut ties, h)?;
                } else if kind.is_a(Kind::Flow) || kind == Kind::AssignmentActionUsage {
                    match known(self.changed(h))?.flatten() {
                        Some(target) => ties.ties.push(Tie::new(h, h, vec![target])),
                        None => {
                            if let Some(name) = self.lost_name(h)? {
                                ties.assigned.entry(name).or_default().push(h);
                            }
                        }
                    }
                }
            }
        }
        for (index, &individual) in individuals.iter().enumerate() {
            let mut usages = Vec::new();
            let mut apart = HandleSet::default();
            for &h in occurrences.iter().chain(&individuals) {
                if self.specializes_apart(h, individual, &mut apart)? {
                    ties.lives.entry(h).or_default().push(index);
                    if self.kind(h)?.is_a(Kind::Feature) {
                        usages.push(h);
                    }
                }
            }
            ties.individuals.push(usages);
        }
        // Features that are the same as another one, not only among its values. A
        // redefinition through a path can give a step a number, too.
        let mut equal = HandleSet::default();
        for (index, tie) in ties.ties.iter().enumerate() {
            let scope = match tie.holder(self) {
                Some(scope) if self.kind(scope)?.is_a(Kind::Type) => Some(scope),
                _ => None,
            };
            let among = tie.subsetting && !self.kind(tie.site)?.is_a(Kind::Redefinition);
            for (end, path) in tie.ends.iter().enumerate() {
                for (position, &link) in path.links.iter().enumerate() {
                    if let Some(scope) = scope {
                        let scopes = ties.scopes.entry(link).or_default();
                        *scopes.entry(scope).or_default() |= position > 0;
                    }
                }
                if let Some(&last) = path.links.last() {
                    ties.ends.entry(last).or_default().push((index, end));
                    if !among {
                        equal.insert(last);
                    }
                }
            }
        }
        for (index, tie) in ties.ties.iter().enumerate() {
            let [own, general] = tie.ends.as_slice() else {
                continue;
            };
            let (&[own], Some(&general)) = (own.links.as_slice(), general.links.last()) else {
                continue;
            };
            // The number of an end is about the other end of its connection.
            if tie.subsetting
                && self.kind(general)?.is_a(Kind::Step)
                && self.multiplicity(general)?.is_none()
                && self.multiplicity(own)?.is_some()
                && !self.is_end(own)?
            {
                ties.numbered.entry(general).or_default().push(index);
            }
        }
        let mut uncounted = HandleSet::default();
        for (index, tie) in ties.ties.iter().enumerate() {
            if !tie.equates || tie.ends.len() < 2 {
                continue;
            }
            let step = match tie.holder(self) {
                Some(holder) if self.is_uncounted(&ties, &equal, holder, &mut uncounted)? => {
                    Some(holder)
                }
                _ => None,
            };
            for (end, path) in tie.ends.iter().take(2).enumerate() {
                if let Some(&last) = path.links.last() {
                    let known = ties.equations.entry(last).or_default();
                    known.entry(step).or_default().push((index, end));
                }
            }
        }
        Ok(ties)
    }

    // SysML 7.6.3 has no default multiplicity for a step. Without one of its own,
    // of what it subsets or of what it is the same as, it need not be performed.
    // `uncounted` are the steps of which this is known.
    fn is_uncounted(
        &self,
        ties: &Ties,
        equal: &HandleSet,
        step: Handle,
        uncounted: &mut HandleSet,
    ) -> Answer<bool> {
        let mut seen = HandleSet::default();
        let mut todo = vec![step];
        while let Some(h) = todo.pop() {
            if uncounted.contains(&h) || !seen.insert(h) {
                continue;
            }
            if !self.kind(h)?.is_a(Kind::Step)
                || self.is_end(h)?
                || self.is_variant(h)?
                || self.scalar_text(h, Field::Direction).is_some()
                || self.multiplicity(h)?.is_some()
                || equal.contains(&h)
                || h == step && ties.numbered.contains_key(&h)
                || ties.redefined.contains_key(&h)
                || ties.lives.contains_key(&h)
                || !matches!(self.value_roles(h)?, (roles, true) if roles.len() == 1)
            {
                return Ok(false);
            }
            for edge in self.owned_relationships(h, Kind::Subsetting) {
                if !self.is_implied(edge)? {
                    todo.extend(self.session.store.get(edge)?.target);
                }
            }
        }
        uncounted.extend(seen);
        Ok(true)
    }

    pub(super) fn is_variant(&self, feature: Handle) -> Answer<bool> {
        Ok(self.member_kind(feature)? == Some(Kind::VariantMembership))
    }

    // The parameter of the function that an argument is for.
    fn input_of(&self, argument: Handle, function: Handle) -> Answer<Option<Handle>> {
        if let Some(&named) = self.value_roles(argument)?.0.get(1) {
            return Ok(Some(named));
        }
        let Some(call) = self.owning_type(argument)? else {
            return Ok(None);
        };
        let mut index = 0;
        for &edge in self.children(call)? {
            let member = self.session.store.get(edge)?;
            if member.kind == Kind::ParameterMembership {
                if member.target == Some(argument) {
                    let interface = known(self.calculation_interface(function, false));
                    let interface = interface.ok().flatten();
                    return Ok(interface.and_then(|i| i.inputs.get(index).copied()));
                }
                index += 1;
            }
        }
        Ok(None)
    }

    // Whether a connector is typed by the association of bindings.
    fn links_to_self(&self, connector: Handle, link: Option<Handle>) -> Answer<bool> {
        Ok(match link {
            Some(link) => self.specializes(connector, link)?,
            None => false,
        })
    }

    // KerML 7.3.2.7. An operand can have the same instances as the type. It is
    // not known which.
    fn operand_tie(&self, ties: &mut Ties, edge: Handle) -> Answer<()> {
        let item = self.session.store.get(edge)?;
        let owner = self.owning_related_element(edge).or(item.source);
        if let (Some(owner), Some(target)) = (owner, item.target) {
            let ends = vec![Path::named(vec![owner]), Path::named(vec![target])];
            ties.ties.push(Tie::new(edge, owner, ends));
            ties.operands = true;
        }
        Ok(())
    }

    // The last name of the feature that an assignment changes.
    fn lost_name(&self, action: Handle) -> Answer<Option<String>> {
        let AssignmentReferent::Unresolved(membership) = self.assignment_referent(action)? else {
            return Ok(None);
        };
        let sites = self.unresolved_references(membership)?;
        let text = sites.first().map(|(_, site)| site.text.as_str());
        let name = text.and_then(|text| text.rsplit(['.', ':']).next());
        Ok(name.map(|name| name.trim().trim_matches('\'').to_owned()))
    }

    /// What the sources hold at their top, except for the packages of the
    /// language libraries, which say nothing about the features of a model.
    pub(super) fn model_roots(&self) -> Answer<Vec<Handle>> {
        let mut roots = Vec::new();
        for document in self.documents() {
            for &edge in self.children(document.root)? {
                let member = self.session.store.get(edge)?.target.unwrap_or(edge);
                if !self.in_language_library(member)? {
                    roots.push(edge);
                }
            }
        }
        Ok(roots)
    }

    fn relationship_tie(&self, ties: &mut Ties, edge: Handle, kind: Kind) -> Answer<()> {
        let item = self.session.store.get(edge)?;
        let owned = self.owning_related_element(edge);
        // A subsetting can be written beside its features.
        let (Some(owner), Some(target)) = (owned.or(item.source), item.target) else {
            return Ok(());
        };
        if self.is_implied(edge)?
            || edge.slot() >= self.details.len()
            // The binding itself ties what its ends name.
            || self.is_binding_end(owner)?
        {
            return Ok(());
        }
        let mut tie = Tie::new(edge, owner, vec![Path::named(vec![owner])]);
        if kind == Kind::FeatureValue {
            if let Some(call) = self.argument_call(owner)? {
                let function = self.instantiated_type(call)?;
                let path = known(self.named_path(target))?;
                if let (Some(function), Some(path)) = (function, path) {
                    if !path.links.is_empty() && !self.in_language_library(function)? {
                        if let Some(input) = self.input_of(owner, function)? {
                            tie.ends = vec![Path::named(vec![input])];
                        }
                        tie.ends.push(path);
                        tie.argument = true;
                        tie.scope = call;
                        ties.ties.push(tie);
                    }
                }
                return Ok(());
            }
            tie.value = true;
            for role in self.value_roles(owner)?.0 {
                ties.values.entry(role).or_default().push(edge);
            }
            tie.default = self.flag(edge, Field::IsDefault);
            let whole = known(self.named_path(target))?;
            if let Some(path) = whole.filter(|path| path.named && !path.links.is_empty()) {
                tie.equates = !tie.default && !self.flag(edge, Field::IsInitial);
                tie.local = path.links.len() == 1;
                tie.ends.push(path);
            }
            for part in self.of_kind_in(target, Kind::Expression)? {
                if part == target && tie.ends.len() > 1 {
                    continue;
                }
                if let Some(mut path) = known(self.named_path(part))? {
                    if !path.links.is_empty() {
                        path.prefix = part != target && self.is_prefix(part)?;
                        tie.ends.push(path);
                    }
                }
            }
        } else {
            let chain = known(self.value_path(target))?.is_none_or(|path| path != [target]);
            if kind.is_a(Kind::Redefinition) && !chain {
                ties.redefined.entry(target).or_default().push(owner);
                return Ok(());
            }
            if kind.is_a(Kind::Redefinition) {
                self.add_equating(ties, owner);
            }
            if self.in_language_library(target)? {
                return Ok(());
            }
            tie.scope = self.structural_owner(owner).unwrap_or(owner);
            tie.ends
                .extend(known(self.value_path(target))?.map(Path::named));
            // A variant is one of the values that are possible, and a missing general
            // could supply another feature for a name in `passed`.
            tie.equates = !self.is_variant(owner)? && !self.passed.contains_key(&edge);
            tie.subsetting = true;
            tie.reference = kind.is_a(Kind::ReferenceSubsetting);
            tie.local = !chain;
            let last = tie.ends.get(1).and_then(|path| path.links.last());
            if let Some(&action) = last.filter(|_| tie.reference) {
                if self.kind(action)?.is_a(Kind::Step) {
                    ties.performed.insert(owner, action);
                }
            }
        }
        ties.ties.push(tie);
        Ok(())
    }

    fn binding_tie(&self, ties: &mut Ties, binding: Handle) -> Answer<()> {
        if self.is_implied(binding)? {
            return Ok(());
        }
        self.add_equating(ties, binding);
        let ends = self.bound_paths(binding)?.into_iter().map(Path::named);
        let mut tie = Tie::new(binding, binding, ends.collect());
        tie.equates = true;
        tie.local = tie.ends.iter().all(|path| path.links.len() == 1);
        ties.ties.push(tie);
        Ok(())
    }

    fn add_equating(&self, ties: &mut Ties, member: Handle) {
        if let Some(owner) = self.structural_owner(member) {
            ties.equating.entry(owner).or_default().push(member);
        }
    }

    fn is_binding_end(&self, feature: Handle) -> Answer<bool> {
        Ok(match self.structural_owner(feature) {
            Some(owner) => {
                self.kind(owner)?.is_a(Kind::BindingConnector) && self.is_end(feature)?
            }
            None => false,
        })
    }

    /// What the ends of a binding name, without an end that is unresolved.
    pub(super) fn bound_paths(&self, binding: Handle) -> Answer<Vec<Vec<Handle>>> {
        let ends = match self.links(binding, LinkProperty::RelatedFeature) {
            Err(Error::Pending) => {
                let ends = self.owned_ends(binding)?.into_iter();
                ends.filter_map(|end| self.first_target(end, Kind::ReferenceSubsetting).ok())
                    .collect()
            }
            ends => ends?,
        };
        let mut paths = Vec::new();
        for end in ends {
            paths.extend(known(self.value_path(end))?);
        }
        Ok(paths)
    }

    // What a flow or an assignment gives a value to.
    fn changed(&self, site: Handle) -> Answer<Option<Path>> {
        let mut path = Path::named(Vec::new());
        let last = if self.kind(site)?.is_a(Kind::Flow) {
            let Ok(inputs) = self.links(site, LinkProperty::TargetInputFeature) else {
                return Ok(None);
            };
            let Some(&input) = inputs.first() else {
                return Ok(None);
            };
            if let Some(end) = self.structural_owner(input) {
                for edge in self.owned_relationships(end, Kind::ReferenceSubsetting) {
                    if let Some(target) = self.session.store.get(edge)?.target {
                        path = Path::named(self.value_path(target)?);
                    }
                }
            }
            let mut redefined = self.owned_relationships(input, Kind::Redefinition);
            match redefined.next() {
                Some(edge) => self.session.store.get(edge)?.target,
                None => None,
            }
        } else {
            if let Some(target) = self.action_argument(site, 1)? {
                path = self.named_path(target)?;
            }
            match self.assignment_referent(site)? {
                AssignmentReferent::Found { feature, .. } => Some(feature),
                _ => None,
            }
        };
        let Some(last) = last else { return Ok(None) };
        path.links.extend(self.value_path(last)?);
        Ok(Some(path))
    }

    // Whether a longer path goes on from this expression.
    fn is_prefix(&self, part: Handle) -> Answer<bool> {
        let argument = self.structural_owner(part);
        let Some(chain) = argument.and_then(|h| self.structural_owner(h)) else {
            return Ok(false);
        };
        Ok(self.kind(chain)?.is_a(Kind::FeatureChainExpression))
    }

    // What a reference or a chain leads to. Any other expression has no path.
    pub(super) fn named_path(&self, expression: Handle) -> Answer<Path> {
        let mut chains = Vec::new();
        let mut h = expression;
        let mut path = Path {
            named: false,
            ..Path::named(Vec::new())
        };
        while self.kind(h)?.is_a(Kind::FeatureChainExpression) {
            chains.push(h);
            h = self.first_argument(h)?;
        }
        if self.kind(h)? == Kind::FeatureReferenceExpression {
            if let Some(feature) = self.feature_referent(h)? {
                path = Path::named(self.value_path(feature)?);
                // A missing general could supply another feature.
                path.named = !self.passes_unresolved(h)?;
            }
        }
        for chain in chains.into_iter().rev() {
            for edge in self.owned_relationships(chain, Kind::Membership) {
                if !self.kind(edge)?.is_a(Kind::ParameterMembership) {
                    let Some(target) = self.session.store.get(edge)?.target else {
                        // What stands before a missing name is another feature.
                        path.links.clear();
                        path.named = false;
                        return Ok(path);
                    };
                    path.links.extend(self.value_path(target)?);
                    break;
                }
            }
        }
        Ok(path)
    }
}

// None if a name is unresolved.
pub(super) fn known<T>(answer: Answer<T>) -> Answer<Option<T>> {
    match answer {
        Ok(value) => Ok(Some(value)),
        Err(Stop::Error(Error::Pending) | Stop::Unresolved(_)) => Ok(None),
        Err(stop) => Err(stop),
    }
}

impl Evaluator<'_> {
    pub(super) fn several_holders(&mut self, tie: &Tie, near: Instance) -> Answer<Vec<Instance>> {
        // Every instance of a required collection states its equations,
        // even when the other end is outside that collection.
        let b = self.batch;
        let Some(scope) = tie.holder(b) else {
            return Ok(Vec::new());
        };
        if !b.kind(scope)?.is_a(Kind::PartUsage) {
            return Ok(Vec::new());
        }
        let Some(owner) = self.instance_of(b.structural_owner(scope), near)? else {
            return Ok(Vec::new());
        };
        let field = self.locate(scope, owner)?;
        if !matches!(self.bounds(field.0, field.1)?, Some((1.., _)))
            || self.exact_count(field.0, field.1)? == Some(1)
        {
            return Ok(Vec::new());
        }
        let values = self.member(field.0, field.1);
        let mut holders = Vec::new();
        for value in self.unless_cut(values)?.unwrap_or_default() {
            if let Value::Object(object) = value {
                holders.push(object);
            }
        }
        Ok(holders)
    }
}
