//! Arithmetic of a calculation on whole models. Its reals round as binary64
//! numbers do, where a quantity query rejects a lost offset.
use super::super::dimension::Dimension;
use super::{
    adjust, offset_arithmetic, operators, same_units, Batch, Budget, Error, Literal, Magnitude,
    Numeric, Quantity,
};
use super::{Handle, Kind, QuantityError, Reading, Stop};
use crate::batch::evaluation::{complex, instances::EvaluatedQuantity, Answer, QuantityIssue};
use std::cmp::Ordering;

impl Quantity {
    pub(in crate::batch::evaluation) fn dimensionless(&self) -> bool {
        self.dimension == Some(Dimension::default())
    }
}

impl Magnitude {
    /// How two quantities compare. The order of two numbers that differ only
    /// by rounding is open.
    pub(in crate::batch::evaluation) fn order(&self, b: &Self) -> Numeric<Option<Ordering>> {
        self.comparable(b)?;
        Ok(operators::compare(&self.number, &b.number))
    }

    /// The remainder of the division of two quantities of one kind, with the
    /// sign of the first.
    pub(in crate::batch::evaluation) fn remainder(
        mut self,
        b: &Self,
        budget: &mut Budget,
    ) -> Numeric<Self> {
        self.comparable(b)?;
        let measures = [&self.measure, &b.measure].into_iter().flatten();
        if measures.into_iter().any(|q| q.bound == Some(true)) {
            return Err(QuantityIssue::Role.into());
        }
        self.number = rounded("%", &self.number, &b.number, budget)?;
        self.reading = None;
        Ok(self)
    }

    /// The plain number that a quantity of dimension one stands for.
    pub(in crate::batch::evaluation) fn ratio(&self) -> Option<&Literal> {
        let measure = self.measure.as_ref()?;
        (self.units.is_empty() && measure.dimensionless() && measure.bound != Some(true))
            .then_some(&self.number)
    }

    /// The number of a quantity of dimension one, if it was written with the
    /// unit one or with none.
    pub(in crate::batch::evaluation) fn plain(&self) -> Option<&Literal> {
        let same = |read: &Literal| operators::equal(read, &self.number);
        self.ratio().filter(|_| self.reading().is_none_or(same))
    }

    pub(in crate::batch::evaluation) fn of_dimension_one(number: Literal) -> Self {
        Self {
            measure: Some(Quantity::free(Dimension::default())),
            ..Self::scalar(number)
        }
    }

    /// The number that was written with a unit, before any conversion.
    pub(in crate::batch::evaluation) fn reading(&self) -> Option<&Literal> {
        self.reading.as_ref().map(|raw| &raw.number)
    }

    /// The unit or scale that the number was written with.
    pub(in crate::batch::evaluation) fn written_reference(&self) -> Option<Handle> {
        self.reading.as_ref().map(|raw| raw.reference)
    }

    /// Whether the number is a multiple of the unit that it was written with.
    pub(in crate::batch::evaluation) fn is_linear(&self) -> bool {
        self.reading.as_ref().is_some_and(|raw| raw.linear)
    }

    pub(in crate::batch::evaluation) fn zero(&self) -> Self {
        Self {
            number: Literal::Integer(0),
            reading: None,
            measure: self.measure.clone(),
            units: self.units.clone(),
        }
    }

    pub(in crate::batch::evaluation) fn is_numeric(&self) -> bool {
        complex::is_number(&self.number)
    }

    /// Whether a feature that declares this quantity can have the value. The
    /// result of a formula has a dimension but no declared kind.
    pub(in crate::batch::evaluation) fn fits(&self, declared: &Quantity) -> bool {
        !self.measure.as_ref().is_some_and(|q| {
            matches!(
                declared.compatible(q),
                Err(QuantityIssue::Dimension | QuantityIssue::Kind)
            )
        })
    }

    pub(in crate::batch::evaluation) fn projected(self) -> Answer<EvaluatedQuantity> {
        // A point on a scale is not a multiple of its unit.
        if self.measure.is_some_and(|q| q.bound == Some(true)) {
            return Err(Stop::Unsupported);
        }
        Ok(EvaluatedQuantity {
            number: self.number,
            units: self.units,
        })
    }

    /// Apply an operator. An `exact` one is refused if it loses an exact offset.
    pub(in crate::batch::evaluation) fn combine(
        self,
        op: &str,
        rhs: Self,
        exact: bool,
        budget: &mut Budget,
    ) -> Numeric<Self> {
        let arithmetic = if exact { offset_arithmetic } else { rounded };
        let number = arithmetic(op, &self.number, &rhs.number, budget)?;
        self.combined(op, rhs, number)
    }
}

/// The nearest binary64 number, unless it overflows or vanishes.
pub(in crate::batch::evaluation) fn rounded(
    op: &str,
    a: &Literal,
    b: &Literal,
    budget: &mut Budget,
) -> Numeric<Literal> {
    if complex::is_complex(a) || complex::is_complex(b) {
        return complex::arithmetic(op, a, b, budget);
    }
    let mut values = operators::arithmetic(op, a, b, budget)?;
    let number = values.pop().ok_or(QuantityError::Arithmetic)?;
    match number {
        Literal::Real(n) if !n.is_finite() => Err(QuantityError::Arithmetic),
        number => Ok(number),
    }
}

impl Batch {
    /// The same quantity with its reading in another unit or on a scale.
    pub(in crate::batch::evaluation) fn converted_quantity(
        &self,
        mut value: Magnitude,
        reference: Handle,
        bindings: std::sync::Arc<super::UnitBindings>,
    ) -> Numeric<Magnitude> {
        let unit = if self.kind(reference)? == Kind::FeatureReferenceExpression {
            self.quantity_referent(reference)?
        } else {
            reference
        };
        let measured = |n| self.measured_number(Literal::Integer(n), reference, bindings.clone());
        let one = measured(1)?;
        let linear = one.is_linear();
        let from = value.measure.as_ref().ok_or(Error::WrongKind)?;
        let to = one.measure.ok_or(Error::WrongKind)?;
        from.compatible(&to)?;
        let mut budget = Budget(1 << 20);
        let number = if linear {
            self.number_in(&value, unit, &bindings)?
        } else if !same_units(&value.units, &one.units) {
            return Err(QuantityError::NoConversion);
        } else if to.bound == Some(true) {
            let zero = measured(0)?.number;
            let mut above = |n| rounded("-", n, &zero, &mut budget);
            let (distance, step) = (above(&value.number)?, above(&one.number)?);
            rounded("/", &distance, &step, &mut budget)?
        } else {
            self.logarithmic_reading(unit, &value.number, &mut budget)?
        };
        // A point becomes an amount in a unit, an amount a point on a scale.
        if from.bound != to.bound {
            value.measure = Some(to);
        }
        value.reading = Some(Reading {
            number,
            reference,
            bindings,
            linear,
            cycle: None,
        });
        Ok(value)
    }

    /// Round or take the absolute value of a reading in its own unit.
    pub(in crate::batch::evaluation) fn adjusted_quantity(
        &self,
        op: &str,
        mut value: Magnitude,
        budget: &mut Budget,
    ) -> Numeric<Magnitude> {
        let Some(raw) = value.reading.take() else {
            if op == "abs" {
                return value.unary(op, budget);
            }
            return Err(Error::Unsupported.into());
        };
        let number = adjust(op, raw.number, budget)?;
        let mut adjusted = self.measured_number(number, raw.reference, raw.bindings)?;
        adjusted.measure = value.measure;
        Ok(adjusted)
    }
}
