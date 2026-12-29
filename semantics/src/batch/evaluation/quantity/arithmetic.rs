//! Numeric projection is opt-in. The model-level evaluator must retain
//! symbolic quantities and their original measurement references.
use super::dimension::{evidence, Quantity};
use super::formula::DEPTH;
use super::{
    complex, operators, ratios, Batch, Budget, Error, Handle, Kind, Literal, Product,
    QuantityIssue, Stop, UnitBindings, UnitPower,
};

mod projection;
mod rounded;
pub(in crate::batch::evaluation) use rounded::rounded;

/// Why a scalar quantity could not be reduced to model-declared reference units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuantityError {
    Model(Error),
    Incompatible(QuantityIssue),
    /// The requested target is not a measurement unit declaration.
    ExpectedUnit,
    /// A named feature has no persistent numeric binding.
    NoValue,
    /// The operands have no common linear conversion in the model.
    NoConversion,
    /// The reference denotes a point and needs an origin.
    AbsoluteScale,
    /// An exact integer or additive offset would be lost in binary64, or the
    /// result is too large or too small for it.
    Precision,
    /// Rounding could change the answer of a comparison or of another step.
    Close,
    /// Division by zero, or a root of a negative number.
    Arithmetic,
}

impl QuantityError {
    /// Whether the operation has no result, whatever else is implemented.
    pub fn contradicts(self) -> bool {
        use QuantityIssue::{Dimension, Kind, Role};
        matches!(
            self,
            Self::Arithmetic | Self::Incompatible(Dimension | Kind | Role)
        )
    }
}

/// What there is to say about an expression that rounding leaves open.
pub(in crate::batch::evaluation) const CLOSE: &str =
    "is too close to decide, rounding could change the answer";

impl std::fmt::Display for QuantityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use QuantityIssue::*;
        f.write_str(match self {
            Self::Model(Error::WrongKind) => "expected an expression for a quantity with a unit",
            Self::Model(error) => return error.fmt(f),
            Self::ExpectedUnit => "expected a measurement unit",
            Self::NoValue => "no persistent numeric binding",
            Self::NoConversion => "no common reference unit",
            Self::AbsoluteScale => "absolute scales need an origin",
            Self::Incompatible(UnknownDimension | UnknownRole) => {
                "quantity dimension or measurement role unresolved"
            }
            Self::Incompatible(Dimension) => "incompatible dimensions",
            Self::Incompatible(Kind) => "incompatible quantity kinds",
            Self::Incompatible(Role) => "bound point on an absolute scale",
            Self::Close => CLOSE.trim_start_matches("is "),
            Self::Precision => "quantity would lose precision in the binary64 result",
            Self::Arithmetic => "undefined or out of range quantity arithmetic",
        })
    }
}

impl std::error::Error for QuantityError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Model(error) => Some(error),
            _ => None,
        }
    }
}

pub(super) type Numeric<T> = Result<T, QuantityError>;

impl From<Error> for QuantityError {
    fn from(error: Error) -> Self {
        Self::Model(error)
    }
}

impl From<Stop> for QuantityError {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Error(e) => Self::Model(e),
            Stop::Unresolved(_) => Self::Model(Error::Pending),
            Stop::Unbounded => Self::Model(Error::Cycle),
            Stop::NotEvaluable => Self::NoValue,
            Stop::Unsupported => Self::Model(Error::Unsupported),
            Stop::Quantity(error) => error,
        }
    }
}

impl From<QuantityIssue> for QuantityError {
    fn from(issue: QuantityIssue) -> Self {
        Self::Incompatible(issue)
    }
}

// Rounding is defined on a reading in its own measurement reference.
// Keep that evidence only until arithmetic constructs a new quantity.
#[derive(Clone)]
struct Reading {
    number: Literal,
    reference: Handle,
    bindings: std::sync::Arc<UnitBindings>,
    linear: bool,
    /// The period of a cyclic scale. Readings that differ by it are equal.
    cycle: Option<Box<Literal>>,
}

#[derive(Clone)]
pub struct Magnitude {
    pub(in crate::batch::evaluation) number: Literal,
    reading: Option<Reading>,
    measure: Option<Quantity>,
    pub(in crate::batch::evaluation) units: Vec<(Handle, UnitPower)>,
}

impl Magnitude {
    pub fn into_reference(self) -> Numeric<super::super::EvaluatedQuantity> {
        self.measure.ok_or(Error::WrongKind)?;
        Ok(super::super::EvaluatedQuantity {
            number: self.number,
            units: self.units,
        })
    }

    pub fn converted(&self, batch: &Batch, unit: Handle) -> Numeric<Literal> {
        batch.convert_number(self, unit)
    }
}

fn same_units(left: &[(Handle, UnitPower)], right: &[(Handle, UnitPower)]) -> bool {
    left.len() == right.len() && right.iter().all(|term| left.contains(term))
}

pub(in crate::batch::evaluation) fn adjust(
    op: &str,
    number: Literal,
    budget: &mut Budget,
) -> Numeric<Literal> {
    use Literal::{BigInteger, Integer, Ratio, Real};
    match (op, &number) {
        ("floor" | "round", Integer(_) | BigInteger(_)) => return Ok(number),
        ("floor" | "round", Real(_) | Ratio(_)) => {
            return ratios::whole(op, &number).ok_or(QuantityError::Close)
        }
        ("abs", Real(x)) => return Ok(Real(x.abs())),
        ("abs", Literal::Complex(z)) => return complex::modulus(z, budget),
        // Its sign is not known, so it can be another number.
        ("abs", Ratio(_)) if operators::compare(&number, &Integer(0)).is_none() => {
            let (near, error) = ratios::about(&number).ok_or(QuantityError::Close)?;
            let origin = ("abs", ratios::origin(&number));
            return Ok(ratios::rounded(near.abs(), error, origin));
        }
        ("abs", Ratio(r)) if r.to_f64() < 0. => (),
        ("abs", Ratio(_)) => return Ok(number),
        ("abs", _) if !operators::binary_less(&number, &Integer(0)) => return Ok(number),
        ("abs" | "-", _) => (),
        _ => return Err(Error::Unsupported.into()),
    }
    operators::unary("-", vec![number], budget)?
        .pop()
        .ok_or(QuantityError::Arithmetic)
}

// A placement must also keep a fractional offset at a large coordinate.
fn arithmetic(op: &str, a: &Literal, b: &Literal, budget: &mut Budget) -> Numeric<Literal> {
    let value = offset_arithmetic(op, a, b, budget)?;
    if let (Literal::Real(_) | Literal::Ratio(_), "+" | "-") = (&value, op) {
        let whole = |x| operators::real(x).map(|x| x.fract() == 0.);
        if whole(&value)? && whole(a)? != whole(b)? {
            return Err(QuantityError::Precision);
        }
    }
    Ok(value)
}

fn offset_arithmetic(op: &str, a: &Literal, b: &Literal, budget: &mut Budget) -> Numeric<Literal> {
    if op == "/" {
        if let Some(q) = crate::batch::evaluation::integers::exact_quotient(a, b, budget)? {
            return Ok(q);
        }
    }
    let mut values = operators::arithmetic(op, a, b, budget).map_err(|error| match error {
        Stop::Unsupported if op == "/" => QuantityError::Precision,
        other => other.into(),
    })?;
    let value = values.pop().ok_or(QuantityError::Arithmetic)?;
    if let Literal::Real(_) | Literal::Ratio(_) = value {
        let n = operators::real(&value)?;
        if matches!(op, "+" | "-") {
            let first = operators::real(a)?;
            let second = operators::real(b)?;
            let addend = if op == "-" { -second } else { second };
            // Reject an offset that is lost at a large coordinate.
            if (n == first && addend != 0.) || (n == addend && first != 0.) {
                return Err(QuantityError::Precision);
            }
        }
        if !n.is_finite() {
            return Err(QuantityError::Arithmetic);
        }
    }
    Ok(value)
}

impl Magnitude {
    pub(in crate::batch::evaluation) fn scalar(number: Literal) -> Self {
        Self {
            number,
            reading: None,
            measure: None,
            units: Vec::new(),
        }
    }

    pub(in crate::batch::evaluation) fn unary(
        mut self,
        op: &str,
        budget: &mut Budget,
    ) -> Numeric<Self> {
        if op == "+" {
            return Ok(self);
        }
        if self.measure.as_ref().is_some_and(|q| q.bound == Some(true)) {
            return Err(QuantityIssue::Role.into());
        }
        self.number = adjust(op, self.number, budget)?;
        if let Some(raw) = self.reading.take().filter(|r| r.linear) {
            self.reading = Some(Reading {
                number: adjust(op, raw.number, budget)?,
                ..raw
            });
        }
        Ok(self)
    }

    pub(in crate::batch::evaluation) fn comparable(&self, rhs: &Self) -> Numeric<()> {
        let a = self.measure.as_ref().ok_or(Error::WrongKind)?;
        let b = rhs.measure.as_ref().ok_or(Error::WrongKind)?;
        a.compare(b)?;
        if !same_units(&self.units, &rhs.units) {
            return Err(QuantityError::NoConversion);
        }
        if Self::leaves_cycle("==", &[self, rhs]) {
            return Err(QuantityError::NoConversion);
        }
        Ok(())
    }

    /// Whether the operation needs a number that is taken back into the cycle of
    /// a scale (SysML 9.8.3.2.10): a result, or an amount outside of the cycle.
    pub(in crate::batch::evaluation) fn leaves_cycle(op: &str, operands: &[&Self]) -> bool {
        let of = |q: &Self| q.reading.as_ref().and_then(|raw| raw.cycle.clone());
        let Some(cycle) = operands.iter().find_map(|q| of(q)) else {
            return false;
        };
        let inside = |n| {
            !operators::binary_less(n, &Literal::Integer(0)) && operators::binary_less(n, &cycle)
        };
        matches!(op, "+" | "-" | "*" | "/" | "%" | "^" | "**")
            || operands
                .iter()
                .any(|q| of(q).is_none() && !inside(&q.number))
    }

    pub(in crate::batch::evaluation) fn extremum(self, op: &str, rhs: Self) -> Numeric<Self> {
        self.comparable(&rhs)?;
        Ok(if operators::choose_right(op, &self.number, &rhs.number)? {
            rhs
        } else {
            self
        })
    }

    // The measure of an operation, independently of how its number rounds.
    fn combined(mut self, op: &str, rhs: Self, number: Literal) -> Numeric<Self> {
        if Self::leaves_cycle(op, &[&self, &rhs]) {
            return Err(QuantityError::NoConversion);
        }
        self.reading = None;
        self.number = number;
        if self.measure.is_none() && rhs.measure.is_none() {
            return Ok(self);
        }
        if !matches!(op, "+" | "-")
            && [&self.measure, &rhs.measure]
                .into_iter()
                .flatten()
                .any(|q| q.bound == Some(true))
        {
            return Err(QuantityIssue::Role.into());
        }
        self.measure = Some(match op {
            "+" | "-" => {
                let a = self.measure.ok_or(QuantityIssue::Dimension)?;
                let b = rhs.measure.ok_or(QuantityIssue::Dimension)?;
                let quantity = a.sum(op, b)?;
                if !same_units(&self.units, &rhs.units) {
                    return Err(QuantityError::NoConversion);
                }
                quantity
            }
            "*" | "/" => self.product(op, rhs)?,
            "^" | "**" => self.power(rhs)?,
            _ => return Err(Error::Unsupported.into()),
        });
        Ok(self)
    }

    fn product(&mut self, op: &str, rhs: Self) -> Numeric<Quantity> {
        let mut product = Product {
            units: std::mem::take(&mut self.units),
            ..Product::default()
        };
        for (unit, power) in rhs.units {
            let exponent = if op == "/" { power.negate()? } else { power };
            product.unit(unit, exponent)?;
        }
        product.units.retain(|&(_, power)| power != UnitPower::ZERO);
        self.units = product.units;
        match (self.measure.take(), rhs.measure) {
            (Some(a), None) => Ok(a),
            (None, Some(b)) if op == "*" => Ok(b),
            (a, Some(b)) => {
                let lhs = a
                    .map(Quantity::free_dimension)
                    .transpose()?
                    .unwrap_or_default();
                Ok(Quantity::free(lhs.product(op, b.free_dimension()?)?))
            }
            (None, None) => unreachable!(),
        }
    }

    fn power(&mut self, rhs: Self) -> Numeric<Quantity> {
        if rhs.measure.is_some() {
            return Err(QuantityIssue::Dimension.into());
        }
        let exponent = UnitPower::read(&rhs.number)?;
        let a = self.measure.take().ok_or(QuantityIssue::Dimension)?;
        for (_, power) in &mut self.units {
            *power = power.multiply(exponent)?;
        }
        self.units.retain(|&(_, power)| power != UnitPower::ZERO);
        Ok(Quantity::free(a.free_dimension()?.power(exponent)?))
    }
}
