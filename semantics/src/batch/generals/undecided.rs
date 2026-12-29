//! Implied generals that an unresolved name can still add. A positional or
//! role redefinition follows the generals of the owning type, and semantic
//! metadata adds a base type. Absence of either is not known while a name
//! on the path to it is missing.
use super::super::inferred::{Deferred, Inferred, Undecided};
use super::{defaults, roles, BTreeMap, Batch, Field, Handle, HashMap, HashSet, Kind, Result};
use crate::store::Node;
use crate::Error;

#[derive(Clone, Copy)]
enum Slot {
    Parameter(roles::Position),
    End(usize),
    Role(Kind),
}

struct Generals<'a> {
    batch: &'a Batch,
    planned: HashMap<Handle, Vec<Handle>>,
    // The planned generals that a library rule adds.
    defaults: HashMap<Handle, Vec<Handle>>,
    // Types with a missing general of their own.
    open: HashSet<Handle>,
}

impl Generals<'_> {
    fn of(&self, h: Handle) -> Result<Vec<Handle>> {
        Ok(self.with_planned(h, self.batch.session.inheritance_generals(h)?))
    }

    fn with_planned(&self, h: Handle, mut generals: Vec<Handle>) -> Vec<Handle> {
        generals.extend(self.planned.get(&h).into_iter().flatten());
        generals
    }

    // A type that supplies the role itself hides whatever its generals add.
    fn supplies(&self, h: Handle, slot: Slot) -> Result<bool> {
        let b = self.batch;
        Ok(match slot {
            Slot::Parameter(position) => b.own_position(h, position)?.is_some(),
            Slot::End(index) => b.owned_ends(h)?.len() > index,
            Slot::Role(kind) => b.own_role_feature(h, kind)?.is_some(),
        })
    }

    // A rule that asks for a general the type already has adds nothing,
    // whether or not its condition holds.
    fn supply(&self, h: Handle, target: Handle) -> Result<bool> {
        self.reaches(vec![h], |t| Ok(t == target))
    }

    fn undecided(&self, owner: Handle, slot: Slot) -> Result<bool> {
        let mut seen = HashSet::new();
        let mut todo = vec![owner];
        while let Some(h) = todo.pop() {
            if !seen.insert(h) || (h != owner && self.supplies(h, slot)?) {
                continue;
            }
            if self.open.contains(&h) || self.redundant_default(h, slot)? {
                return Ok(true);
            }
            // A value supplies ends but no positions or roles.
            todo.extend(match slot {
                Slot::End(_) => self.of(h)?,
                _ => self.with_planned(h, self.batch.positional_generals(h)?),
            });
        }
        Ok(false)
    }

    // Whether a missing general can supply the default of a type instead. The
    // default then adds no end or parameter to redefine.
    fn redundant_default(&self, h: Handle, slot: Slot) -> Result<bool> {
        for &default in self.defaults.get(&h).into_iter().flatten() {
            let supplied = |t| self.supplies(t, slot);
            if self.reaches(vec![default], supplied)? {
                let mut others = self.of(h)?;
                others.retain(|&t| t != default);
                return self.reaches(others, |t| Ok(self.open.contains(&t)));
            }
        }
        Ok(false)
    }

    fn reaches(
        &self,
        mut todo: Vec<Handle>,
        found: impl Fn(Handle) -> Result<bool>,
    ) -> Result<bool> {
        let mut seen = HashSet::new();
        while let Some(h) = todo.pop() {
            if seen.insert(h) {
                if found(h)? {
                    return Ok(true);
                }
                todo.extend(self.of(h)?);
            }
        }
        Ok(false)
    }
}

impl Batch {
    /// The type that this relationship leaves without a supertype, because its
    /// name is missing. The supertypes are the original type or else the
    /// generals (KerML 8.3.3.1.10), also of a crossing, and the last feature of
    /// a chain (KerML 8.3.3.3.4). A call follows the type that it names.
    pub(in crate::batch) fn missing_general(&self, edge: Handle) -> Result<Option<Handle>> {
        let item = self.session.store.get(edge)?;
        if item.owned_as_related || item.target.is_some() {
            return Ok(None);
        }
        let Some(h) = item.source.or(item.parent) else {
            return Ok(None);
        };
        let kind = self.kind(h)?;
        let general = item.kind.is_a(Kind::Specialization)
            || item.kind.is_a(Kind::Conjugation)
            || (item.kind == Kind::FeatureChaining && self.feature_target(h)?.is_none())
            || (item.kind == Kind::Membership
                && matches!(
                    kind,
                    Kind::InvocationExpression | Kind::ConstructorExpression
                ));
        Ok((general && kind.is_a(Kind::Type)).then_some(h))
    }

    // The end of a flow that names a missing input or output. The feature
    // that owns it is the one that the end refers to.
    fn open_flow_reference(&self, edge: &Node) -> Result<Option<Handle>> {
        let named = edge.parent.filter(|_| edge.kind == Kind::Redefinition);
        Ok(
            match named.and_then(|feature| self.structural_owner(feature)) {
                Some(end) if self.open_flow_end(end)? => Some(end),
                _ => None,
            },
        )
    }

    // The connector whose end refers to a missing feature, directly or
    // through a chain.
    fn open_connector(&self, edge: &Node) -> Result<Option<Handle>> {
        let mut end = edge.source.or(edge.parent);
        if edge.kind == Kind::FeatureChaining {
            end = match end {
                Some(chain) => self.structural_owner(chain),
                None => None,
            };
        } else if edge.kind == Kind::Redefinition {
            end = self.open_flow_reference(edge)?;
        } else if !edge.kind.is_a(Kind::ReferenceSubsetting) {
            return Ok(None);
        }
        end.map_or(Ok(None), |end| self.connector_with(end))
    }

    fn connector_with(&self, end: Handle) -> Result<Option<Handle>> {
        let connector = if self.is_end(end)? {
            self.owning_type(end)?
        } else {
            None
        };
        Ok(match connector {
            Some(h) if self.kind(h)?.is_a(Kind::Connector) => Some(h),
            _ => None,
        })
    }

    // Unless the connector is a member, its domain is common to all the
    // features that it relates. A succession from a decision or to a merge
    // subsets the links of that node, which its ends redefine.
    fn open_relation(
        &self,
        connector: Handle,
        deferred: &mut Deferred,
        open: &mut HashSet<Handle>,
    ) -> Result<()> {
        if self.owning_type(connector)?.is_none() {
            deferred.undecided_domain(connector);
        }
        let kind = self.kind(connector)?;
        if kind.is_a(Kind::Succession) && !kind.is_a(Kind::Flow) {
            deferred.undecided_general(connector, Undecided::Link);
            open.insert(connector);
            for end in self.owned_ends(connector)? {
                deferred.undecided_general(end, Undecided::Redefinition);
                open.insert(end);
            }
        }
        Ok(())
    }

    /// Mark the features whose implied generals depend on a missing name.
    pub(in crate::batch) fn undecided_generals(
        &self,
        rows: &[Inferred],
        rules: Vec<(Handle, Handle)>,
        deferred: &mut Deferred,
    ) -> Result<()> {
        let nodes = self.session.store.nodes();
        // A model without a missing name needs only this one scan. Connectors,
        // associations and dependencies never have a target of their own.
        let missing = |node: &Node| {
            node.target.is_none() && !node.owned_as_related && node.kind.is_a(Kind::Relationship)
        };
        let detached = self.defer_detached(deferred)?;
        if rules.is_empty() && detached.is_empty() && !nodes.iter().any(missing) {
            return Ok(());
        }
        let mut open = HashSet::new();
        // A feature that was taken out of the model has no domain to share.
        if !detached.is_empty() {
            let gone = |target: Option<Handle>| target.is_some_and(|t| detached.contains(&t));
            for node in nodes.iter().filter(|node| gone(node.target)) {
                if let Some(connector) = self.open_connector(node)? {
                    self.open_relation(connector, deferred, &mut open)?;
                }
            }
            for row in rows.iter().filter(|row| gone(Some(row.target))) {
                if row.kind == Kind::ReferenceSubsetting {
                    if let Some(connector) = self.connector_with(row.source)? {
                        self.open_relation(connector, deferred, &mut open)?;
                    }
                }
            }
        }
        for (slot, node) in nodes.iter().enumerate().filter(|(_, node)| missing(node)) {
            let edge = self.session.store.at(slot)?;
            open.extend(self.missing_general(edge)?);
            if let Some(connector) = self.open_connector(node)? {
                self.open_relation(connector, deferred, &mut open)?;
            }
            if let Some(end) = self.open_flow_reference(node)? {
                deferred.undecided_general(end, Undecided::General);
                open.insert(end);
            }
            self.missing_link(node, deferred, &mut open)?;
        }
        let mut planned = HashMap::<_, Vec<_>>::new();
        let mut defaults = HashMap::<_, Vec<_>>::new();
        for row in rows {
            if row.kind.is_a(Kind::Specialization) {
                planned.entry(row.source).or_default().push(row.target);
            }
            if matches!(row.kind, Kind::Subclassification | Kind::Subsetting)
                && self.in_library_source(row.target)?
            {
                defaults.entry(row.source).or_default().push(row.target);
            }
        }
        let mut generals = Generals {
            batch: self,
            planned,
            defaults,
            open,
        };
        // An unresolved path can still lead a variant to its variation.
        let mut rules = rules;
        for node in nodes.iter().filter(|n| n.kind == Kind::VariantMembership) {
            if let (Some(owner), Some(variant)) = (node.parent, node.target) {
                if self.flag(owner, Field::IsVariation) {
                    rules.push((variant, owner));
                }
            }
        }
        for (h, target) in rules {
            if !generals.supply(h, target)? {
                deferred.undecided_general(h, Undecided::General);
                generals.open.insert(h);
            }
        }
        // Without the metaclass or its value a base can still follow. A
        // classifier takes the types of a base feature.
        let semantic = self.semantic_metadata()?;
        let mut annotated = HashMap::<_, Vec<_>>::new();
        for (slot, node) in nodes.iter().enumerate() {
            if !node.kind.is_a(Kind::MetadataFeature) {
                continue;
            }
            let h = self.session.store.at(slot)?;
            if self.containing_document(h)?.is_none() {
                continue;
            }
            let Some((source, _)) = self.annotated_type(h)? else {
                continue;
            };
            annotated.entry(h).or_default().push(source);
            match semantic.map_or(Ok(None), |s| self.metadata_base(h, s)) {
                Ok(Some((_, base))) => annotated.entry(base).or_default().push(source),
                Err(Error::Pending) => {
                    deferred.undecided_general(source, Undecided::General);
                    generals.open.insert(source);
                }
                _ => {}
            }
        }
        for (slot, node) in nodes.iter().enumerate() {
            if !node.kind.is_a(Kind::Type) {
                continue;
            }
            let h = self.session.store.at(slot)?;
            let mut features = self.undecided_ends(h)?;
            if node.kind.is_a(Kind::CaseDefinition) || node.kind.is_a(Kind::CaseUsage) {
                features.extend(self.undecided_case_roles(h)?);
            }
            for feature in features {
                deferred.undecided_general(feature, Undecided::Redefinition);
                generals.open.insert(feature);
            }
        }
        if generals.open.is_empty() {
            return Ok(());
        }
        let mut specific = HashMap::<_, Vec<_>>::new();
        for (slot, node) in nodes.iter().enumerate() {
            if node.kind.is_a(Kind::Type) {
                let h = self.session.store.at(slot)?;
                for g in generals.of(h)? {
                    specific.entry(g).or_default().push(h);
                }
            }
        }
        let mut waiting: Vec<_> = generals.open.iter().copied().collect();
        while let Some(start) = waiting.pop() {
            let mut seen = HashSet::new();
            let mut todo = vec![start];
            while let Some(h) = todo.pop() {
                if !seen.insert(h) {
                    continue;
                }
                todo.extend(specific.get(&h).into_iter().flatten());
                for (feature, slot) in self.role_slots(h)? {
                    if generals.undecided(h, slot)? {
                        deferred.undecided_general(feature, Undecided::Redefinition);
                        if generals.open.insert(feature) {
                            waiting.push(feature);
                        }
                    }
                }
                let sources = annotated.get(&h).into_iter().flatten();
                let sources = sources.map(|&source| (source, Undecided::General));
                for (feature, case) in self
                    .owner_dependents(h, &generals)?
                    .into_iter()
                    .chain(sources)
                {
                    deferred.undecided_general(feature, case);
                    if generals.open.insert(feature) {
                        waiting.push(feature);
                    }
                }
            }
        }
        Ok(())
    }

    // Library rules for a composite or portion read all types of the owning
    // feature. The arguments of a constructor follow the type it names.
    fn owner_dependents(
        &self,
        owner: Handle,
        generals: &Generals,
    ) -> Result<Vec<(Handle, Undecided)>> {
        let kind = self.kind(owner)?;
        let mut dependents = Vec::new();
        if !kind.is_a(Kind::Feature) {
            return Ok(dependents);
        }
        for &member in self.children(owner)? {
            let relation = self.session.store.get(member)?;
            let Some(feature) = relation.target else {
                continue;
            };
            if !relation.kind.is_a(Kind::FeatureMembership) {
                continue;
            }
            let mut facts = self.facts(feature, None, &BTreeMap::new())?;
            if !(facts.composite || facts.portion || facts.timeslice || facts.snapshot) {
                continue;
            }
            for t in self.current_types(owner)? {
                facts.owner_typing.add(self.kind(t)?);
            }
            facts.owner_typing.pending = true;
            for rule in defaults(self.kind(feature)?, &facts).pending {
                if let Some(target) = self.standard_target(rule.path)? {
                    if !generals.supply(feature, target)? {
                        dependents.push((feature, Undecided::General));
                        break;
                    }
                }
            }
        }
        // The types of all ends together supply the cross features and the
        // cross subsettings of each end.
        if self.is_end(owner)? {
            if let Some(whole) = self.owning_type(owner)? {
                for end in self.owned_ends(whole)? {
                    if let Some(cross) = self.owned_cross_feature(end)? {
                        dependents
                            .extend([(end, Undecided::Crossing), (cross, Undecided::General)]);
                    }
                }
            }
        }
        if kind == Kind::ConstructorExpression && self.open_callee(owner)? {
            if let Some(result) = self.result_parameter(owner)? {
                for &member in self.children(result)? {
                    let relation = self.session.store.get(member)?;
                    if relation.kind.is_a(Kind::FeatureMembership) {
                        dependents.extend(relation.target.map(|t| (t, Undecided::Redefinition)));
                    }
                }
                dependents.push((result, Undecided::General));
            }
        }
        Ok(dependents)
    }

    fn open_callee(&self, call: Handle) -> Result<bool> {
        Ok(self.children(call)?.iter().any(|id| {
            let edge = &self.session.store.nodes()[id.slot()];
            edge.kind == Kind::Membership && edge.target.is_none()
        }))
    }

    // The feature after the dot is redefined by the feature nested in the
    // source parameter.
    fn missing_link(
        &self,
        edge: &Node,
        deferred: &mut Deferred,
        open: &mut HashSet<Handle>,
    ) -> Result<()> {
        // The source of a transition can be the end of a chain.
        let user = match edge.parent {
            Some(chain) if edge.kind == Kind::FeatureChaining => self.structural_owner(chain),
            parent => parent.filter(|_| edge.kind == Kind::Membership),
        };
        let Some(h) = user else {
            return Ok(());
        };
        if self.kind(h)?.is_a(Kind::Type) {
            for succession in self.open_successions(h)? {
                self.open_relation(succession, deferred, open)?;
            }
        }
        if edge.kind != Kind::Membership {
            return Ok(());
        }
        if self.kind(h)? == Kind::AssignmentActionUsage {
            if let Some(accessed) = self.accessed_feature(h)? {
                deferred.undecided_general(accessed, Undecided::Redefinition);
                open.insert(accessed);
            }
        }
        // The result subsets the referent and is bound to it.
        if self.kind(h)? == Kind::FeatureReferenceExpression {
            if let Some(result) = self.result_parameter(h)? {
                deferred.undecided_general(result, Undecided::General);
                open.insert(result);
            }
            deferred.undecided_binding(h);
        }
        if self.kind(h)? != Kind::FeatureChainExpression {
            return Ok(());
        }
        // The result subsets the chain that ends in this feature.
        let open_feature = match self.source_target_feature(h) {
            Ok(Some(source)) => Some((source, Undecided::Redefinition)),
            _ => self.result_parameter(h)?.map(|t| (t, Undecided::General)),
        };
        if let Some((feature, case)) = open_feature {
            deferred.undecided_general(feature, case);
            open.insert(feature);
        }
        Ok(())
    }

    // Owned features whose redefinitions follow the generals of the owner.
    fn role_slots(&self, owner: Handle) -> Result<Vec<(Handle, Slot)>> {
        let home = self.kind(owner)?;
        let mut slots = Vec::new();
        let (mut ordinal, mut ends) = (0, 0);
        let mut first = true;
        for &member in self.children(owner)? {
            let relation = self.session.store.get(member)?;
            if !relation.kind.is_a(Kind::FeatureMembership) {
                continue;
            }
            let Some(feature) = relation.target else {
                continue;
            };
            let leading = std::mem::take(&mut first);
            let role = [
                Kind::SubjectMembership,
                Kind::ObjectiveMembership,
                Kind::ViewRenderingMembership,
            ]
            .into_iter()
            .find(|&k| relation.kind.is_a(k));
            let slot = if self.session.store.get(feature)?.is_end {
                ends += 1;
                Slot::End(ends - 1)
            } else if relation.kind.is_a(Kind::ReturnParameterMembership) {
                Slot::Parameter(roles::Position::Result)
            } else if self.scalar_text(feature, Field::Direction).is_some() {
                Slot::Parameter(roles::next_position(&mut ordinal, relation.kind))
            } else if let Some(kind) = role {
                Slot::Role(kind)
            } else {
                continue;
            };
            let positional = matches!(slot, Slot::Parameter(_));
            if (positional && !roles::is_parameter_owner(home))
                || self.children(feature)?.iter().any(|id| {
                    let kind = self.session.store.nodes()[id.slot()].kind;
                    kind.is_a(Kind::Conjugation) || (positional && kind.is_a(Kind::FeatureChaining))
                })
                || self.role_anchor(owner, member, feature, leading)?.is_some()
                || (positional
                    && home.is_a(Kind::InvocationExpression)
                    && self.named_argument(feature)?)
            {
                continue;
            }
            slots.push((feature, slot));
            if let (true, Some(kind)) = (positional, role) {
                slots.push((feature, Slot::Role(kind)));
            }
        }
        Ok(slots)
    }
}
