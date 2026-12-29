//! Complex numbers. The parts are the numbers of the real operations, with the
//! exact ratio or the error of each.
use super::quantity::{rounded, QuantityError};
use super::{operators, ratios, Budget, Error, Literal};
use std::cmp::Ordering;

type Numeric<T> = Result<T, QuantityError>;

/// A complex number in Cartesian form. Both parts are finite real numbers.
#[derive(Clone, Debug, PartialEq)]
pub struct EvaluatedComplex {
    pub re: Literal,
    pub im: Literal,
}

const ZERO: Literal = Literal::Integer(0);

// One zero, so that a sign cannot choose the side of a branch cut.
fn part(number: Literal) -> Literal {
    match number {
        Literal::Real(x) => Literal::Real(x + 0.),
        number => number,
    }
}

pub(super) fn cartesian(re: Literal, im: Literal) -> Literal {
    let (re, im) = (part(re), part(im));
    Literal::Complex(EvaluatedComplex { re, im }.into())
}

pub(super) fn is_complex(value: &Literal) -> bool {
    matches!(value, Literal::Complex(_))
}

/// Whether the value is a finite number, real or complex.
pub(super) fn is_number(value: &Literal) -> bool {
    is_complex(value) || operators::finite(value)
}

fn is_zero(number: &Literal) -> bool {
    operators::equal(number, &ZERO)
}

/// The parts of a real or complex number.
fn parts(number: &Literal) -> [&Literal; 2] {
    match number {
        Literal::Complex(z) => [&z.re, &z.im],
        real => [real, &ZERO],
    }
}

impl EvaluatedComplex {
    pub(super) fn is_real(&self) -> bool {
        is_zero(&self.im)
    }

    /// The parts as binary64 numbers. None if one of them is an integer that
    /// has no such value.
    pub fn to_f64(&self) -> Option<(f64, f64)> {
        let real = |part| operators::real(part).ok();
        Some((real(&self.re)?, real(&self.im)?))
    }
}

/// Whether two numbers are equal. None if rounding could change that.
pub(super) fn same(a: &Literal, b: &Literal) -> Option<bool> {
    if !is_number(a) || !is_number(b) {
        return Some(false);
    }
    let ([a, b], [c, d]) = (parts(a), parts(b));
    match (operators::same(a, c), operators::same(b, d)) {
        (Some(x), Some(y)) => Some(x && y),
        (Some(false), _) | (_, Some(false)) => Some(false),
        _ => None,
    }
}

fn negative(number: &Literal, budget: &mut Budget) -> Numeric<Literal> {
    let mut values = operators::unary("-", vec![number.clone()], budget)?;
    values.pop().ok_or(QuantityError::Arithmetic)
}

/// The number with the opposite sign.
pub(super) fn negated(z: &EvaluatedComplex, budget: &mut Budget) -> Numeric<Literal> {
    Ok(cartesian(
        negative(&z.re, budget)?,
        negative(&z.im, budget)?,
    ))
}

// a * b + c * d
fn product_part([a, b, c, d]: [&Literal; 4], budget: &mut Budget) -> Numeric<Literal> {
    let (first, second) = (rounded("*", a, b, budget)?, rounded("*", c, d, budget)?);
    rounded("+", &first, &second, budget)
}

fn product(x: &Literal, y: &Literal, budget: &mut Budget) -> Numeric<Literal> {
    let ([a, b], [c, d]) = (parts(x), parts(y));
    let minus = negative(b, budget)?;
    let re = product_part([a, c, &minus, d], budget)?;
    Ok(cartesian(re, product_part([a, d, b, c], budget)?))
}

fn square(z: &Literal, budget: &mut Budget) -> Numeric<Literal> {
    let [a, b] = parts(z);
    product_part([a, a, b, b], budget)
}

// Divide by the larger part of the divisor first. No square is needed, which
// could be out of range.
fn quotient(x: &Literal, y: &Literal, budget: &mut Budget) -> Numeric<Literal> {
    let ([a, b], [c, d]) = (parts(x).map(Clone::clone), parts(y).map(Clone::clone));
    if is_zero(&c) && is_zero(&d) {
        return Err(QuantityError::Arithmetic);
    }
    let turned = operators::real(&c)?.abs() < operators::real(&d)?.abs();
    let [a, b, c, d] = if turned {
        [b, negative(&a, budget)?, d, negative(&c, budget)?]
    } else {
        [a, b, c, d]
    };
    let (one, slope) = (Literal::Integer(1), rounded("/", &d, &c, budget)?);
    let size = product_part([&c, &one, &d, &slope], budget)?;
    let re = product_part([&a, &one, &b, &slope], budget)?;
    let im = product_part([&b, &one, &negative(&a, budget)?, &slope], budget)?;
    Ok(cartesian(
        rounded("/", &re, &size, budget)?,
        rounded("/", &im, &size, budget)?,
    ))
}

pub(super) fn modulus(z: &EvaluatedComplex, budget: &mut Budget) -> Numeric<Literal> {
    if let Ok(size) = square(&Literal::Complex(z.clone().into()), budget) {
        return ratios::root(&size);
    }
    // The squares are out of range. Those of the parts over the larger one are not.
    let steep = operators::real(&z.re)?.abs() < operators::real(&z.im)?.abs();
    let (large, small) = if steep {
        (&z.im, &z.re)
    } else {
        (&z.re, &z.im)
    };
    let slope = cartesian(Literal::Integer(1), rounded("/", small, large, budget)?);
    let size = rounded("*", large, &ratios::root(&square(&slope, budget)?)?, budget)?;
    super::quantity::adjust("abs", size, budget)
}

/// The angle from the positive real axis, above -pi and up to pi. Zero has
/// none.
pub(super) fn argument(number: &Literal) -> Numeric<Literal> {
    let [re, im] = parts(number);
    if is_zero(re) && is_zero(im) {
        return Err(QuantityError::Arithmetic);
    }
    match operators::compare(re, &ZERO) {
        Some(Ordering::Less) if is_zero(im) => Ok(ratios::pi()),
        Some(Ordering::Greater) if is_zero(im) => {
            ratios::literal("0.0").ok_or(QuantityError::Arithmetic)
        }
        _ => ratios::angle(re, im).ok_or(QuantityError::Close),
    }
}

/// The number at a distance from zero in the direction of an angle.
pub(super) fn polar(size: &Literal, angle: &Literal, budget: &mut Budget) -> Numeric<Literal> {
    if operators::binary_less(size, &ZERO) {
        return Err(QuantityError::Arithmetic);
    }
    let mut part = |name, apply: fn(f64) -> f64| {
        let direction = ratios::function(name, apply, angle)?;
        rounded("*", size, &direction, budget)
    };
    Ok(cartesian(part("cos", f64::cos)?, part("sin", f64::sin)?))
}

fn whole_power(base: &Literal, exponent: i128, budget: &mut Budget) -> Numeric<Literal> {
    let mut count = exponent.unsigned_abs();
    let mut square = base.clone();
    let mut power = cartesian(Literal::Integer(1), ZERO);
    while count > 0 {
        budget.spend(1)?;
        if count % 2 == 1 {
            power = product(&power, &square, budget)?;
        }
        count /= 2;
        if count > 0 {
            square = product(&square, &square, budget)?;
        }
    }
    if exponent < 0 {
        return quotient(&Literal::Integer(1), &power, budget);
    }
    Ok(power)
}

// The principal value, unless the exponent is an integer.
fn power(base: &Literal, exponent: &Literal, budget: &mut Budget) -> Numeric<Literal> {
    let [n, turn] = parts(exponent);
    if is_zero(turn) {
        match super::integers::whole(n) {
            Some(Literal::Integer(n)) => return whole_power(base, n, budget),
            Some(_) => return Err(Error::Unsupported.into()),
            None => (),
        }
    }
    let [re, im] = parts(base);
    if is_zero(turn) && is_zero(im) && !operators::binary_less(re, &ZERO) {
        return Ok(cartesian(rounded("^", re, n, budget)?, ZERO));
    }
    // Zero has no direction, so it has no other powers.
    let angle = argument(base)?;
    let apply = |name, function, number: &Literal| ratios::function(name, function, number);
    let size = apply("ln", f64::ln, &square(base, budget)?)?;
    let logarithm = rounded("/", &size, &Literal::Integer(2), budget)?;
    let size = product_part([n, &logarithm, &negative(turn, budget)?, &angle], budget)?;
    let angle = product_part([n, &angle, turn, &logarithm], budget)?;
    let size = apply("exp", f64::exp, &size)?;
    polar(&size, &angle, budget)
}

/// An operation with at least one complex operand or result. Complex numbers
/// have no order and no remainder.
pub(super) fn arithmetic(
    op: &str,
    x: &Literal,
    y: &Literal,
    budget: &mut Budget,
) -> Numeric<Literal> {
    if !is_number(x) || !is_number(y) {
        return Err(Error::WrongKind.into());
    }
    match op {
        "+" | "-" => {
            let ([a, b], [c, d]) = (parts(x), parts(y));
            Ok(cartesian(
                rounded(op, a, c, budget)?,
                rounded(op, b, d, budget)?,
            ))
        }
        "*" => product(x, y, budget),
        "/" => quotient(x, y, budget),
        "^" | "**" => power(x, y, budget),
        _ => Err(Error::WrongKind.into()),
    }
}
