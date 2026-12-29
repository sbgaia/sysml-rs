//! Public operations over the bound graph. Queries never install implicit
//! relationships. A negative answer can remain pending until completion.
use super::{expand, Batch, Field, LinkProperty};
use crate::{Error, Handle, Kind, Result};
use std::collections::{HashSet, VecDeque};

// The OCL closures include the receiver. Preserve the first path to
// each element, including in cyclic and diamond-shaped graphs.
pub(super) fn closure(
    start: Handle,
    direct: impl Fn(Handle) -> Result<Vec<Handle>>,
) -> Result<Vec<Handle>> {
    let mut result = vec![start];
    let mut seen = HashSet::from([start]);
    let mut i = 0;
    while i < result.len() {
        let next = direct(result[i])?;
        result.extend(next.into_iter().filter(|h| seen.insert(*h)));
        i += 1;
    }
    Ok(result)
}

impl Batch {
    /// Nearest library package in the current ownership tree, including self.
    /// The file's source role is independent of this metamodel property.
    pub fn library_namespace(&self, mut element: Handle) -> Result<Option<Handle>> {
        loop {
            let item = self.session.store.get(element)?;
            if item.kind.is_a(Kind::LibraryPackage) {
                return Ok(Some(element));
            }
            let Some(parent) = item.parent else {
                return Ok(None);
            };
            element = parent;
        }
    }

    /// Whether the element belongs to a library package.
    pub fn is_library_element(&self, element: Handle) -> Result<bool> {
        Ok(self.library_namespace(element)?.is_some())
    }

    /// Whether the expression evaluates to a single true value on the target.
    /// An expression that cannot be evaluated at model level gives false.
    pub fn check_condition(&self, expression: Handle, target: Option<Handle>) -> Result<bool> {
        self.evaluate(expression, target)?.holds()
    }

    /// Whether the expression is true on the metaclass feature of an element.
    pub fn check_condition_on_metaclass_feature(
        &self,
        expression: Handle,
        element: Handle,
    ) -> Result<bool> {
        self.evaluate_on_metaclass_feature(expression, element)?
            .holds()
    }

    /// A Usage is referential exactly when it is not composite.
    pub fn is_reference(&self, usage: Handle) -> Result<bool> {
        self.session.store.narrow(usage, Kind::Usage)?;
        Ok(!self.boolean(usage, Field::IsComposite)?)
    }

    /// Bodies of the requirement's own Documentation, in declaration order.
    pub fn requirement_text(&self, requirement: Handle) -> Result<Vec<&str>> {
        let kind = self.kind(requirement)?;
        if !kind.is_a(Kind::RequirementDefinition) && !kind.is_a(Kind::RequirementUsage) {
            return Err(Error::WrongKind);
        }
        let mut bodies = Vec::new();
        for element in self.links(requirement, LinkProperty::OwnedElement)? {
            if self.kind(element)?.is_a(Kind::Documentation) {
                bodies.push(self.text(element, Field::Body)?.ok_or(Error::Missing)?);
            }
        }
        Ok(bodies)
    }

    /// The required direction of a parameter, independent of its stored value.
    pub fn parameter_direction(&self, membership: Handle) -> Result<&'static str> {
        let m = self
            .session
            .store
            .narrow(membership, Kind::ParameterMembership)?;
        Ok(if m.kind.is_a(Kind::ReturnParameterMembership) {
            "out"
        } else {
            "in"
        })
    }

    /// Queries about the model wait until its names are bound.
    pub(super) fn require_bound(&self) -> Result<()> {
        self.bound.then_some(()).ok_or(Error::Dirty)
    }

    pub(super) fn require_type(&self, receiver: Handle) -> Result<()> {
        self.session.store.narrow(receiver, Kind::Type)?;
        self.require_bound()
    }

    /// A direction is relative to the owning type and reverses at a conjugation.
    pub fn direction_of(&self, receiver: Handle, feature: Handle) -> Result<Option<&str>> {
        self.direction_of_excluding(receiver, feature, &[])
    }

    /// Exclusions remove paths through the given supertypes. An owned
    /// direction is available even when the receiver itself is excluded.
    pub fn direction_of_excluding(
        &self,
        receiver: Handle,
        feature: Handle,
        excluded: &[Handle],
    ) -> Result<Option<&str>> {
        self.require_type(receiver)?;
        self.session.store.narrow(feature, Kind::Feature)?;
        for &ty in excluded {
            self.session.store.narrow(ty, Kind::Type)?;
        }
        expand::direction_excluding(self, receiver, feature, excluded)
    }

    /// The first feature of the first owned input of a dot expression.
    pub fn source_target_feature(&self, expression: Handle) -> Result<Option<Handle>> {
        self.session
            .store
            .narrow(expression, Kind::FeatureChainExpression)?;
        for id in self.related_children(expression, false) {
            let member = self.session.store.get(id)?;
            if member.kind.is_a(Kind::FeatureMembership) {
                let input = member.target.ok_or(Error::Pending)?;
                if expand::direction(self, input) == Some("in") {
                    return self.first_nested_feature(input, false);
                }
            }
        }
        Ok(None)
    }

    /// Follow an owned reference subsetting, including the final feature
    /// of a chain. A usage with no reference subsetting has no such target.
    pub fn referenced_feature_target(&self, usage: Handle) -> Result<Option<Handle>> {
        self.session.store.narrow(usage, Kind::Usage)?;
        self.require_bound()?;
        let target = match self
            .links(usage, LinkProperty::OwnedReferenceSubsetting)?
            .first()
        {
            Some(&edge) => self.session.store.get(edge)?.target.ok_or(Error::Pending)?,
            None => {
                let Some(target) = self.omitted_succession_reference(usage)? else {
                    return Ok(None);
                };
                target
            }
        };
        self.feature_target(target)?.map(Some).ok_or(Error::Pending)
    }

    // Generated subsetting chains have no membership slot. Once the model
    // body is complete, their links are fixed. A transitive query must still
    // check the terminal feature and its generals.
    pub(super) fn supertypes_ready(&self, h: Handle) -> Result<bool> {
        Ok(self.installed(h)
            || (h.slot() >= self.details.len()
                && self.body_complete(h)
                // Generated Cartesian products are owned by TypeFeaturing.
                // Their typings and product subsettings install together.
                && (self.embedded_chain(h)?
                    || self.parent(h)?.is_some_and(|id| self.kind(id) == Ok(Kind::TypeFeaturing)))))
    }

    /// Direct generals, removing duplicates at the first occurrence.
    pub fn supertypes(&self, receiver: Handle, exclude_implied: bool) -> Result<Vec<Handle>> {
        self.require_type(receiver)?;
        if !exclude_implied
            && (!self.supertypes_ready(receiver)?
                || self.open_generals(receiver)
                || (self.has_unresolved() && self.open_default(receiver)?))
        {
            return Err(Error::Pending);
        }
        let mut edges = Vec::new();
        self.append_supertypes(receiver, exclude_implied, false, &mut edges)?;
        let mut types = Vec::new();
        for (next, _) in edges {
            let parent = next.ok_or(Error::Pending)?;
            if !types.contains(&parent) {
                types.push(parent);
            }
        }
        Ok(types)
    }

    /// Reflexive closure in breadth-first order. A diamond or cycle contributes
    /// each type once.
    pub fn all_supertypes(&self, receiver: Handle) -> Result<Vec<Handle>> {
        closure(receiver, |h| self.supertypes(h, false))
    }

    /// Whether this feature specializes a chain ending in first.second.
    pub fn subsets_chain(&self, feature: Handle, first: Handle, second: Handle) -> Result<bool> {
        for h in [feature, first, second] {
            self.session.store.narrow(h, Kind::Feature)?;
        }
        self.has_chain_general(feature, first, second, false)
    }

    pub(super) fn has_chain_general(
        &self,
        feature: Handle,
        first: Handle,
        second: Handle,
        explicit: bool,
    ) -> Result<bool> {
        self.require_type(feature)?;
        // subsetsChain is existential. An unresolved sibling cannot invalidate
        // a known suffix, but prevents a definitive negative answer.
        let mut pending = false;
        let mut seen = HashSet::new();
        let mut work = vec![(Some(feature), false)];
        while let Some((next, _)) = work.pop() {
            let Some(general) = next else {
                pending = true;
                continue;
            };
            if !seen.insert(general) {
                continue;
            }
            pending |=
                !explicit && (!self.supertypes_ready(general)? || self.open_generals(general));
            self.append_supertypes(general, explicit, false, &mut work)?;
            if !self.kind(general)?.is_a(Kind::Feature) {
                continue;
            }
            // Keep unresolved positions. Dropping one would shift its predecessor
            // into the suffix and could report a different chain as a match.
            let mut suffix = [None; 2];
            let mut length = 0;
            for id in self.owned_relationships(general, Kind::FeatureChaining) {
                suffix = [suffix[1], self.session.store.get(id)?.target];
                length += 1;
            }
            if length < 2 {
                continue;
            }
            if suffix == [Some(first), Some(second)] {
                return Ok(true);
            }
            pending |=
                suffix[0].is_none_or(|t| t == first) && suffix[1].is_none_or(|t| t == second);
        }
        if pending {
            Err(Error::Pending)
        } else {
            Ok(false)
        }
    }

    /// The conjugation owned by a Type. A separate declaration naming
    /// the same type does not establish ownership.
    pub fn owned_conjugator(&self, receiver: Handle) -> Result<Option<Handle>> {
        self.session.store.narrow(receiver, Kind::Type)?;
        Ok(self.related_children(receiver, false).find(|edge| {
            self.session.store.nodes()[edge.slot()]
                .kind
                .is_a(Kind::Conjugation)
        }))
    }

    /// Whether a Type has an owned conjugator, even if its target is pending.
    pub fn is_conjugated(&self, receiver: Handle) -> Result<bool> {
        Ok(self.owned_conjugator(receiver)?.is_some())
    }

    /// A conjugated receiver delegates specialization to the original type.
    /// An installed path proves a positive answer even before completion.
    pub fn specializes_type(&self, receiver: Handle, general: Handle) -> Result<bool> {
        self.require_type(receiver)?;
        self.session.store.narrow(general, Kind::Type)?;
        expand::specializes(self, self.specialization_source(receiver)?, general)
    }

    /// Like specializes_type, also using the retained completion plan for
    /// classifier defaults. After complete_memberships(receiver), uninstalled
    /// feature paths and unresolved generals can still leave the answer pending.
    pub fn specializes_in_scope(&self, receiver: Handle, general: Handle) -> Result<bool> {
        self.require_type(receiver)?;
        self.session.store.narrow(general, Kind::Type)?;
        self.planned_specialization(receiver, general)
    }

    pub(super) fn specialization_source(&self, mut receiver: Handle) -> Result<Handle> {
        let mut seen = HashSet::new();
        while let Some(edge) = self.owned_conjugator(receiver)? {
            if !seen.insert(receiver) {
                return Err(Error::Cycle);
            }
            receiver = self.session.store.get(edge)?.target.ok_or(Error::Pending)?;
        }
        Ok(receiver)
    }

    pub fn specializes_from_library(&self, receiver: Handle, name: &str) -> Result<bool> {
        self.require_type(receiver)?;
        match self.resolve_global_from(receiver, name)? {
            Some((target, _)) if self.kind(target)?.is_a(Kind::Type) => {
                self.specializes_in_scope(receiver, target)
            }
            _ => Ok(false),
        }
    }

    pub(super) fn redefinition_targets(
        &self,
        feature: Handle,
    ) -> impl Iterator<Item = Option<Handle>> + '_ {
        let separate = self.session.separate_edges(feature).iter().copied();
        let separate = separate.filter(|id| {
            let kind = self.session.store.nodes()[id.slot()].kind;
            kind.is_a(Kind::Redefinition)
        });
        self.owned_redefinition_targets(feature)
            .chain(separate.map(|id| self.session.store.nodes()[id.slot()].target))
    }

    // Without those that a declaration beside the feature states.
    pub(super) fn owned_redefinition_targets(
        &self,
        feature: Handle,
    ) -> impl Iterator<Item = Option<Handle>> + '_ {
        self.owned_relationships(feature, Kind::Redefinition)
            .map(|id| self.session.store.nodes()[id.slot()].target)
            .chain(
                self.completion_deferred(feature)
                    .then(|| self.session.role_redefinitions.get(&feature))
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|&t| Some(t)),
            )
    }

    // A membership scope installs the features that can mask members
    // of their owning type, including inferred redefinitions.
    // A generated snapshot has a complete body during model validation,
    // but no source slot in the membership installation set.
    pub(super) fn redefinitions_ready(&self, feature: Handle) -> Result<bool> {
        Ok(!self.open_redefinitions(feature)
            && (self.body_complete(feature)
                || self.installed(feature)
                || self
                    .owning_type(feature)?
                    .is_some_and(|owner| self.installed(owner))))
    }

    /// The feature itself followed by its directly and indirectly redefined
    /// features. Only owned redefinitions count.
    pub fn all_redefined_features(&self, feature: Handle) -> Result<Vec<Handle>> {
        self.session.store.narrow(feature, Kind::Feature)?;
        self.require_bound()?;
        closure(feature, |h| {
            if !self.redefinitions_ready(h)? {
                return Err(Error::Pending);
            }
            self.owned_redefinition_targets(h)
                .map(|target| target.ok_or(Error::Pending))
                .collect()
        })
    }

    /// All redefined features of a membership's element. A non-feature contributes none.
    pub fn all_redefined_features_of(
        &self,
        receiver: Handle,
        membership: Handle,
    ) -> Result<Vec<Handle>> {
        self.require_type(receiver)?;
        let member = self.session.store.narrow(membership, Kind::Membership)?;
        let element = member.target.ok_or(Error::Pending)?;
        if !self.kind(element)?.is_a(Kind::Feature) {
            return Ok(Vec::new());
        }
        // A feature membership requests the declaring type's scope.
        // For other memberships the partial plan indexes all uninstalled
        // redefinitions. A feature with no stored or planned edge stands alone.
        if !member.kind.is_a(Kind::FeatureMembership)
            && self.is_partially_expanded()
            && element.slot() < self.details.len()
            && !self.completion_deferred(element)
            && matches!(self.name_roles.get(), Some(Ok(roles)) if !roles.contains_key(&element))
            && self.owned_redefinition_targets(element).next().is_none()
        {
            return Ok(vec![element]);
        }
        self.all_redefined_features(element)
    }

    /// Mask redefined features using the original sequence of memberships.
    /// Keep surviving memberships in input order, including repeated entries.
    /// Two names of one feature do not remove each other.
    pub fn remove_redefined_features(
        &self,
        receiver: Handle,
        memberships: &[Handle],
    ) -> Result<Vec<Handle>> {
        self.require_type(receiver)?;
        let mut rows = VecDeque::with_capacity(memberships.len());
        let mut features = false;
        for &id in memberships {
            let item = self.session.store.narrow(id, Kind::Membership)?;
            let target = item.target.ok_or(Error::Pending)?;
            features |= self.kind(target)?.is_a(Kind::Feature);
            rows.push_back((id, target));
        }
        if features {
            if !self.supertypes_ready(receiver)? || self.open_generals(receiver) {
                return Err(Error::Pending);
            }
            let check = |h| {
                if !self.redefinitions_ready(h)?
                    || self.redefinition_targets(h).any(|t| t.is_none())
                {
                    return Err(Error::Pending);
                }
                Ok(())
            };
            self.session.remove_redefined_checked(
                Some(receiver),
                &mut rows,
                &mut true,
                Some(&check),
            )?;
        }
        Ok(rows.into_iter().map(|(id, _)| id).collect())
    }

    /// Redefinition is direct and owned. A subsetting alone is insufficient.
    pub fn redefines(&self, feature: Handle, redefined: Handle) -> Result<bool> {
        let store = &self.session.store;
        store.narrow(feature, Kind::Feature)?;
        store.narrow(redefined, Kind::Feature)?;
        self.require_bound()?;
        let mut pending = false;
        for target in self.owned_redefinition_targets(feature) {
            if target == Some(redefined) {
                return Ok(true);
            }
            pending |= target.is_none();
        }
        if pending || !self.redefinitions_ready(feature)? {
            Err(Error::Pending)
        } else {
            Ok(false)
        }
    }

    pub fn redefines_from_library(&self, feature: Handle, name: &str) -> Result<bool> {
        self.session.store.narrow(feature, Kind::Feature)?;
        match self.resolve_global_from(feature, name)? {
            Some((target, _)) if self.kind(target)?.is_a(Kind::Feature) => {
                self.redefines(feature, target)
            }
            _ => Ok(false),
        }
    }
}
