//! Result parameters, expression bindings and transition link bindings.
use super::expressions::InvocationTarget;
use super::inferred::{Deferred, TriggerReceiver, Undecided};
use super::{Batch, Field, Inferred};
use crate::{Error, Handle, Kind, Result};
use std::collections::HashSet;

impl Batch {
    // A reference may own an inline expression in a FeatureMembership.
    // Its generated result binding is never an operand.
    #[doc(hidden)]
    pub fn reference_member(&self, expression: Handle) -> Result<Option<Handle>> {
        for &id in self.children(expression)? {
            let item = self.session.store.get(id)?;
            if !item.kind.is_a(Kind::Membership) || item.kind.is_a(Kind::ParameterMembership) {
                continue;
            }
            if item.kind == Kind::OwningMembership {
                if let Some(t) = item.target {
                    if self.kind(t)? == Kind::BindingConnector && self.is_implied(t)? {
                        continue;
                    }
                }
            }
            return Ok(Some(id));
        }
        Ok(None)
    }

    // A classification may omit its first operand. The builder still creates
    // a reference expression for that slot, without a reference membership.
    // Other empty references have no implicit receiver.
    #[doc(hidden)]
    pub fn implicit_self_operand(&self, reference: Handle) -> Result<bool> {
        if self.reference_member(reference)?.is_some() {
            return Ok(false);
        }
        let Some(call) = self
            .structural_owner(reference)
            .and_then(|p| self.structural_owner(p))
        else {
            return Ok(false);
        };
        Ok(self.kind(call)? == Kind::OperatorExpression
            && matches!(
                self.scalar_text(call, Field::Operator),
                Some("@" | "istype" | "hastype" | "as")
            )
            && self.first_argument(call) == Ok(reference))
    }

    #[doc(hidden)]
    pub fn feature_referent(&self, expression: Handle) -> Result<Option<Handle>> {
        let Some(member) = self.reference_member(expression)? else {
            return Ok(None);
        };
        Ok(match self.session.store.get(member)?.target {
            Some(t) if self.kind(t)?.is_a(Kind::Feature) => Some(t),
            _ => None,
        })
    }

    /// The feature an expression refers to. A classification without a first
    /// operand tests Anything::self (KerML 7.4.9.2), which no membership names.
    pub(super) fn referent(&self, expression: Handle) -> Result<Option<Handle>> {
        let referent = self.feature_referent(expression)?;
        if referent.is_none() && self.implicit_self_operand(expression)? {
            let target = self.standard_target(&["Base", "Anything", "self"])?;
            return target.map(Some).ok_or(Error::Pending);
        }
        Ok(referent)
    }

    #[doc(hidden)]
    pub fn result_parameter(&self, expression: Handle) -> Result<Option<Handle>> {
        let mut result = None;
        for &id in self.children(expression)? {
            let item = self.session.store.get(id)?;
            if item.kind == Kind::ReturnParameterMembership {
                if result.is_some() {
                    return Ok(None);
                }
                result = item.target;
            }
        }
        Ok(result)
    }

    // A first membership with no target still precedes every inherited
    // return. Keep absence of the membership distinct from an empty slot.
    #[doc(hidden)]
    pub fn first_owned_return(&self, h: Handle) -> Option<Handle> {
        self.owned_relationships(h, Kind::ReturnParameterMembership)
            .next()
    }

    #[doc(hidden)]
    pub fn effective_result(&self, h: Handle) -> Result<Option<Handle>> {
        if let Some(m) = self.first_owned_return(h) {
            return Ok(self.session.store.get(m)?.target);
        }
        if let Some(t) = self.inherited_result(h)? {
            return Ok(Some(t));
        }
        // A pending general or redefinition can change the first
        // inherited return in membership order.
        Ok(self.settled_inheritance(h)?.and_then(|members| {
            members.into_iter().find_map(|(m, t)| {
                (self.session.store.nodes()[m.slot()].kind == Kind::ReturnParameterMembership)
                    .then_some(t)
            })
        }))
    }

    // A return is never a receiver, even if its direction was edited.
    fn trigger_input(&self, feature: Handle) -> bool {
        super::expand::input(self, feature)
            && self.owning_relationship(feature).is_some_and(|m| {
                self.session.store.nodes()[m.slot()].kind != Kind::ReturnParameterMembership
            })
    }

    // Both signatures start with an input. An invocation's local return
    // can occupy the second position ahead of its inherited receiver.
    fn second_parameter(&self, owner: Handle) -> Result<Option<Handle>> {
        let mut first = None;
        for &id in self.children(owner)? {
            let item = self.session.store.get(id)?;
            if item.kind.is_a(Kind::FeatureMembership) {
                let Some(t) = item.target else {
                    return Ok(None);
                };
                if self.scalar_text(t, Field::Direction).is_some() {
                    if first.is_some() {
                        return Ok(Some(t));
                    }
                    if !self.trigger_input(t) {
                        return Ok(None);
                    }
                    first = Some(t);
                }
            }
        }
        for (m, t) in self.session.inherited(owner)? {
            if self.kind(m)?.is_a(Kind::FeatureMembership)
                && self.scalar_text(t, Field::Direction).is_some()
                && Some(t) != first
            {
                if first.is_some() {
                    return Ok(Some(t));
                }
                if !self.trigger_input(t) {
                    return Ok(None);
                }
                first = Some(t);
            }
        }
        Ok(None)
    }

    pub(super) fn trigger_binding(
        &self,
        owner: Handle,
        rows: &mut Vec<Inferred>,
        triggers: &mut Vec<TriggerReceiver>,
    ) -> Result<()> {
        let invocation = match self.action_argument(owner, 1) {
            Ok(Some(expr)) if self.kind(expr)? == Kind::TriggerInvocationExpression => expr,
            Ok(_) | Err(Error::Pending | Error::WrongKind) => return Ok(()),
            Err(error) => return Err(error),
        };
        let (Some(receiver), Some(target)) = (
            self.second_parameter(owner)?,
            self.second_parameter(invocation)?,
        ) else {
            return Ok(());
        };
        // The second parameter must also be the action's second owned
        // input. Removing that input can expose an inherited declaration.
        if self.input_parameter(owner, 2)? != Some(receiver) || !self.trigger_input(receiver) {
            return Ok(());
        }
        if self.trigger_input(target) {
            return self.propose_binding(owner, receiver, target, rows);
        }
        // Only a known receiver role justifies inserting an omitted input
        // before the result. Leave other positional outputs alone.
        if self.result_parameter(invocation)? != Some(target) {
            return Ok(());
        }
        let Some(function) = self.trigger_function(invocation)? else {
            return Ok(());
        };
        let Some(role) = self.second_parameter(function)? else {
            return Ok(());
        };
        if self.name(role)? != "receiver"
            || !self.trigger_input(role)
            || self
                .structural_owner(invocation)
                .and_then(|f| self.structural_owner(f))
                != Some(owner)
        {
            return Ok(());
        }
        // An editor can append the receiver after the result. Preserve
        // source order and avoid generating a second redefinition.
        for input in self.owned_members_of_kind(invocation, Kind::FeatureMembership, Kind::Feature)
        {
            if self.redefinition_targets(input).any(|t| t == Some(role)) {
                if self.trigger_input(input) {
                    return self.propose_binding(owner, receiver, input, rows);
                }
                return Ok(());
            }
        }
        triggers.push(TriggerReceiver {
            owner,
            call: invocation,
            receiver,
            role,
        });
        Ok(())
    }

    pub(super) fn result_binding(
        &self,
        h: Handle,
        rows: &mut Vec<Inferred>,
        deferred: &mut Deferred,
    ) -> Result<()> {
        let mut members = self
            .owned_relationships(h, Kind::ResultExpressionMembership)
            .peekable();
        if members.peek().is_none() {
            return Ok(());
        }
        // The absence of a function return is conclusive only once
        // every general and redefinition has been resolved.
        let function = self.kind(h)?.is_a(Kind::Function);
        if function
            && self
                .owned_relationships(h, Kind::ReturnParameterMembership)
                .next()
                .is_none()
            && self.settled_inheritance(h)?.is_none()
        {
            deferred.feature(h);
            return Ok(());
        }
        let Some(target) = self.effective_result(h)? else {
            if !function {
                deferred.feature(h);
            }
            return Ok(());
        };
        for id in members {
            let item = self.session.store.get(id)?;
            let source = match item.target {
                Some(expr) => self.effective_result(expr)?,
                None => None,
            };
            if let Some(source) = source {
                self.propose_binding(h, source, target, rows)?;
            } else {
                deferred.feature(h);
            }
        }
        Ok(())
    }

    pub(super) fn chain_roles(
        &self,
        h: Handle,
        default: Option<Handle>,
        pairs: &mut Vec<(Handle, Handle)>,
        deferred: &mut Deferred,
    ) -> Result<()> {
        // A missing parameter is pending. One that is not an input, however,
        // supplies no source target.
        self.first_target(h, Kind::ParameterMembership)?;
        let Some(source) = self.source_target_feature(h)? else {
            return Ok(());
        };
        let target = self.feature_referent(h)?;
        // A missing receiver leaves both source-target redefinitions open.
        // On a known receiver a settled miss still allows the library role.
        if target.is_none() {
            match self.chain_source(h) {
                Ok(_) => {}
                Err(Error::Pending | Error::Cycle) => {
                    deferred.generals(source);
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
        }
        if let Some(general) = default {
            if self.kind(general)?.is_a(Kind::Feature) {
                pairs.push((source, general));
            }
        }
        if let Some(t) = target {
            if Some(t) != default {
                pairs.push((source, t));
            }
        }
        Ok(())
    }

    // Before installation, a result can specialize a general supplied by
    // this same plan. Casts already carry their own FeatureTyping.
    fn argument_generals(&self, result: Handle, todo: &mut Vec<Option<Handle>>) -> Result<()> {
        let Some(expr) = self.owner_through(result, Kind::ReturnParameterMembership, Kind::Type)
        else {
            return Ok(());
        };
        let kind = self.kind(expr)?;
        if !kind.is_a(Kind::Function) && !kind.is_a(Kind::Expression) {
            return Ok(());
        }
        // checkFeatureResultRedefinition applies independently to each
        // direct general. An open branch can withhold the provisional
        // parameter roles even when another branch proves Array.
        for id in self.owned_relationships(expr, Kind::Specialization) {
            let Some(parent) = self.session.store.get(id)?.target else {
                todo.push(None);
                continue;
            };
            let k = self.kind(parent)?;
            if k.is_a(Kind::Function) || k.is_a(Kind::Expression) {
                todo.push(self.effective_result(parent)?);
            }
        }
        let general = match kind {
            Kind::SelectExpression => self.effective_result(self.first_argument(expr)?)?,
            Kind::ConstructorExpression if !self.explicit_specialization(result)? => {
                self.instantiated_type(expr)?
            }
            Kind::FeatureReferenceExpression | Kind::FeatureChainExpression => {
                self.feature_referent(expr)?
            }
            Kind::InvocationExpression => match self.invocation_target(expr)? {
                InvocationTarget::Function(callee) => self.effective_result(callee)?,
                InvocationTarget::Performed(callee) => Some(callee),
            },
            _ => return Ok(()),
        };
        todo.push(general);
        Ok(())
    }

    // KerML 8.3.4.8.6. Walk the first argument's result once, including
    // nested selections and valuations. A known path wins over open paths.
    #[doc(hidden)]
    pub fn array_argument(&self, result: Handle, array: Handle) -> Result<bool> {
        if !self.kind(array)?.is_a(Kind::DataType) {
            return Ok(false);
        }
        let mut seen = HashSet::new();
        let mut todo = vec![Some(result)];
        let mut pending = false;
        while let Some(next) = todo.pop() {
            let Some(h) = next else {
                pending = true;
                continue;
            };
            if h == array {
                return Ok(true);
            }
            if !seen.insert(h) {
                continue;
            }
            todo.extend(self.session.inheritance_generals(h)?.into_iter().map(Some));
            for id in self.related_children(h, false) {
                let edge = self.session.store.get(id)?;
                if edge.target.is_none()
                    && ((edge.kind.is_a(Kind::Specialization) && edge.source == Some(h))
                        || edge.kind.is_a(Kind::Conjugation)
                        || edge.kind == Kind::FeatureChaining)
                {
                    pending = true;
                }
                // A valuation's projected chain specializes its last link.
                if edge.kind == Kind::FeatureValue && self.specializes_value(h)? {
                    todo.push(match edge.target {
                        Some(value) => self.effective_result(value)?,
                        None => None,
                    });
                }
            }
            match self.argument_generals(h, &mut todo) {
                Ok(()) => {}
                Err(Error::Pending) => pending = true,
                Err(error) => return Err(error),
            }
        }
        if pending {
            Err(Error::Pending)
        } else {
            Ok(false)
        }
    }

    pub(super) fn result_edges(
        &self,
        h: Handle,
        kind: Kind,
        array: Option<Handle>,
        rows: &mut Vec<Inferred>,
        deferred: &mut Deferred,
    ) -> Result<()> {
        let Some(result) = self.result_parameter(h)? else {
            return Ok(());
        };
        let candidate = match kind {
            Kind::InvocationExpression => {
                let callee = match self.invocation_target(h) {
                    Ok(InvocationTarget::Function(_)) => return Ok(()),
                    Ok(InvocationTarget::Performed(callee)) => callee,
                    Err(Error::Pending) => {
                        deferred.general(h, Undecided::General);
                        deferred.generals(result);
                        return Ok(());
                    }
                    Err(e) => return Err(e),
                };
                self.propose_binding(h, h, result, rows)?;
                // A classifier already contributes the result's FeatureTyping.
                // A feature-valued invocation instead subsets the called feature.
                if !self.kind(callee)?.is_a(Kind::Feature) {
                    return Ok(());
                }
                callee
            }
            Kind::FeatureReferenceExpression => {
                let referent = self.feature_referent(h)?;
                // The binding and result subsetting share the implicit
                // referent of an omitted classification operand.
                let source = if referent.is_none() && self.implicit_self_operand(h)? {
                    self.standard_target(&["Base", "Anything", "self"])?
                } else {
                    referent
                };
                let Some(source) = source else {
                    return Ok(());
                };
                if !self.kind(source)?.is_a(Kind::Feature) {
                    return Ok(());
                }
                if source != result {
                    self.propose_binding(h, source, result, rows)?;
                }
                source
            }
            Kind::SelectExpression | Kind::IndexExpression => {
                let sequence = match self.first_argument(h) {
                    Ok(v) => v,
                    Err(Error::Pending) => return Ok(()),
                    Err(other) => return Err(other),
                };
                let Some(t) = self.effective_result(sequence)? else {
                    return Ok(());
                };
                if let (Kind::IndexExpression, Some(array)) = (kind, array) {
                    match self.array_argument(t, array) {
                        Ok(true) => return Ok(()),
                        Ok(false) => {}
                        Err(Error::Pending) => {
                            deferred.general(result, Undecided::General);
                            return Ok(());
                        }
                        Err(error) => return Err(error),
                    }
                }
                t
            }
            _ => return Ok(()),
        };
        if candidate != result {
            rows.push(Inferred::direct(Kind::Subsetting, result, candidate));
        }
        Ok(())
    }

    pub(super) fn transition_bindings(
        &self,
        owner: Handle,
        rows: &mut Vec<Inferred>,
    ) -> Result<()> {
        // checkTransitionUsageSuccessionBindingConnector names the inherited
        // feature.
        let link = self.standard_target(&[
            "TransitionPerformances",
            "TransitionPerformance",
            "transitionLink",
        ])?;
        if let Some(target) = link.filter(|&t| self.kind(t).is_ok_and(|k| k.is_a(Kind::Feature))) {
            for &id in self.children(owner)? {
                let child = self.session.store.get(id)?;
                if !child.kind.is_a(Kind::OwningMembership) {
                    continue;
                }
                if let Some(source) = child.target {
                    if self.kind(source)?.is_a(Kind::Succession) {
                        self.propose_binding(owner, source, target, rows)?;
                        break;
                    }
                }
            }
        }
        if let (Some(source), Some(target)) = (
            self.transition_source(owner)?,
            self.first_nested_feature(owner, true)?,
        ) {
            self.propose_binding(owner, source, target, rows)?;
        }
        Ok(())
    }
}
