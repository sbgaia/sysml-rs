//! Model-level evaluability is a structural property. Even an operand skipped
//! by short-circuit evaluation has to satisfy it.
use super::{Batch, Error, Field, Handle, Kind, Result};
use crate::batch::featuring::Featuring;
use std::collections::HashMap;

enum Check {
    Expression(Handle),
    // A reference can qualify through the expression it names or through
    // the feature's context and value. Keep the two alternatives separate.
    Feature(Handle),
    OrPending,
    Finish(Handle, Option<bool>),
}

impl Batch {
    /// Check a function or an expression without computing values. Missing
    /// declarations or unresolved references can leave the answer pending.
    pub fn is_model_level_evaluable(&self, element: Handle) -> Result<bool> {
        if self.kind(element)?.is_a(Kind::Function) {
            if !self.bound {
                return Err(Error::Pending);
            }
            return self.model_level_function(element);
        }
        self.model_level_evaluable(element, &[])
    }

    /// Check an expression with the given features already on the path.
    pub fn model_level_evaluable(&self, expression: Handle, visited: &[Handle]) -> Result<bool> {
        self.session.store.narrow(expression, Kind::Expression)?;
        if !self.bound {
            return Err(Error::Pending);
        }
        let mut work = vec![Check::Expression(expression)];
        // False marks an active path, true a proven reference. A pending
        // answer can also be reused until a cycle makes it path-dependent.
        let mut references = HashMap::new();
        for &feature in visited {
            self.session.store.narrow(feature, Kind::Feature)?;
            references.insert(feature, Some(false));
        }
        let mut cycle = false;
        let mut holds = Some(true);
        let mut remaining = 1usize << 20;
        while let Some(step) = work.pop() {
            remaining = remaining.checked_sub(1).ok_or(Error::Pending)?;
            let local = match step {
                Check::Finish(feature, outer) => {
                    if holds != Some(true) && self.conforms_to_self(feature)? {
                        holds = Some(true);
                    }
                    if holds == Some(true) || (holds.is_none() && !cycle) {
                        references.insert(feature, holds);
                    } else {
                        references.remove(&feature);
                    }
                    if holds == Some(true) {
                        holds = outer;
                    }
                    continue;
                }
                Check::OrPending => {
                    if holds == Some(false) {
                        holds = None;
                    }
                    continue;
                }
                Check::Feature(feature) => {
                    if holds == Some(true) {
                        continue;
                    }
                    if holds.is_none() {
                        work.push(Check::OrPending);
                    }
                    holds = Some(true);
                    self.check_feature_value(feature, &mut work)
                }
                Check::Expression(_) if holds == Some(false) => continue,
                Check::Expression(h) if self.kind(h)? == Kind::FeatureReferenceExpression => {
                    let Some(feature) = self.feature_referent(h)? else {
                        // An implicit receiver has no membership. A membership
                        // without a target is a genuinely unresolved name.
                        if !self.implicit_self_operand(h)?
                            || self
                                .standard_target(&["Base", "Anything", "self"])?
                                .is_none()
                        {
                            holds = None;
                        }
                        continue;
                    };
                    if let Some(&known) = references.get(&feature) {
                        if known == Some(false) {
                            cycle = true;
                            self.conforms_to_self(feature)
                        } else {
                            known.ok_or(Error::Pending)
                        }
                    } else {
                        references.insert(feature, Some(false));
                        work.push(Check::Finish(feature, holds));
                        holds = Some(true);
                        if self.kind(feature)?.is_a(Kind::Expression) {
                            work.push(Check::Feature(feature));
                            work.push(Check::Expression(feature));
                            continue;
                        }
                        self.check_feature_value(feature, &mut work)
                    }
                }
                Check::Expression(h) => self.check_expression(h, &mut work),
            };
            // A definite failure decides the conjunction even when another
            // operand's type or referent has not resolved.
            match local {
                Ok(true) => (),
                Ok(false) => holds = Some(false),
                Err(Error::Pending) => holds = None,
                Err(e) => return Err(e),
            }
        }
        holds.ok_or(Error::Pending)
    }

    // Anything::self also qualifies a feature with a context, a visited
    // reference, or an otherwise ineligible valuation.
    pub(super) fn conforms_to_self(&self, feature: Handle) -> Result<bool> {
        self.specializes_standard(feature, &["Base", "Anything", "self"])
    }

    fn check_feature_value(&self, feature: Handle, work: &mut Vec<Check>) -> Result<bool> {
        if let Some(owner) = self.owning_type(feature)? {
            let k = self.kind(owner)?;
            return Ok(k.is_a(Kind::Metaclass) || k.is_a(Kind::MetadataFeature));
        }
        let mut domains = Vec::new();
        let complete = if self.omits_implied() {
            domains = self.featuring_types(feature)?;
            true
        } else {
            Featuring::new(self)?.collect(feature, &mut domains)?
        };
        if !domains.is_empty() {
            return Ok(false);
        }
        if !complete {
            return Err(Error::Pending);
        }
        self.check_valuation(feature, work)?;
        Ok(true)
    }

    fn check_valuation(&self, feature: Handle, work: &mut Vec<Check>) -> Result<()> {
        for &id in self.children(feature)? {
            let edge = self.session.store.get(id)?;
            if edge.kind == Kind::FeatureValue {
                work.push(Check::Expression(edge.target.ok_or(Error::Pending)?));
            }
        }
        Ok(())
    }

    fn check_expression(&self, h: Handle, work: &mut Vec<Check>) -> Result<bool> {
        let k = self.kind(h)?;
        if k.is_a(Kind::LiteralExpression)
            || matches!(k, Kind::NullExpression | Kind::MetadataAccessExpression)
        {
            return Ok(true);
        }
        if k.is_a(Kind::CalculationUsage) || k.is_a(Kind::ConstraintUsage) {
            return Ok(false);
        }
        if h.slot() >= self.details.len() || !k.is_a(Kind::Expression) {
            return Err(Error::Pending);
        }
        if k.is_a(Kind::InvocationExpression) {
            let function = self.model_level_invocation(h, k);
            if function != Ok(false) {
                self.check_arguments(h, Kind::ParameterMembership, work)?;
            }
            return function;
        }
        if k == Kind::ConstructorExpression {
            let result = self.result_parameter(h)?.ok_or(Error::Pending)?;
            self.check_arguments(result, Kind::FeatureMembership, work)?;
            return Ok(true);
        }
        for &id in self.children(h)? {
            let edge = self.session.store.get(id)?;
            if edge.kind.is_a(Kind::Specialization) && !self.is_implied(id)? {
                return Ok(false);
            }
            if !edge.kind.is_a(Kind::FeatureMembership) || id.slot() >= self.details.len() {
                continue;
            }
            let parameter = edge.target.ok_or(Error::Pending)?;
            if edge.kind == Kind::ResultExpressionMembership {
                work.push(Check::Expression(parameter));
                continue;
            }
            if edge.kind != Kind::ReturnParameterMembership
                && self.scalar_text(parameter, Field::Direction) != Some("in")
            {
                return Ok(false);
            }
            for &child in self.children(parameter)? {
                let kind = self.kind(child)?;
                if kind.is_a(Kind::FeatureMembership) || kind == Kind::FeatureValue {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    // Argument order does not affect a universal check. Operators can also
    // have a type operand, with a typing and no value expression.
    fn check_arguments(&self, owner: Handle, role: Kind, work: &mut Vec<Check>) -> Result<()> {
        let mut pending = false;
        for &id in self.children(owner)? {
            let member = self.session.store.get(id)?;
            if !member.kind.is_a(role) || member.kind == Kind::ReturnParameterMembership {
                continue;
            }
            let argument = member.target.ok_or(Error::Pending)?;
            self.check_valuation(argument, work)?;
            for &edge in self.children(argument)? {
                let binding = self.session.store.get(edge)?;
                pending |= binding.kind.is_a(Kind::Redefinition) && binding.target.is_none();
            }
        }
        if pending {
            Err(Error::Pending)
        } else {
            Ok(())
        }
    }

    fn model_level_invocation(&self, call: Handle, kind: Kind) -> Result<bool> {
        let Some(function) = self.invocation_function(call)? else {
            return Ok(false);
        };
        if !self.model_level_function(function)? {
            return Ok(false);
        }
        Ok(kind != Kind::InvocationExpression || self.call_operands(call, function)?.is_some())
    }

    pub(super) fn model_level_function(&self, function: Handle) -> Result<bool> {
        let name = self.name(function)?;
        let package = match name {
            "collect" | "select" => "ControlFunctions",
            other => match super::immediate_package(other) {
                Some(package) => package,
                None => return Ok(false),
            },
        };
        Ok(self.standard_target(&[package, name])? == Some(function))
    }
}
