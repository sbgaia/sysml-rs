//! Roles selected by membership, with inheritance and redefinition applied
//! before selecting a role. A framed concern is the owned usage. A verified
//! requirement or rendering can refer to a separate usage.
use super::{Batch, Field, LinkProperty};
use crate::{Error, Handle, Kind, Result};

impl Batch {
    pub(super) fn own_role_feature(&self, owner: Handle, kind: Kind) -> Result<Option<Handle>> {
        for &id in self.children(owner)? {
            let item = self.session.store.get(id)?;
            if item.kind.is_a(kind) {
                return Ok(item.target);
            }
        }
        Ok(None)
    }

    fn role_members(&self, owner: Handle, role: Kind) -> Result<impl Iterator<Item = Handle> + '_> {
        // Positional redefinitions can suppress inherited members.
        self.require_bound()?;
        if !self.installed(owner) {
            return Err(Error::Pending);
        }
        let nodes = self.session.store.nodes();
        Ok(self
            .type_links(owner, LinkProperty::FeatureMembership)?
            .into_iter()
            .filter(move |h| nodes[h.slot()].kind.is_a(role)))
    }

    pub(super) fn role_features(
        &self,
        owner: Handle,
        role: Kind,
        expected: Kind,
    ) -> Result<Vec<Handle>> {
        let nodes = self.session.store.nodes();
        Ok(self
            .role_members(owner, role)?
            .filter_map(|m| nodes[m.slot()].target)
            .filter(|t| nodes[t.slot()].kind.is_a(expected))
            .collect())
    }

    pub(super) fn first_role(
        &self,
        owner: Handle,
        role: Kind,
        expected: Kind,
    ) -> Result<Option<Handle>> {
        self.require_bound()?;
        // An explicit member precedes inherited members even when
        // completion is waiting on the result of an expression.
        let feature = match self.own_role_feature(owner, role)? {
            Some(feature) => Some(feature),
            None => self
                .role_members(owner, role)?
                .next()
                .and_then(|m| self.session.store.nodes()[m.slot()].target),
        };
        Ok(feature.filter(|t| self.session.store.nodes()[t.slot()].kind.is_a(expected)))
    }

    pub(super) fn referenced_usage(
        &self,
        membership: Handle,
        expected: Kind,
    ) -> Result<Option<Handle>> {
        let nodes = self.session.store.nodes();
        let Some(owned) = nodes[membership.slot()].target else {
            return Ok(None);
        };
        self.usage_target(owned, expected)
    }

    pub(super) fn usage_target(&self, usage: Handle, expected: Kind) -> Result<Option<Handle>> {
        if !self.kind(usage)?.is_a(expected) {
            return Ok(None);
        }
        let target = self.referenced_feature_target(usage)?.unwrap_or(usage);
        Ok(self.kind(target)?.is_a(expected).then_some(target))
    }

    pub(super) fn included_use_cases(&self, case: Handle) -> Result<Vec<Handle>> {
        self.require_bound()?;
        let mut cases = Vec::new();
        // Only owned includes count, even when the case has a definition.
        for feature in self.links(case, LinkProperty::OwnedMember(Kind::FeatureMembership))? {
            if self.kind(feature)? == Kind::IncludeUseCaseUsage {
                cases.extend(self.usage_target(feature, Kind::UseCaseUsage)?);
            }
        }
        super::structure::distinct(&mut cases);
        Ok(cases)
    }

    // A membership scope does not guarantee that referenced usages or
    // bindings on another type have been installed.
    fn require_role_dependencies(&self) -> Result<()> {
        self.require_bound()?;
        if !self.is_expanded() {
            return Err(Error::Pending);
        }
        Ok(())
    }

    pub(super) fn satisfying_feature(&self, witness: Handle) -> Result<Option<Handle>> {
        if self.is_partially_expanded()
            && self
                .own_role_feature(witness, Kind::SubjectMembership)?
                .is_none()
        {
            return Err(Error::Pending);
        }
        let Some(subject) = self.first_role(witness, Kind::SubjectMembership, Kind::Usage)? else {
            return Ok(None);
        };
        // A by-clause supplies the bound value on the owned subject. Of a path
        // a.x it is the whole path: x alone belongs to every such part.
        if self.owning_type(subject)? == Some(witness) {
            for id in self.related_children(subject, false) {
                let edge = self.session.store.get(id)?;
                if edge.kind == Kind::FeatureValue && !self.flag(id, Field::IsDefault) {
                    let expression = edge.target.ok_or(Error::Pending)?;
                    if self.kind(expression)? != Kind::FeatureReferenceExpression {
                        return Ok(None);
                    }
                    let value = self.feature_referent(expression)?.ok_or(Error::Pending)?;
                    let known = self.feature_target(value)?.is_some();
                    return known.then_some(Some(value)).ok_or(Error::Pending);
                }
            }
        }
        // An omitted subject can acquire an implicit binding. The first
        // binding involving the subject determines the satisfying feature.
        for binding in self.links(witness, LinkProperty::OwnedMember(Kind::OwningMembership))? {
            if self.kind(binding)?.is_a(Kind::BindingConnector) {
                let ends = self.links(binding, LinkProperty::RelatedElement)?;
                if ends.contains(&subject) {
                    return Ok(ends.into_iter().find(|&end| end != subject));
                }
            }
        }
        Ok(None)
    }

    pub(super) fn view_rendering(&self, view: Handle) -> Result<Option<Handle>> {
        self.require_role_dependencies()?;
        let Some(member) = self
            .role_members(view, Kind::ViewRenderingMembership)?
            .next()
        else {
            return Ok(None);
        };
        self.referenced_usage(member, Kind::RenderingUsage)
    }

    pub(super) fn verified_requirements(&self, case: Handle) -> Result<Vec<Handle>> {
        self.require_role_dependencies()?;
        let mut verified = Vec::new();
        if let Some(objective) =
            self.first_role(case, Kind::ObjectiveMembership, Kind::RequirementUsage)?
        {
            for member in self.role_members(objective, Kind::RequirementVerificationMembership)? {
                verified.extend(self.referenced_usage(member, Kind::RequirementUsage)?);
            }
            super::structure::distinct(&mut verified);
        }
        Ok(verified)
    }

    pub(super) fn viewpoint_stakeholders(&self, viewpoint: Handle) -> Result<Vec<Handle>> {
        self.require_role_dependencies()?;
        let mut stakeholders = Vec::new();
        for concern in
            self.role_features(viewpoint, Kind::FramedConcernMembership, Kind::ConcernUsage)?
        {
            stakeholders.extend(self.role_features(
                concern,
                Kind::StakeholderMembership,
                Kind::PartUsage,
            )?);
        }
        super::structure::distinct(&mut stakeholders);
        Ok(stakeholders)
    }
}
