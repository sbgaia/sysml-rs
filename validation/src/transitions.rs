//! A transition can link actions owned by a different state.
use super::{Checks, Code, Error, Field, Handle, Kind, Result};
use sysml_semantics::batch::evaluation::UnlimitedNatural::{Infinity, Natural};

impl Checks<'_> {
    pub(super) fn parallel_state(
        &mut self,
        link: Handle,
        source: Option<Handle>,
        target: Option<Handle>,
    ) -> Result<()> {
        // The rule asks for the actions that a transition leaves or enters,
        // not for its owner. A succession is no transition. Report once.
        let b = self.batch;
        for action in [source, target].into_iter().flatten() {
            let Some(owner) = b.owning_type(action)? else {
                continue;
            };
            let code = match b.kind(owner)? {
                Kind::StateDefinition => Code::StateDefinitionParallelSubactions,
                k if k.is_a(Kind::StateUsage) => Code::StateUsageParallelSubactions,
                _ => continue,
            };
            if b.flag(owner, Field::IsParallel) {
                return self.error(
                    link,
                    code,
                    "A transition cannot start or end at an action of a parallel state.",
                );
            }
        }
        Ok(())
    }

    pub(super) fn transition_guard(
        &mut self,
        member: Handle,
        feature: Option<Handle>,
    ) -> Result<()> {
        let code = Code::TransitionFeatureMembershipGuardExpression;
        let valid = match feature {
            Some(guard) => self.guard_result(guard),
            None => Ok(false),
        };
        self.require_value(
            member,
            code,
            feature,
            valid,
            "A transition guard must return exactly one Boolean value.",
        )
    }

    fn guard_result(&self, guard: Handle) -> Result<bool> {
        use sysml_semantics::batch::queries::Anchor;
        let b = self.batch;
        let kind = b.kind(guard)?;
        if !kind.is_a(Kind::Expression) {
            return Ok(false);
        }
        // A literal's evaluation function supplies an independent result.
        // Without that declaration, Expression::result is the first return
        // in membership order, which can come from the guard redefinition.
        let typed = match super::values::literal_function(kind) {
            Some(name) => match b.standard_anchor(&["Performances", name])? {
                Anchor::Ambiguous => return Err(Error::Pending),
                Anchor::Found(_) => self.result_is(guard, &["ScalarValues", "Boolean"]),
                Anchor::Missing => {
                    let Some(result) = b.effective_result(guard)? else {
                        // With no result declaration, the literal itself is decisive.
                        return Ok(kind == Kind::LiteralBoolean);
                    };
                    self.literal_type(result)
                }
            },
            None => self.result_is(guard, &["ScalarValues", "Boolean"]),
        };
        let single = b
            .effective_result(guard)
            .and_then(|result| self.single_value(result.ok_or(Error::Pending)?));
        match (single, typed) {
            (Ok(false), _) | (_, Ok(false)) => Ok(false),
            (one, boolean) => Ok(one? && boolean?),
        }
    }

    fn literal_type(&self, result: Handle) -> Result<bool> {
        let b = self.batch;
        let boolean = b
            .standard_target(&["ScalarValues", "Boolean"])?
            .ok_or(Error::Pending)?;
        match self.related(result, boolean)? {
            Some(true) => Ok(true),
            // A provisional return can gain a narrower type on completion.
            None if b.body_complete(result) && !b.open_typing(result) => Ok(false),
            _ => Err(Error::Pending),
        }
    }

    // KerML 8.3.3.1.10, Type::multiplicity: without a multiplicity of its
    // own, a type is constrained by all those of its supertypes together.
    // Notation gives an expression's result none, but every guard inherits
    // the [1] of Performances::BooleanEvaluation::result.
    fn single_value(&self, result: Handle) -> Result<bool> {
        let b = self.batch;
        let ranges = b.multiplicities(result)?;
        let (mut lower, mut upper) = (false, false);
        let mut pending = ranges.is_empty();
        for range in ranges {
            if b.kind(range)? != Kind::MultiplicityRange {
                pending = true;
                continue;
            }
            let bounds = super::multiplicity::bounds(b, range)?;
            match bounds.lower {
                Some(Natural(0)) => (),
                Some(Natural(1)) => lower = true,
                Some(Natural(_) | Infinity) => return Ok(false),
                None => pending = true,
            }
            match bounds.upper {
                Some(Natural(0)) => return Ok(false),
                Some(Natural(1)) => upper = true,
                Some(Natural(_) | Infinity) => (),
                None => pending = true,
            }
        }
        match (lower && upper, pending) {
            (true, _) => Ok(true),
            (false, true) => Err(Error::Pending),
            (false, false) => Ok(false),
        }
    }
}
