//! Action inputs are owned features. The payload of an accept action,
//! in contrast, is the first directed feature and can be inherited.
use super::{expand, Batch, Field, LinkProperty};
use crate::{defaults::Facts, Error, Handle, Kind, Result};

#[doc(hidden)]
pub enum AssignmentReferent {
    Found { membership: Handle, feature: Handle },
    Unresolved(Handle),
    Invalid(Handle),
}

impl Batch {
    // A qualified assignment can own its referent chain. Its parameters
    // and its own multiplicity are never the feature being assigned.
    #[doc(hidden)]
    pub fn assignment_referent(&self, action: Handle) -> Result<AssignmentReferent> {
        let mut invalid = None;
        let mut unresolved = None;
        for membership in self.owned_relationships(action, Kind::Membership) {
            let item = self.session.store.get(membership)?;
            if item.kind.is_a(Kind::FeatureMembership) {
                continue;
            }
            let Some(feature) = item.target else {
                unresolved.get_or_insert(membership);
                continue;
            };
            let kind = self.kind(feature)?;
            if kind.is_a(Kind::Multiplicity) {
                continue;
            }
            if kind.is_a(Kind::Feature) && !kind.is_a(Kind::MetadataFeature) {
                return Ok(AssignmentReferent::Found {
                    membership,
                    feature,
                });
            }
            invalid.get_or_insert(membership);
        }
        Ok(match unresolved {
            Some(membership) => AssignmentReferent::Unresolved(membership),
            None => AssignmentReferent::Invalid(invalid.unwrap_or(action)),
        })
    }

    #[doc(hidden)]
    pub fn action_inputs(&self, action: Handle) -> Result<impl Iterator<Item = Handle> + '_> {
        self.session.store.narrow(action, Kind::ActionUsage)?;
        let nodes = self.session.store.nodes();
        Ok(self.related_children(action, false).filter_map(move |id| {
            let member = &nodes[id.slot()];
            let feature = member.target?;
            (member.kind.is_a(Kind::FeatureMembership) && expand::input(self, feature))
                .then_some(feature)
        }))
    }

    /// The action's own input and inout features, in declaration order.
    pub fn input_parameters(&self, action: Handle) -> Result<Vec<Handle>> {
        Ok(self.action_inputs(action)?.collect())
    }

    /// One-based, following ActionUsage::inputParameter. Zero and positions
    /// beyond the last input have no corresponding parameter.
    pub fn input_parameter(&self, action: Handle, i: usize) -> Result<Option<Handle>> {
        let mut inputs = self.action_inputs(action)?;
        Ok(i.checked_sub(1).and_then(|index| inputs.nth(index)))
    }

    // The optional third input, which is an else action only if it is an
    // action. Owned inputs are known as soon as the source is built.
    pub(super) fn if_action_else(&self, action: Handle) -> Result<Option<Handle>> {
        let Some(input) = self.input_parameter(action, 3)? else {
            return Ok(None);
        };
        Ok(self.kind(input)?.is_a(Kind::ActionUsage).then_some(input))
    }

    /// Value expression supplied for a one-based owned input, if any.
    pub fn action_argument(&self, action: Handle, i: usize) -> Result<Option<Handle>> {
        let Some(input) = self.input_parameter(action, i)? else {
            return Ok(None);
        };
        for id in self.related_children(input, false) {
            let edge = self.session.store.get(id)?;
            if edge.kind == Kind::FeatureValue {
                let value = edge.target.ok_or(Error::Pending)?;
                self.session.store.narrow(value, Kind::Expression)?;
                return Ok(Some(value));
            }
        }
        Ok(None)
    }

    fn action_context(&self, action: Handle) -> Result<Facts> {
        let owner = self.owning_type(action)?;
        let member = self.parent(action)?;
        Ok(Facts {
            composite: self.boolean(action, Field::IsComposite)?,
            owner: owner.map(|o| self.kind(o)).transpose()?,
            membership: member.map(|m| self.kind(m)).transpose()?,
            do_action: member.is_some_and(|m| {
                m.slot() < self.details.len() && self.scalar_text(m, Field::Kind) == Some("do")
            }),
            parallel_owner: owner
                .map(|o| self.read_boolean(o, Field::IsParallel, false))
                .transpose()?,
            ..Facts::default()
        })
    }

    /// Composite action of an action usage or definition, excluding entry and exit.
    pub fn is_subaction_usage(&self, action: Handle) -> Result<bool> {
        self.session.store.narrow(action, Kind::ActionUsage)?;
        Ok(self.action_context(action)?.is_subaction())
    }

    /// Composite substate of a parallel or exclusive state.
    pub fn is_substate_usage(&self, state: Handle, is_parallel: bool) -> Result<bool> {
        self.session.store.narrow(state, Kind::StateUsage)?;
        self.action_context(state)?
            .is_substate(is_parallel)
            .ok_or(Error::Pending)
    }

    /// The source feature itself, preserving a chain when the source is nested.
    pub fn transition_source_feature(&self, transition: Handle) -> Result<Option<Handle>> {
        self.session
            .store
            .narrow(transition, Kind::TransitionUsage)?;
        self.require_bound()?;
        Ok(self
            .checked_transition_source(transition)?
            .map(|(feature, _)| feature))
    }

    // The target of the transition is the action at the end of the
    // succession's first target feature, including a nested feature chain.
    pub(super) fn transition_target(&self, transition: Handle) -> Result<Option<Handle>> {
        let Some(succession) = crate::views::transition_usage::succession(self, transition)? else {
            return Ok(None);
        };
        // A missing source leaves the target of the succession as it is.
        let targets = self.links(succession, LinkProperty::End(Field::Target))?;
        let Some(&first) = targets.first() else {
            return Ok(None);
        };
        let action = self.feature_target(first)?.ok_or(Error::Pending)?;
        Ok(self.kind(action)?.is_a(Kind::ActionUsage).then_some(action))
    }

    /// Trigger actions in their declaration order.
    pub fn trigger_actions(&self, transition: Handle) -> Result<Vec<Handle>> {
        self.session
            .store
            .narrow(transition, Kind::TransitionUsage)?;
        Ok(self
            .owned_role_targets(
                transition,
                Kind::TransitionFeatureMembership,
                "trigger",
                Kind::AcceptActionUsage,
            )?
            .collect())
    }

    /// Whether this accept action is one of its owning transition's triggers.
    pub fn is_trigger_action(&self, accept: Handle) -> Result<bool> {
        self.session.store.narrow(accept, Kind::AcceptActionUsage)?;
        let Some(owner) = self.owning_type(accept)? else {
            return Ok(false);
        };
        Ok(self.kind(owner)?.is_a(Kind::TransitionUsage)
            && self.trigger_actions(owner)?.contains(&accept))
    }

    /// First directed parameter of an accept action. An explicitly owned
    /// parameter has precedence even if its type has yet to resolve.
    pub fn payload_parameter(&self, accept: Handle) -> Result<Option<Handle>> {
        self.session.store.narrow(accept, Kind::AcceptActionUsage)?;
        let first = if let Some(feature) = self.first_nested_feature(accept, true)? {
            Some(feature)
        } else {
            self.require_bound()?;
            if !self.is_expanded() {
                return Err(Error::Pending);
            }
            self.links(accept, LinkProperty::DirectedFeature)?
                .first()
                .copied()
        };
        if let Some(feature) = first {
            self.session.store.narrow(feature, Kind::ReferenceUsage)?;
        }
        Ok(first)
    }

    /// Payload parameter of the transition's first trigger, if it has one.
    pub fn trigger_payload_parameter(&self, transition: Handle) -> Result<Option<Handle>> {
        match self.trigger_actions(transition)?.first() {
            Some(&trigger) => self.payload_parameter(trigger),
            None => Ok(None),
        }
    }
}
