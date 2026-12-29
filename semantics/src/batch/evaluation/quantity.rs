//! Projection of a bracket expression into model-declared reference units.
//! Matching powers alone cannot establish compatible quantity kinds.
mod arithmetic;
mod dimension;
mod facts;
mod formula;
mod measurement;
mod power;
mod scaling;
pub(super) use arithmetic::{adjust, rounded, CLOSE};
pub use arithmetic::{Magnitude, QuantityError};
pub(super) use dimension::evidence;
pub use facts::QuantityFacts;
pub use formula::QuantityIssue;
pub use power::UnitPower;

use super::{
    complex, operators, ratios, Answer, Batch, Budget, Error, Field, Handle, Kind, Literal, Result,
    Stop,
};
use std::collections::{HashMap, HashSet};

// Map an occurrence in a unit product to its actual reference expression.
// Keep this snapshot with the reading for operations after the call returns.
#[derive(Default, Debug)]
pub(super) struct UnitBindings {
    pub(super) factors: HashMap<Handle, Handle>,
    pub(super) powers: HashMap<Handle, UnitPower>,
}

impl UnitBindings {
    fn exponent(&self, batch: &Batch, expr: Handle, budget: &mut Budget) -> Answer<UnitPower> {
        match self.powers.get(&expr) {
            Some(power) => Ok(*power),
            None => UnitPower::read(&batch.quantity_number(expr, budget)?),
        }
    }
}

/// A scalar projection, not a replacement for the source quantity. Keep
/// the expression for its original reference, declaration and literal.
#[derive(Debug)]
pub struct ReferenceQuantity {
    pub expression: Handle,
    pub number: f64,
    /// Reference unit identities in first occurrence order, with nonzero powers.
    pub units: Vec<(Handle, UnitPower)>,
}

// Keep integer magnitudes exact until the public binary64 boundary.
struct Reduced {
    number: Literal,
    units: Vec<(Handle, UnitPower)>,
}

impl Reduced {
    fn project(self, expression: Handle) -> Answer<ReferenceQuantity> {
        Ok(ReferenceQuantity {
            expression,
            number: operators::real(&self.number)?,
            units: self.units,
        })
    }
}

enum Term {
    Multiply(Handle, UnitPower),
    Factors(Handle, UnitPower),
    Leave(Handle),
}

#[derive(Default)]
struct Product {
    units: Vec<(Handle, UnitPower)>,
    scales: Vec<(Literal, UnitPower)>,
    binary_power: i128,
}

impl Product {
    fn unit(&mut self, unit: Handle, power: UnitPower) -> Answer<()> {
        if let Some((_, prior)) = self.units.iter_mut().find(|(h, _)| *h == unit) {
            *prior = prior.add(power)?;
        } else {
            self.units.push((unit, power));
        }
        Ok(())
    }
}

pub fn require_measurement_unit(
    batch: &Batch,
    unit: Handle,
) -> std::result::Result<(), QuantityError> {
    batch.require_measurement_unit(unit)
}

pub fn project(batch: &Batch, expression: Handle) -> Answer<ReferenceQuantity> {
    batch.reduce_quantity(expression)?.project(expression)
}

impl Batch {
    // The operator's generic return type does not identify a unit. The
    // second operand retains the model declaration even for a symbolic value.
    #[doc(hidden)]
    pub fn bracket_operands(&self, expression: Handle) -> Result<Option<[Handle; 2]>> {
        if expression.slot() >= self.details.len()
            || self.kind(expression)? != Kind::OperatorExpression
            || self.scalar_text(expression, Field::Operator) != Some("[")
        {
            return Ok(None);
        }
        match self.quantity_pair(expression) {
            Ok(pair) => Ok(Some(pair)),
            Err(Stop::Error(e)) => Err(e),
            Err(_) => Err(Error::Pending),
        }
    }

    pub(super) fn quantity_pair(&self, expression: Handle) -> Answer<[Handle; 2]> {
        self.immediate_arguments(expression)?
            .try_into()
            .map_err(|_| Stop::Unsupported)
    }

    fn quantity_number(&self, expr: Handle, budget: &mut Budget) -> Answer<Literal> {
        let mut values = self.immediate(expr, budget)?;
        if values.len() != 1 {
            return Err(Stop::Unsupported);
        }
        let number = values.pop().ok_or(Stop::Unsupported)?;
        match number {
            number if operators::finite(&number) => Ok(number),
            _ => Err(Stop::Unsupported),
        }
    }

    fn reduce_quantity(&self, expression: Handle) -> Answer<Reduced> {
        let [number, unit] = self
            .bracket_operands(expression)?
            .ok_or(Stop::Unsupported)?;
        self.reduce_in_unit(number, unit)
    }

    fn reduce_in_unit(&self, number: Handle, unit: Handle) -> Answer<Reduced> {
        let mut budget = Budget(1 << 20);
        let number = self.quantity_number(number, &mut budget)?;
        self.reduce_number(number, unit, &mut budget)
    }

    fn reduce_number(&self, number: Literal, unit: Handle, budget: &mut Budget) -> Answer<Reduced> {
        self.reduce_bound_number(number, unit, budget, &UnitBindings::default())
    }

    fn reduce_bound_number(
        &self,
        number: Literal,
        unit: Handle,
        budget: &mut Budget,
        bindings: &UnitBindings,
    ) -> Answer<Reduced> {
        self.unit_product(unit, budget, bindings)?
            .finish(number, budget)
    }

    fn unit_product(
        &self,
        unit: Handle,
        budget: &mut Budget,
        bindings: &UnitBindings,
    ) -> Answer<Product> {
        let measurement_unit = self.measurement_type("MeasurementUnit")?;
        let mut product = Product::default();
        let mut work = vec![Term::Multiply(unit, UnitPower::Integer(1))];
        let mut active = HashSet::new();
        // Limit expansion of compact, repeatedly referenced unit products.
        let mut terms = Budget(4096);
        while let Some(task) = work.pop() {
            terms.spend(1)?;
            let (h, power) = match task {
                Term::Multiply(h, power) => (h, power),
                Term::Factors(h, power) => {
                    if let Some([a, b]) = self.factor_pair(h)? {
                        work.push(Term::Factors(b, power));
                        work.push(Term::Factors(a, power));
                        continue;
                    }
                    let (unit, exponent) = self.unit_factor(h, budget)?;
                    (unit, power.multiply(exponent)?)
                }
                Term::Leave(unit) => {
                    active.remove(&unit);
                    continue;
                }
            };
            let h = bindings.factors.get(&h).copied().unwrap_or(h);
            match self.kind(h)? {
                kind if kind == Kind::FeatureReferenceExpression
                    || kind.is_a(Kind::Feature) && !kind.is_a(Kind::Expression) =>
                {
                    let unit = if kind == Kind::FeatureReferenceExpression {
                        self.feature_referent(h)?.ok_or(Stop::Unsupported)?
                    } else {
                        h
                    };
                    if !active.insert(unit) || !self.specializes(unit, measurement_unit)? {
                        return Err(Stop::Unsupported);
                    }
                    work.push(Term::Leave(unit));
                    if let Some((reference, factor)) = self.unit_conversion(unit, budget)? {
                        product.scale(factor, power)?;
                        work.push(Term::Multiply(reference, power));
                    } else if let Some(edge) = self.owned_feature_value(unit)? {
                        let value = self.ends(edge)?.1.ok_or(Stop::Unsupported)?;
                        work.push(Term::Multiply(value, power));
                    } else if let Some(factors) = self.derived_unit_factors(unit)? {
                        work.push(Term::Factors(factors, power));
                    } else {
                        product.unit(unit, power)?;
                    }
                }
                Kind::OperatorExpression | Kind::InvocationExpression => {
                    let (op, [left, right]) = if self.kind(h)? == Kind::OperatorExpression {
                        let op = self.scalar_text(h, Field::Operator);
                        (op.ok_or(Stop::Unsupported)?, self.quantity_pair(h)?)
                    } else {
                        self.unit_operation(h)?.ok_or(Stop::Unsupported)?
                    };
                    let power = match op {
                        "*" | "/" => {
                            let p = if op == "/" { power.negate()? } else { power };
                            work.push(Term::Multiply(right, p));
                            power
                        }
                        "**" | "^" => {
                            let n = bindings.exponent(self, right, budget)?;
                            power.multiply(n)?
                        }
                        _ => return Err(Stop::Unsupported),
                    };
                    work.push(Term::Multiply(left, power));
                }
                Kind::LiteralInteger if self.unit_one(h)? => (),
                Kind::ConstructorExpression => {
                    if self.instantiated_classifier(h)?
                        != Some(self.measurement_type("DimensionOneUnit")?)
                    {
                        return Err(Stop::Unsupported);
                    }
                    let result = self.result_parameter(h)?.ok_or(Stop::Unsupported)?;
                    for &id in self.children(result)? {
                        if self.kind(id)?.is_a(Kind::FeatureMembership) {
                            return Err(Stop::Unsupported);
                        }
                    }
                }
                _ => return Err(Stop::Unsupported),
            }
        }
        Ok(product)
    }
}
