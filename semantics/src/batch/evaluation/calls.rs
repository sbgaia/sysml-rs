//! Only designated kernel functions are model-level evaluable. The same
//! function can be invoked with operator syntax, by name or via an alias.
use super::{Answer, Batch, Error, Field, Handle, Kind, Result, Step, Stop};

pub(super) struct Operands {
    pub(super) inputs: Vec<Handle>,
    pub(super) values: Vec<Option<Handle>>,
}

impl Batch {
    pub(super) fn invocation_function(&self, call: Handle) -> Result<Option<Handle>> {
        let target = self.instantiated_type(call)?.ok_or(Error::Pending)?;
        self.function_of(target)
    }

    pub(super) fn function_of(&self, target: Handle) -> Result<Option<Handle>> {
        let function = if self.kind(target)?.is_a(Kind::Feature) {
            let types = self.complete_types(target)?;
            match types.as_slice() {
                [t] => *t,
                [] => return Err(Error::Pending),
                _ => return Ok(None),
            }
        } else {
            target
        };
        Ok(self
            .kind(function)?
            .is_a(Kind::Function)
            .then_some(function))
    }

    pub(super) fn supplied_operands(
        &self,
        call: Handle,
        function: Handle,
    ) -> Answer<Vec<Option<Handle>>> {
        match self.call_operands(call, function) {
            Ok(Some(v)) => Ok(v.values),
            Ok(None) | Err(Error::Pending) => Err(Stop::NotEvaluable),
            Err(error) => Err(error.into()),
        }
    }

    // Control functions evaluate an expression argument only in the selected
    // branch. An ordinary reference to a named expression still denotes it.
    pub(super) fn delayed_operand(&self, argument: Option<Handle>) -> Answer<Step<'static>> {
        let argument = argument.ok_or(Stop::NotEvaluable)?;
        if self.kind(argument)? == Kind::FeatureReferenceExpression {
            if let Some(body) = self.feature_referent(argument)? {
                if self.kind(body)? == Kind::Expression {
                    return Ok(Step::Visit(body));
                }
            }
        }
        Ok(Step::Visit(argument))
    }

    pub(super) fn call_operands(&self, call: Handle, function: Handle) -> Result<Option<Operands>> {
        let Some(slots) = self.operand_slots(call, function)? else {
            return Ok(None);
        };
        for (&input, value) in slots.inputs.iter().zip(&slots.values) {
            if value.is_none() && !self.optional_operand(input)? {
                return Ok(None);
            }
        }
        Ok(Some(slots))
    }

    pub(super) fn function_inputs(&self, function: Handle) -> Result<Vec<Handle>> {
        let mut inputs = Vec::new();
        for &id in self.children(function)? {
            let edge = self.session.store.get(id)?;
            if edge.kind.is_a(Kind::FeatureMembership) {
                let input = edge.target.ok_or(Error::Pending)?;
                if matches!(
                    self.scalar_text(input, Field::Direction),
                    Some("in" | "inout")
                ) {
                    inputs.push(input);
                }
            }
        }
        Ok(inputs)
    }

    // Model-level functions declare inputs directly. A named argument refers
    // to the corresponding input by redefinition, independently of order.
    // Keep omissions in place. The argument property omits these slots.
    pub(super) fn operand_slots(&self, call: Handle, function: Handle) -> Result<Option<Operands>> {
        self.assign_operands(call, self.function_inputs(function)?, false)
    }

    pub(super) fn assign_operands(
        &self,
        call: Handle,
        inputs: Vec<Handle>,
        calculation: bool,
    ) -> Result<Option<Operands>> {
        let mut args = vec![None; inputs.len()];
        let mut count = 0;
        for &id in self.children(call)? {
            let edge = self.session.store.get(id)?;
            if edge.kind != Kind::ParameterMembership {
                continue;
            }
            let parameter = edge.target.ok_or(Error::Pending)?;
            let mut named = None;
            for &id in self.children(parameter)? {
                let edge = self.session.store.get(id)?;
                if edge.kind == Kind::Redefinition && !self.is_implied(id)? {
                    let target = edge.target.ok_or(Error::Pending)?;
                    let Some(index) = inputs.iter().position(|&input| input == target) else {
                        return Ok(None);
                    };
                    if named.replace(index).is_some() && calculation {
                        return Ok(None);
                    }
                }
            }
            let slot = named.unwrap_or(count);
            let value = if calculation {
                let Some(edge) = self.owned_feature_value(parameter)? else {
                    return Ok(None);
                };
                self.session.store.get(edge)?.target.ok_or(Error::Pending)?
            } else {
                self.first_target(parameter, Kind::FeatureValue)?
            };
            if inputs.is_empty() {
                args.push(Some(value));
            } else if args
                .get_mut(slot)
                .is_none_or(|v| v.replace(value).is_some())
            {
                return Ok(None);
            }
            count += 1;
        }
        Ok(Some(Operands {
            inputs,
            values: args,
        }))
    }

    // The standard function declarations use literal bounds. Evaluating a
    // computed bound here could recursively query the same invocation.
    pub(super) fn optional_operand(&self, input: Handle) -> Result<bool> {
        for &id in self.children(input)? {
            let edge = self.session.store.get(id)?;
            if !edge.kind.is_a(Kind::OwningMembership) {
                continue;
            }
            let range = edge.target.ok_or(Error::Pending)?;
            if self.kind(range)? != Kind::MultiplicityRange {
                continue;
            }
            let (lo, hi) = self.multiplicity_bounds(range)?;
            let first = lo.or(hi).ok_or(Error::Pending)?;
            return match self.kind(first)? {
                Kind::LiteralInfinity => Ok(lo.is_none()),
                Kind::LiteralInteger => Ok(self
                    .literal_integer_text(first)?
                    .trim_start_matches('0')
                    .is_empty()),
                _ => Err(Error::Pending),
            };
        }
        Ok(false)
    }
}
