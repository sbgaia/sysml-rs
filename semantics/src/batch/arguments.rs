//! Constructor arguments redefine public features in argument order.
//! Assignment actions supply two nested write features.
use super::{Batch, Field, Inferred, LinkProperty, Visibility};
use crate::{Handle, Kind, Result};

impl Batch {
    /// Expressions supplying the inputs of an invocation or the features of
    /// a constructed value, in declaration order. Omitted values leave no slot.
    pub fn arguments(&self, h: Handle) -> Result<Vec<Handle>> {
        let target = self.instantiated_type(h)?;
        // An edit clears the target until the next binding. That is not an
        // invocation without arguments.
        self.require_bound()?;
        let Some(target) = target else {
            return Ok(Vec::new());
        };
        let (owner, selector) = if self.kind(h)?.is_a(Kind::ConstructorExpression) {
            let Some(result) = self.result(h)? else {
                return Ok(Vec::new());
            };
            (result, LinkProperty::Feature)
        } else {
            (h, LinkProperty::Input)
        };
        let targets = self.links(target, selector)?;
        let mut supplied = Vec::new();
        for feature in self.links(owner, LinkProperty::OwnedMember(Kind::FeatureMembership))? {
            for id in self.related_children(feature, false) {
                let edge = self.session.store.get(id)?;
                if edge.kind == Kind::FeatureValue {
                    if let Some(value) = edge.target {
                        supplied.push((feature, value));
                    }
                    break;
                }
            }
        }
        let mut values = Vec::new();
        for parameter in targets {
            for &(feature, value) in &supplied {
                if self.redefines(feature, parameter)? {
                    values.push(value);
                }
            }
        }
        Ok(values)
    }

    // A named argument keeps its ordinal, but never acquires an additional
    // positional target. This also applies to an unresolved named argument.
    pub(super) fn named_argument(&self, feature: Handle) -> Result<bool> {
        for edge in self.owned_relationships(feature, Kind::Redefinition) {
            if !self.is_implied(edge)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    #[doc(hidden)]
    pub fn public_features(&self, owner: Handle) -> Result<Vec<Handle>> {
        let mut features = Vec::new();
        for id in self.owned_relationships(owner, Kind::FeatureMembership) {
            let item = self.session.store.get(id)?;
            if item.visibility == Visibility::Public {
                features.extend(item.target);
            }
        }
        for (m, t) in self.session.inherited(owner)? {
            let item = self.session.store.get(m)?;
            if item.kind.is_a(Kind::FeatureMembership) && item.visibility == Visibility::Public {
                features.push(t);
            }
        }
        Ok(features)
    }

    pub(super) fn constructor_arguments(
        &self,
        constructor: Handle,
        rows: Option<&mut Vec<Inferred>>,
        pairs: &mut Vec<(Handle, Handle)>,
    ) -> Result<()> {
        let Some(result) = self.result_parameter(constructor)? else {
            return Ok(());
        };
        let Some(instantiated) = self.instantiated_type(constructor)? else {
            return Ok(());
        };
        // The result of constructing a feature subsets that feature.
        // Classifier targets are handled with the other implied typings.
        if let Some(rows) = rows {
            if self.kind(instantiated)?.is_a(Kind::Feature)
                && !self.explicit_specialization(result)?
            {
                rows.push(Inferred::direct(Kind::Subsetting, result, instantiated));
            }
        }
        let mut arguments = vec![];
        for m in self.owned_relationships(result, Kind::FeatureMembership) {
            arguments.extend(self.session.store.get(m)?.target);
        }
        if !arguments.is_empty() {
            for (argument, target) in arguments
                .into_iter()
                .zip(self.public_features(instantiated)?)
            {
                if !self.named_argument(argument)? {
                    pairs.push((argument, target));
                }
            }
        }
        Ok(())
    }

    /// The feature that the position of an argument of a constructor sets.
    pub(super) fn positional_target(&self, argument: Handle) -> Result<Option<Handle>> {
        let owner = self.structural_owner(argument);
        let Some(call) = owner.map(|h| self.constructor_of(h)).transpose()?.flatten() else {
            return Ok(None);
        };
        let mut pairs = Vec::new();
        self.constructor_arguments(call, None, &mut pairs)?;
        let own = pairs.into_iter().find(|&(feature, _)| feature == argument);
        Ok(own.map(|(_, target)| target))
    }

    #[doc(hidden)]
    pub fn first_nested_feature(&self, owner: Handle, directed: bool) -> Result<Option<Handle>> {
        for &id in self.children(owner)? {
            let item = self.session.store.get(id)?;
            if item.kind.is_a(Kind::FeatureMembership) {
                if let Some(t) = item.target {
                    if !directed || self.scalar_text(t, Field::Direction).is_some() {
                        return Ok(Some(t));
                    }
                }
            }
        }
        Ok(None)
    }

    fn assignment_start(&self, assignment: Handle) -> Result<Option<Handle>> {
        match self.first_nested_feature(assignment, true)? {
            Some(target) => self.first_nested_feature(target, false),
            None => Ok(None),
        }
    }

    /// The nested parameter that redefines the assigned feature.
    pub(super) fn accessed_feature(&self, assignment: Handle) -> Result<Option<Handle>> {
        match self.assignment_start(assignment)? {
            Some(start) => self.first_nested_feature(start, false),
            None => Ok(None),
        }
    }

    pub(super) fn assignment_arguments(
        &self,
        assignment: Handle,
        pairs: &mut Vec<(Handle, Handle)>,
    ) -> Result<()> {
        let Some(start) = self.assignment_start(assignment)? else {
            return Ok(());
        };
        let role = [
            "FeatureReferencingPerformances",
            "FeatureAccessPerformance",
            "onOccurrence",
            "startingAt",
            "accessedFeature",
        ];
        if let Some(g) = self.standard_target(&role[..4])? {
            if self.kind(g)?.is_a(Kind::Feature) {
                pairs.push((start, g));
            }
        }
        let Some(feature) = self.first_nested_feature(start, false)? else {
            return Ok(());
        };
        if let Some(g) = self.standard_target(&role)? {
            if self.kind(g)?.is_a(Kind::Feature) {
                pairs.push((feature, g));
            }
        }
        if let Some(t) = self.feature_referent(assignment)? {
            pairs.push((feature, t));
        }
        Ok(())
    }
}
