//! Result constraints follow the completed return parameter and the mounted
//! library declaration. Missing evidence cannot disprove specialization.
use super::{Checks, Code, Error, Field, Handle, Kind, Result};
use sysml_semantics::batch::{
    evaluation::{EvaluatedValue, Evaluation},
    LinkProperty,
};

impl Checks<'_> {
    pub(super) fn require(
        &mut self,
        h: Handle,
        code: Code,
        holds: Result<bool>,
        message: &str,
    ) -> Result<()> {
        let open = "The required result or library declaration is unresolved.";
        self.decide(h, code, holds, message, open)
    }

    // Like require, for a rule about the type of a value. A function can
    // declare a result broader than its values. That is no unresolved name.
    pub(super) fn require_value(
        &mut self,
        h: Handle,
        code: Code,
        value: Option<Handle>,
        holds: Result<bool>,
        message: &str,
    ) -> Result<()> {
        if let (Some(value), Err(open!())) = (value, holds) {
            if let Some(broad) = self.broad_message(value)? {
                return self.undecided(h, code, broad);
            }
        }
        self.require(h, code, holds, message)
    }

    pub(super) fn result_is(&self, expression: Handle, path: &[&str]) -> Result<bool> {
        let b = self.batch;
        if !b.kind(expression)?.is_a(Kind::Expression) {
            return Ok(false);
        }
        self.supplies(expression, path)
    }

    pub(super) fn filter_type(&mut self, h: Handle) -> Result<()> {
        let condition = self.batch.node(h)?.target;
        let eligible = condition
            .ok_or(Error::Pending)
            .and_then(|expr| self.batch.is_model_level_evaluable(expr));
        if eligible != Ok(true) {
            return self.require(
                h,
                Code::ElementFilterMembershipConditionIsModelLevelEvaluable,
                eligible,
                "Use an expression that can be evaluated at model level.",
            );
        }
        let holds = condition
            .ok_or(Error::Pending)
            .and_then(|expr| self.result_is(expr, &["ScalarValues", "Boolean"]));
        self.require_value(
            h,
            Code::ElementFilterMembershipConditionIsBoolean,
            condition,
            holds,
            "A filter requires a Boolean condition.",
        )
    }

    pub(super) fn metadata_type(&mut self, h: Handle) -> Result<()> {
        use Code::*;
        let b = self.batch;
        let Some(types) = self.final_types(h)? else {
            for code in [
                MetadataFeatureMetaclass,
                MetadataFeatureMetaclassNotAbstract,
            ] {
                self.undecided(h, code, "The metadata types are incomplete.")?;
            }
            return Ok(());
        };
        let mut metaclasses = types
            .into_iter()
            .filter(|t| b.nodes()[t.slot()].kind.is_a(Kind::Metaclass));
        match (metaclasses.next(), metaclasses.next()) {
            (Some(t), None) => {
                if b.boolean(t, Field::IsAbstract)? {
                    self.error(
                        h,
                        MetadataFeatureMetaclassNotAbstract,
                        "Metadata requires a concrete metaclass.",
                    )?;
                }
            }
            _ => self.error(
                h,
                MetadataFeatureMetaclass,
                "Metadata requires exactly one metaclass.",
            )?,
        }
        Ok(())
    }

    pub(super) fn range(&mut self, h: Handle) -> Result<()> {
        let b = self.batch;
        let members = b.links(h, LinkProperty::OwnedMember(Kind::OwningMembership))?;
        let bounds = b.first_bounds(&members);
        if bounds.is_empty() || !members.starts_with(&bounds) {
            self.error(
                h,
                Code::MultiplicityRangeBounds,
                "The range must begin with its bound expressions.",
            )?;
        }
        for bound in bounds {
            self.require_value(
                bound,
                Code::MultiplicityRangeBoundResultTypes,
                Some(bound),
                self.natural_bound(bound),
                "A multiplicity bound must be a non-negative integer or unlimited.",
            )?;
        }
        Ok(())
    }

    fn natural_bound(&self, expr: Handle) -> Result<bool> {
        let b = self.batch;
        if b.kind(expr)? == Kind::LiteralInfinity {
            return Ok(true);
        }
        match b.evaluate_immediate(expr)? {
            Evaluation::Values(v) => match v.as_slice() {
                [EvaluatedValue::Integer(n)] => return Ok(*n >= 0),
                [EvaluatedValue::BigInteger(n)] => return Ok(n.sign() != num_bigint::Sign::Minus),
                [EvaluatedValue::Infinity] => return Ok(true),
                [EvaluatedValue::Element(_)] => (),
                _ => return Ok(false),
            },
            Evaluation::Unbounded => return Err(Error::Pending),
            _ => (),
        }
        self.result_is(expr, &["ScalarValues", "Integer"])
    }

    pub(super) fn trigger_argument(&mut self, h: Handle) -> Result<()> {
        use Code::*;
        let b = self.batch;
        if h.slot() >= b.explicit_count() {
            return Ok(());
        }
        let arg = b.first_argument(h);
        let (code, holds, message) = match b.scalar_text(h, Field::Kind) {
            Some("at") => (
                TriggerInvocationExpressionAtArgument,
                arg.and_then(|expr| self.instant(expr)),
                "An at trigger requires a time instant.",
            ),
            Some("after") => (
                TriggerInvocationExpressionAfterArgument,
                arg.and_then(|expr| self.duration(expr)),
                "An after trigger requires a duration.",
            ),
            Some("when") => (
                TriggerInvocationExpressionWhenArgument,
                arg.and_then(|expr| {
                    if b.kind(expr)? != Kind::FeatureReferenceExpression {
                        return Ok(false);
                    }
                    let predicate = b.feature_referent(expr)?.ok_or(Error::Pending)?;
                    self.result_is(predicate, &["ScalarValues", "Boolean"])
                }),
                "A when trigger must reference a Boolean expression.",
            ),
            _ => return Ok(()),
        };
        if arg == Err(Error::Pending)
            && b.body_complete(h)
            && !b.completion_deferred(h)
            && b.links(
                h,
                LinkProperty::OwnedRelationship(Kind::ParameterMembership),
            )?
            .iter()
            .all(|&id| b.nodes()[id.slot()].kind == Kind::ReturnParameterMembership)
        {
            return self.error(h, code, "A trigger requires an argument.");
        }
        // The argument of a when trigger refers to the expression it watches.
        let value = match (code, arg.ok()) {
            (TriggerInvocationExpressionWhenArgument, Some(expr))
                if b.kind(expr)? == Kind::FeatureReferenceExpression =>
            {
                b.feature_referent(expr).ok().flatten()
            }
            (_, value) => value,
        };
        self.require_value(h, code, value, holds, message)
    }

    // The result of a bracket is a scalar quantity. It could only be an
    // instant with a time scale as its reference, such as UTC.
    fn instant(&self, expr: Handle) -> Result<bool> {
        if let Some([_, reference]) = self.batch.bracket_operands(expr)? {
            if !self.result_is(reference, &["Time", "TimeScale"])? {
                return Ok(false);
            }
        }
        self.result_is(expr, &["Time", "TimeInstantValue"])
    }

    fn duration(&self, expr: Handle) -> Result<bool> {
        let b = self.batch;
        let path = ["ISQBase", "DurationUnit"];
        if let Some([_, unit]) = b.bracket_operands(expr)? {
            return self.result_is(unit, &path);
        }
        if !self.result_is(expr, &["Quantities", "ScalarQuantityValue"])? {
            return Ok(false);
        }
        let result = b.effective_result(expr)?.ok_or(Error::Pending)?;
        let mref = b
            .standard_target(&["Quantities", "TensorQuantityValue", "mRef"])?
            .ok_or(Error::Pending)?;
        let duration = b.standard_target(&path)?.ok_or(Error::Pending)?;
        let mut pending = false;
        for feature in b.links(result, LinkProperty::Feature)? {
            if feature == mref {
                continue;
            }
            match b.redefines_role(feature, mref) {
                Ok(true) => match b.specializes_type(feature, duration) {
                    Ok(true) => return Ok(true),
                    Ok(false) => pending |= b.open_redefinitions(feature),
                    Err(open!()) => pending = true,
                    Err(e) => return Err(e),
                },
                Ok(false) => pending |= b.open_redefinitions(feature),
                Err(open!()) => pending = true,
                Err(e) => return Err(e),
            }
        }
        if pending {
            Err(Error::Pending)
        } else {
            Ok(false)
        }
    }
}
