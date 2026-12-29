//! Attach a measurement unit to a number. A unit expression can use the
//! inputs of the calculation, for a factor or for its exponent.
use super::super::complex::{is_complex, is_number};
use super::super::quantity::{UnitBindings, UnitPower};
use super::*;

impl Evaluator<'_> {
    pub(super) fn bracket(
        &mut self,
        h: Handle,
        number: Handle,
        unit: Handle,
        context: Instance,
    ) -> Answer<Values> {
        let numbers = self.eval(number, context)?;
        if numbers.len() > 1 {
            return self.vector(h, numbers, unit, context);
        }
        let number = match self.operand(numbers)? {
            Some(Value::Data(n)) if is_number(&n) => n,
            Some(Value::Unknown(_) | Value::Object(_)) => return Ok(vec![Value::Unknown(h)]),
            _ => return Err(Stop::NotEvaluable),
        };
        let Some((unit, bindings)) = self.bound_unit(unit, context)? else {
            return Ok(vec![Value::Unknown(h)]);
        };
        // A scale can place a real number, a unit can be multiplied by any.
        let (number, factor) = if is_complex(&number) {
            (Literal::Integer(1), Some(number))
        } else {
            (number, None)
        };
        let quantity = self.batch.measured_number(number, unit, bindings);
        let mut quantity = quantity.map_err(Self::quantity_stop)?;
        if let Some(factor) = factor {
            if !quantity.is_linear() {
                return Err(Stop::Unsupported);
            }
            quantity = self.combine("*", Magnitude::scalar(factor), quantity)?;
        }
        Ok(vec![Value::Quantity(quantity)])
    }

    pub(super) fn converted(
        &mut self,
        h: Handle,
        value: Handle,
        unit: Handle,
        context: Instance,
    ) -> Answer<Values> {
        let value = match one(self.eval(value, context)?) {
            Some(Value::Quantity(value)) => value,
            Some(Value::Unknown(_) | Value::Object(_)) => return Ok(vec![Value::Unknown(h)]),
            _ => return Err(Error::WrongKind.into()),
        };
        let Some((unit, bindings)) = self.bound_unit(unit, context)? else {
            return Ok(vec![Value::Unknown(h)]);
        };
        let quantity = self.batch.converted_quantity(value, unit, bindings);
        Ok(vec![Value::Quantity(
            quantity.map_err(Self::quantity_stop)?,
        )])
    }

    // The unit with its inputs. None if one of them has no value.
    fn bound_unit(
        &mut self,
        unit: Handle,
        context: Instance,
    ) -> Answer<Option<(Handle, std::sync::Arc<UnitBindings>)>> {
        let mut bindings = UnitBindings::default();
        let known = self.bind_unit(unit, context, &mut bindings)?;
        let actual = bindings.factors.get(&unit).copied().unwrap_or(unit);
        Ok(known.then(|| (actual, bindings.into())))
    }

    // False if an input of the unit expression has no value.
    fn bind_unit(
        &mut self,
        expression: Handle,
        context: Instance,
        bindings: &mut UnitBindings,
    ) -> Answer<bool> {
        let b = self.batch;
        self.budget.spend(1)?;
        if b.kind(expression)? == Kind::FeatureReferenceExpression {
            if b.unresolved_reference(expression)? {
                return Err(Stop::Unresolved(expression));
            }
            let feature = b.feature_referent(expression)?.ok_or(Stop::Unsupported)?;
            // A unit outside the instance is a declaration, not a value.
            if b.owning_type(feature)?.is_none() {
                return Ok(true);
            }
            let Some((holder, field)) = self.holder(feature, context)? else {
                return Ok(true);
            };
            let values = self.member(holder, field)?;
            return self.bind_actual(expression, values, Some(field), bindings);
        }
        // The unit of one component of a vector.
        if b.kind(expression)?.is_a(Kind::FeatureChainExpression)
            || b.kind(expression)? == Kind::IndexExpression
        {
            let values = self.eval(expression, context)?;
            return self.bind_actual(expression, values, None, bindings);
        }
        let Some((op, [left, right])) = b.unit_operation(expression)? else {
            return Ok(true);
        };
        if !self.nested(|e| e.bind_unit(left, context, bindings))? {
            return Ok(false);
        }
        match op {
            "*" | "/" => self.nested(|e| e.bind_unit(right, context, bindings)),
            "^" | "**" => match self.eval(right, context).and_then(|v| self.operand(v))? {
                Some(Value::Data(power)) if is_number(&power) => {
                    bindings.powers.insert(right, UnitPower::read(&power)?);
                    Ok(true)
                }
                Some(Value::Unknown(_) | Value::Object(_)) => Ok(false),
                _ => Err(Stop::NotEvaluable),
            },
            _ => Err(Stop::Unsupported),
        }
    }

    // The reference of a quantity, if it is written with a single declared unit.
    pub(super) fn written_unit(&mut self, quantity: &Magnitude, role: Handle) -> Answer<Values> {
        let mut unit = quantity.written_reference();
        if let Some(h) = unit {
            if self.batch.kind(h)? == Kind::FeatureReferenceExpression {
                unit = self.batch.feature_referent(h)?;
            }
        }
        match unit {
            Some(h) if self.batch.kind(h)?.is_a(Kind::Usage) && self.declared_unit(h)? => {
                self.member(PACKAGE, h)
            }
            _ => Ok(vec![Value::Unknown(role)]),
        }
    }

    // A unit that a package declares is the unit itself.
    pub(super) fn declared_unit(&self, feature: Handle) -> Answer<bool> {
        let b = self.batch;
        if b.owning_type(feature)?.is_some() || b.multiplicity(feature)?.is_some() {
            return Ok(false);
        }
        let name = ["MeasurementReferences", "ScalarMeasurementReference"];
        Ok(b.specializes_standard(feature, &name)?)
    }

    fn bind_actual(
        &mut self,
        expression: Handle,
        values: Values,
        field: Option<Handle>,
        bindings: &mut UnitBindings,
    ) -> Answer<bool> {
        let actual = match one(values) {
            Some(Value::Object(object)) => self.objects[object].feature.ok_or(Stop::Unsupported)?,
            // The value is a product of units, not a single one.
            Some(Value::Unknown(h)) if self.batch.unit_operation(h)?.is_some() => h,
            _ => return Ok(false),
        };
        if Some(actual) == field || !self.unit_constant(actual)? {
            return Ok(false);
        }
        bindings.factors.insert(expression, actual);
        Ok(true)
    }

    // A literal, also with a sign or as a fraction.
    fn literal_power(&self, power: Handle) -> Answer<bool> {
        let b = self.batch;
        let literal = |h| Ok::<_, Stop>(b.kind(h)?.is_a(Kind::LiteralExpression));
        if b.kind(power)? != Kind::OperatorExpression {
            return literal(power);
        }
        for operand in b.immediate_arguments(power)? {
            if !literal(operand)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    // The unit was computed elsewhere, where its operands may be inputs.
    pub(super) fn unit_constant(&mut self, unit: Handle) -> Answer<bool> {
        let b = self.batch;
        self.budget.spend(1)?;
        match b.kind(unit)? {
            Kind::OperatorExpression | Kind::InvocationExpression => {
                let Some((op, [left, right])) = b.unit_operation(unit)? else {
                    return Ok(false);
                };
                let power = matches!(op, "^" | "**");
                let constant = if power {
                    self.literal_power(right)?
                } else {
                    self.nested(|e| e.unit_constant(right))?
                };
                Ok(constant && self.nested(|e| e.unit_constant(left))?)
            }
            Kind::FeatureReferenceExpression => match b.feature_referent(unit)? {
                Some(feature) => Ok(b.owning_type(feature)?.is_none()),
                None => Err(Stop::Unresolved(unit)),
            },
            kind => Ok(kind.is_a(Kind::Feature) && b.scalar_text(unit, Field::Direction).is_none()),
        }
    }
}
