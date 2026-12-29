//! Determine the receiver of a member reference from its model edges.
//! An unknown receiver stays pending so outer names cannot capture the site.
use super::{Batch, Field, Site};
use crate::{Error, Handle, Kind, Result};

/// What an invocation calls. The result of a function call is that of the
/// function. Any other type is performed itself (KerML 8.3.4.8.8), whether
/// or not it is the behavior that validation asks for.
#[doc(hidden)]
pub enum InvocationTarget {
    Function(Handle),
    Performed(Handle),
}

impl Batch {
    #[doc(hidden)]
    pub fn first_target(&self, parent: Handle, kind: Kind) -> Result<Handle> {
        for &edge in self.children(parent)? {
            let item = self.session.store.get(edge)?;
            if item.kind == kind {
                return item.target.ok_or(Error::Pending);
            }
        }
        Err(Error::Pending)
    }

    /// The feature's own FeatureValue relationship, including a default or
    /// initial value. This direct read does not follow redefinitions or
    /// require binding. Multiple declarations return [Error::Duplicate].
    pub fn owned_feature_value(&self, feature: Handle) -> Result<Option<Handle>> {
        self.session.store.narrow(feature, Kind::Feature)?;
        let mut values = self.owned_relationships(feature, Kind::FeatureValue);
        let value = values.next();
        if values.next().is_some() {
            return Err(Error::Duplicate);
        }
        Ok(value)
    }

    #[doc(hidden)]
    pub fn first_argument(&self, expression: Handle) -> Result<Handle> {
        let parameter = self.first_target(expression, Kind::ParameterMembership)?;
        self.first_target(parameter, Kind::FeatureValue)
    }

    // Constructor arguments belong to the result feature. Other
    // arguments belong directly to the instantiation expression.
    #[doc(hidden)]
    pub fn argument_call(&self, feature: Handle) -> Result<Option<Handle>> {
        let Some(owner) = self.owning_type(feature)? else {
            return Ok(None);
        };
        if self.kind(owner)?.is_a(Kind::InstantiationExpression) {
            return Ok(Some(owner));
        }
        self.constructor_of(owner)
    }

    // An argument is written in the caller's scope. Skip nested calls and
    // their inputs together, retaining the surrounding valuation context.
    pub(super) fn expression_scope(&self, mut expression: Handle) -> Result<Option<Handle>> {
        while let Some(owner) = self.structural_owner(expression) {
            let kind = self.kind(owner)?;
            if kind == Kind::FeatureReferenceExpression || kind.is_a(Kind::InstantiationExpression)
            {
                expression = owner;
            } else if let Some(call) = self.argument_call(owner)? {
                expression = call;
            } else {
                break;
            }
        }
        self.parent(expression)
    }

    // A behavior returns its performance, a function its result parameter.
    // A call through a feature follows its types, retaining the feature
    // itself so its overrides remain visible.
    #[doc(hidden)]
    pub fn invocation_target(&self, expression: Handle) -> Result<InvocationTarget> {
        let member = self.designation(expression)?.ok_or(Error::Pending)?;
        let callee = self
            .session
            .store
            .get(member)?
            .target
            .ok_or(Error::Pending)?;
        let kind = self.kind(callee)?;
        if !kind.is_a(Kind::Type) {
            return Err(Error::Pending);
        }
        let function = if kind.is_a(Kind::Feature) {
            let mut function = false;
            for t in self.complete_types(callee)? {
                function |= self.kind(t)?.is_a(Kind::Function);
            }
            function
        } else {
            kind.is_a(Kind::Function)
        };
        Ok(if function {
            InvocationTarget::Function(callee)
        } else {
            InvocationTarget::Performed(callee)
        })
    }

    fn invocation_result(&self, expression: Handle) -> Result<Handle> {
        let callee = match self.invocation_target(expression)? {
            InvocationTarget::Performed(callee) => return Ok(callee),
            InvocationTarget::Function(callee) => callee,
        };
        self.function_result(callee)
    }

    // Return memberships belong to the invoked function. An invocation's
    // synthetic return is empty before completion adds its redefinition.
    fn function_result(&self, callee: Handle) -> Result<Handle> {
        let mut result = None;
        for &id in self.children(callee)? {
            let rel = self.session.store.get(id)?;
            if rel.kind == Kind::ReturnParameterMembership {
                let target = rel.target.ok_or(Error::Pending)?;
                if result.replace(target).is_some() {
                    return Err(Error::Pending);
                }
            }
        }
        if let Some(result) = result {
            return Ok(result);
        }
        for (edge, target) in self.session.inherited(callee)? {
            if self.kind(edge)? == Kind::ReturnParameterMembership
                && result.replace(target).is_some()
            {
                return Err(Error::Pending);
            }
        }
        result.ok_or(Error::Pending)
    }

    // The result of a constructor specializes the instantiated type, but
    // that edge is only implied. Its own members are searched first.
    pub(super) fn constructor_of(&self, result: Handle) -> Result<Option<Handle>> {
        let Some(member) = self.owning_relationship(result) else {
            return Ok(None);
        };
        if self.kind(member)? != Kind::ReturnParameterMembership {
            return Ok(None);
        }
        let Some(call) = self.structural_owner(result) else {
            return Ok(None);
        };
        Ok((self.kind(call)? == Kind::ConstructorExpression).then_some(call))
    }

    // A positional argument redefines, and so hides, the feature at its
    // position. An inherited alias still names the original feature.
    pub(super) fn constructed_member(
        &self,
        constructor: Handle,
        found: (Handle, Handle),
    ) -> Result<(Handle, Handle)> {
        if !self.kind(found.1)?.is_a(Kind::FeatureMembership) {
            return Ok(found);
        }
        let mut pairs = Vec::new();
        self.constructor_arguments(constructor, None, &mut pairs)?;
        let Some(&(argument, _)) = pairs.iter().find(|(_, target)| *target == found.0) else {
            return Ok(found);
        };
        let member = self.owning_relationship(argument).ok_or(Error::Missing)?;
        Ok((argument, member))
    }

    // The feature a positional constructor argument redefines. That edge
    // is implied, whereas a named argument spells its own redefinition.
    pub(super) fn positional_slot(&self, argument: Handle) -> Result<Option<Handle>> {
        let Some(result) = self.owning_type(argument)? else {
            return Ok(None);
        };
        let Some(constructor) = self.constructor_of(result)? else {
            return Ok(None);
        };
        let mut pairs = Vec::new();
        self.constructor_arguments(constructor, None, &mut pairs)?;
        Ok(pairs
            .into_iter()
            .find_map(|(feature, slot)| (feature == argument).then_some(slot)))
    }

    // Before completion the value chain and its result subsetting do not
    // exist yet. An untyped reference value contributes its referent as
    // a general. Its own members have already been searched.
    pub(super) fn value_receiver(&self, receiver: Handle) -> Result<Option<Handle>> {
        if !self.kind(receiver)?.is_a(Kind::Feature) {
            return Ok(None);
        }
        if let Some(constructor) = self.constructor_of(receiver)? {
            return self
                .instantiated_type(constructor)?
                .map(Some)
                .ok_or(Error::Pending);
        }
        let general = self.value_general(receiver, true)?;
        if general.is_some() || !self.specializes_value(receiver)? {
            return Ok(general);
        }
        // An expression without a result parameter inherits its result.
        let Some(value) = self.owned_feature_value(receiver)? else {
            return Ok(None);
        };
        let expression = self
            .session
            .store
            .get(value)?
            .target
            .ok_or(Error::Pending)?;
        match self.result_parameter(expression)? {
            Some(_) => Ok(None),
            None => self.supplied_result(expression).map(Some),
        }
    }

    /// The feature that a valued feature specializes once completion
    /// installs the implied relationships of its value.
    pub(super) fn valued_general(&self, value: Handle) -> Result<Option<(Handle, Handle)>> {
        let Some(owner) = self.parent(value)? else {
            return Ok(None);
        };
        let kind = self.kind(owner)?;
        if !kind.is_a(Kind::Feature) {
            return Ok(None);
        }
        // Connector ends require a direct feature reference.
        match self.value_general(owner, !kind.is_a(Kind::Connector)) {
            Ok(general) => Ok(general.filter(|&g| g != owner).map(|g| (owner, g))),
            Err(Error::Pending | Error::Cycle) => Ok(None),
            Err(error) => Err(error),
        }
    }

    // Whether a feature takes its members from a value whose name is open.
    pub(super) fn names_missing_value(
        &self,
        feature: Handle,
        value: Option<Handle>,
    ) -> Result<bool> {
        let Some(value) = value else {
            return Ok(false);
        };
        let known = match self.kind(value)? {
            Kind::FeatureReferenceExpression | Kind::FeatureChainExpression => {
                self.expression_receiver(value).map(Some)
            }
            Kind::ConstructorExpression | Kind::InvocationExpression => {
                self.instantiated_type(value)
            }
            _ => return Ok(false),
        };
        Ok(matches!(known, Ok(None) | Err(Error::Pending)) && self.takes_value(feature)?)
    }

    // Like specializes_value, also after completion has added generals to a
    // feature whose value is still open.
    fn takes_value(&self, feature: Handle) -> Result<bool> {
        for edge in self.owned_relationships(feature, Kind::Specialization) {
            if !self.is_implied(edge)? {
                return Ok(false);
            }
        }
        Ok(self.scalar_text(feature, Field::Direction).is_none())
    }

    // The feature that takes its general from a value with this member
    // reference. Calls and selections pass on the members of their operands.
    pub(super) fn valued_by(&self, member: Handle) -> Result<Option<Handle>> {
        let mut next = self.parent(member)?;
        while let Some(h) = next {
            next = self.parent(h)?;
            let kind = self.kind(h)?;
            if kind == Kind::FeatureValue {
                let Some(feature) = next else {
                    return Ok(None);
                };
                if self.argument_call(feature)?.is_none() {
                    let valued =
                        self.kind(feature)?.is_a(Kind::Feature) && self.takes_value(feature)?;
                    return Ok(valued.then_some(feature));
                }
            } else if !(kind.is_a(Kind::Membership)
                || kind == Kind::Feature
                || kind == Kind::FeatureReferenceExpression
                || kind.is_a(Kind::InstantiationExpression))
            {
                return Ok(None);
            }
        }
        Ok(None)
    }

    fn value_general(&self, receiver: Handle, follow_chain: bool) -> Result<Option<Handle>> {
        let relationship = match self.owned_feature_value(receiver) {
            Ok(Some(value)) => value,
            Ok(None) => return Ok(None),
            Err(Error::Duplicate) => return Err(Error::Pending),
            Err(error) => return Err(error),
        };
        let expression = self
            .session
            .store
            .get(relationship)?
            .target
            .ok_or(Error::Pending)?;
        if !self.specializes_value(receiver)? {
            return Ok(None);
        }
        let Some(result) = self.result_parameter(expression)? else {
            return Ok(None);
        };
        match self.kind(expression)? {
            Kind::FeatureReferenceExpression => self.feature_referent(expression),
            Kind::ConstructorExpression if follow_chain => Ok(Some(result)),
            Kind::FeatureChainExpression if follow_chain => {
                let member = self.reference_member(expression)?.ok_or(Error::Pending)?;
                let relation = self.session.store.get(member)?;
                let target = relation.target.ok_or(Error::Pending)?;
                if !self.kind(target)?.is_a(Kind::Feature) {
                    return Ok(None);
                }
                // Only an inline chain delegates to its last link. A named
                // feature with chaining still has its own scope. An open
                // earlier link also keeps the result undecided after edits.
                if relation.kind != Kind::OwningMembership {
                    return Ok(Some(target));
                }
                let mut last = target;
                for &edge in self.children(target)? {
                    let link = self.session.store.get(edge)?;
                    if link.kind == Kind::FeatureChaining {
                        last = link.target.ok_or(Error::Pending)?;
                    }
                }
                Ok(Some(last))
            }
            _ if follow_chain => self.expression_receiver(expression).map(Some),
            _ => Ok(None),
        }
    }

    // The receiver is the result parameter of the expression. Before
    // completion it does not yet specialize what its value comes from, so
    // the feature that supplies its members stands in for it.
    fn expression_receiver(&self, mut expression: Handle) -> Result<Handle> {
        // Selection and ordinary sequence indexing preserve the receiver.
        // Follow their first arguments iteratively for nested operations.
        for _ in 0..self.details.len() {
            match self.kind(expression)? {
                Kind::SelectExpression => expression = self.first_argument(expression)?,
                Kind::IndexExpression => {
                    let first = self.first_argument(expression)?;
                    if let Some(array) = self.standard_target(&["Collections", "Array"])? {
                        let result = self.effective_result(first)?.ok_or(Error::Pending)?;
                        if self.array_argument(result, array)? {
                            // The container is not the indexed value.
                            return self.supplied_result(expression);
                        }
                    }
                    expression = first;
                }
                Kind::FeatureReferenceExpression | Kind::FeatureChainExpression => {
                    for &edge in self.children(expression)? {
                        let relation = self.session.store.get(edge)?;
                        if matches!(relation.kind, Kind::Membership | Kind::OwningMembership) {
                            let target = relation.target.ok_or(Error::Pending)?;
                            if !self.kind(target)?.is_a(Kind::Namespace) {
                                return Err(Error::Pending);
                            }
                            return Ok(target);
                        }
                    }
                    return Err(Error::Pending);
                }
                Kind::InvocationExpression => return self.invocation_result(expression),
                Kind::ConstructorExpression => {
                    // The result owns the supplied arguments and inherits
                    // the rest. An unknown type leaves both undecided.
                    self.instantiated_type(expression)?.ok_or(Error::Pending)?;
                    return self.result_parameter(expression)?.ok_or(Error::Pending);
                }
                _ => return self.supplied_result(expression),
            }
        }
        Err(Error::Cycle)
    }

    // A written type, as in a cast, belongs to the result itself. Any other
    // result redefines that of the evaluated function, and an expression
    // without a function inherits the result of its library evaluation.
    fn supplied_result(&self, expression: Handle) -> Result<Handle> {
        if let Some(result) = self.result_parameter(expression)? {
            if self.explicit_specialization(result)? {
                return Ok(result);
            }
        }
        if self.kind(expression)?.is_a(Kind::InstantiationExpression) {
            let function = self.instantiated_type(expression)?;
            return self.function_result(function.ok_or(Error::Pending)?);
        }
        self.inherited_result(expression)?.ok_or(Error::Pending)
    }

    pub(super) fn chain_source(&self, expression: Handle) -> Result<Handle> {
        self.expression_receiver(self.first_argument(expression)?)
    }

    #[doc(hidden)]
    pub fn chain_receiver(&self, site: &Site) -> Result<Option<Handle>> {
        let Some(mut parent) = self.parent(site.owner)? else {
            return Ok(None);
        };
        match site.field {
            Field::ChainingFeature => {
                let mut previous = None;
                for &edge in self.children(parent)? {
                    if edge == site.owner {
                        break;
                    }
                    let relation = self.session.store.get(edge)?;
                    if relation.kind == Kind::FeatureChaining {
                        previous = Some(relation.target.ok_or(Error::Pending)?);
                    }
                }
                if previous.is_some() {
                    return Ok(previous);
                }
                // A multi-link expression target is an anonymous feature
                // inside an OwningMembership of the enclosing expression.
                let Some(member) = self.parent(parent)? else {
                    return Ok(None);
                };
                if self.kind(member)? != Kind::OwningMembership {
                    return Ok(None);
                }
                parent = self.parent(member)?.ok_or(Error::Pending)?;
            }
            Field::MemberElement => {}
            _ => return Ok(None),
        }
        match self.kind(parent)? {
            Kind::FeatureChainExpression => self.chain_source(parent).map(Some),
            Kind::AssignmentActionUsage => {
                // In an unqualified assignment the target parameter has no
                // value. Only that case permits lexical lookup of the referent.
                let target = self.first_target(parent, Kind::ParameterMembership)?;
                for &edge in self.children(target)? {
                    let rel = self.session.store.get(edge)?;
                    if rel.kind == Kind::FeatureValue {
                        return self
                            .expression_receiver(rel.target.ok_or(Error::Pending)?)
                            .map(Some);
                    }
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }
}
