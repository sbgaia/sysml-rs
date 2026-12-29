//! Real numbers that are known exactly. A decimal literal is a rational
//! number, and so are the sums, products and quotients of such numbers. With
//! the ratio, a comparison sees the number and not its rounding. Any other
//! function gives a rounded number, which stands for the numbers around it.
use super::quantity::QuantityError;
use super::{Error, Literal};
use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{FromPrimitive, Signed, ToPrimitive, Zero};
use std::cmp::Ordering;
use std::hash::{DefaultHasher, Hash, Hasher};

/// Numerator and denominator.
type Pair = (BigInt, BigInt);

// A larger ratio is rounded. Every literal but the smallest fits.
const BITS: u64 = 1024;

/// A real number while a calculation runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Ratio {
    near: f64,
    /// The ratio in lowest terms with a positive denominator.
    exact: Result<Pair, Rounded>,
}

#[derive(Clone, Debug, PartialEq)]
struct Rounded {
    /// How far the number can be from the one that it stands for.
    error: f64,
    /// The number is this multiple of the one that a calculation gives, known
    /// by its hash. So 2 * x is x + x, and x / 1 is x, whatever x is.
    factor: Literal,
    origin: u64,
}

impl Ratio {
    /// The nearest binary64 number.
    pub fn to_f64(&self) -> f64 {
        self.near
    }
}

/// The next whole number below, or the nearest one and the even one of two.
/// None if the rounding of the number could change it.
pub(super) fn whole(op: &str, number: &Literal) -> Option<Literal> {
    let whole = match exact(number) {
        Some((top, bottom)) if op == "floor" => top.div_floor(&bottom),
        Some((top, bottom)) => {
            let double: BigInt = top * 2 + &bottom;
            let (up, rest) = double.div_mod_floor(&(bottom * 2));
            let tie = rest.is_zero() && up.is_odd();
            up - i32::from(tie)
        }
        None => {
            let (near, error) = about(number)?;
            let [low, high] = [near - error, near + error].map(|x| match op {
                "floor" => x.floor(),
                _ => x.round_ties_even(),
            });
            BigInt::from_f64(low).filter(|_| low == high)?
        }
    };
    real((whole, 1.into()))
}

/// The number that a text in the notation of a literal gives.
pub(super) fn literal(text: &str) -> Option<Literal> {
    let near = text.parse().ok()?;
    let exact = decimal(text).and_then(real);
    Some(exact.unwrap_or_else(|| nearly(near, text)))
}

use crate::builder::digits;

fn decimal(text: &str) -> Option<Pair> {
    let (digits, shift) = digits(text)?;
    // A longer number or a larger power of ten exceeds the limit.
    if digits.len() > 310 || shift.unsigned_abs() > 640 {
        return None;
    }
    let digits: BigInt = digits.parse().ok()?;
    let power = BigInt::from(10).pow(shift.unsigned_abs());
    Some(if shift < 0 {
        (digits, power)
    } else {
        (digits * power, 1.into())
    })
}

/// The real number top / bottom, with its ratio if that is small enough. None
/// if binary64 has no normal number for it.
pub(super) fn real((top, bottom): Pair) -> Option<Literal> {
    if bottom.is_zero() {
        return None;
    }
    // Reducing costs the square of the size. Only powers are larger than this.
    if top.bits() + bottom.bits() > 4 * BITS {
        return nearest(&top, &bottom).map(|near| nearly(near, (top, bottom)));
    }
    let divisor = top.gcd(&bottom) * bottom.signum();
    let (top, bottom) = (top / &divisor, bottom / divisor);
    let near = nearest(&top, &bottom)?;
    let small = top.bits() + bottom.bits() <= BITS;
    let pair = (top, bottom);
    Some(if small {
        let exact = Ok(pair);
        Literal::Ratio(Ratio { near, exact }.into())
    } else {
        nearly(near, pair)
    })
}

/// The result of a calculation, which can differ from the number it stands
/// for by this error.
pub(super) fn rounded(near: f64, error: f64, calculation: impl Hash) -> Literal {
    multiple(near, error, Literal::Integer(1), hash(calculation))
}

fn multiple(near: f64, error: f64, factor: Literal, origin: u64) -> Literal {
    let exact = Err(Rounded {
        error,
        factor,
        origin,
    });
    Literal::Ratio(Ratio { near, exact }.into())
}

pub(super) fn pi() -> Literal {
    nearly(std::f64::consts::PI, "pi")
}

fn nearly(near: f64, calculation: impl Hash) -> Literal {
    rounded(near, last_digit(near), calculation)
}

// No number is rounded to more than this, also below the normal ones.
fn last_digit(near: f64) -> f64 {
    near.abs().max(f64::MIN_POSITIVE) * f64::EPSILON
}

fn hash(calculation: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    calculation.hash(&mut hasher);
    hasher.finish()
}

/// Stands for a number in the calculation of another one.
pub(super) fn origin(number: &Literal) -> u64 {
    match number {
        Literal::Real(x) => hash(x.to_bits()),
        _ => match parts(number) {
            Some(r) => hash((r.origin, origin(&r.factor))),
            None => hash(exact(number)),
        },
    }
}

/// The nearest binary64 number and how far the number can be from it.
pub(super) fn about(number: &Literal) -> Option<(f64, f64)> {
    let near = match number {
        Literal::Real(x) if x.is_finite() => return Some((*x, 4. * f64::EPSILON * x.abs())),
        Literal::Real(x) => return Some((*x, 0.)),
        Literal::Infinity => return Some((f64::INFINITY, 0.)),
        Literal::Ratio(r) => match &r.exact {
            Err(rounded) => return Some((r.near, rounded.error)),
            Ok(_) => r.near,
        },
        // A larger integer is above every other finite number.
        _ => exact(number)?.0.to_f64()?.clamp(f64::MIN, f64::MAX),
    };
    Some((near, near.abs() * f64::EPSILON))
}

// The quotient has more than twice the digits of binary64. Its last one tells
// whether something is left, so that the result is rounded only once.
fn nearest(top: &BigInt, bottom: &BigInt) -> Option<f64> {
    let shift = i32::try_from(bottom.bits()).ok()? - i32::try_from(top.bits()).ok()? + 128;
    let (top, bottom) = (top << shift.max(0), bottom << (-shift).max(0));
    let (quotient, rest) = top.div_rem(&bottom);
    let half = shift / 2;
    let number: BigInt = quotient * 2 + rest.signum() * bottom.signum();
    let near = number.to_f64()? * 2f64.powi(-half) * 2f64.powi(half - shift - 1);
    (near.is_normal() || number.is_zero()).then_some(near)
}

/// The ratio of a number that is not rounded.
pub(super) fn exact(number: &Literal) -> Option<Pair> {
    match number {
        Literal::Integer(n) => Some(((*n).into(), 1.into())),
        Literal::BigInteger(n) => Some((n.as_ref().clone(), 1.into())),
        Literal::Ratio(r) => r.exact.clone().ok(),
        _ => None,
    }
}

/// An operation on two numbers that are not rounded. The result is rounded
/// once at most, also that of a power, which would multiply an error of its base.
pub(super) fn arithmetic(op: &str, x: &Literal, y: &Literal) -> Option<Literal> {
    let ((a, b), (c, d)) = (exact(x)?, exact(y)?);
    real(match op {
        "+" => (a * &d + c * &b, b * d),
        "-" => (a * &d - c * &b, b * d),
        "*" => (a * c, b * d),
        "/" => (a * d, b * c),
        "%" if !c.is_zero() => (a * &d % (c * &b), b * d),
        "^" | "**" if d == 1.into() => {
            let count = c.magnitude().to_u32()?;
            let (a, b) = if c.is_negative() { (b, a) } else { (a, b) };
            if u64::from(count) * (a.bits() + b.bits()) > 4 * BITS {
                return None;
            }
            (a.pow(count), b.pow(count))
        }
        "^" | "**" if c == 1.into() && d == 2.into() && !a.is_negative() => {
            let (x, y) = (a.sqrt(), b.sqrt());
            (&x * &x == a && &y * &y == b).then_some((x, y))?
        }
        _ => return None,
    })
}

/// The binary64 result of an operation, with the distance that it can have from
/// the one of the numbers that its rounded operands stand for. None if nothing
/// can be said about that.
pub(super) fn inexact(op: &str, x: &Literal, y: &Literal, value: f64) -> Option<Literal> {
    let ((a, e), (b, f)) = (about(x)?, about(y)?);
    // A factor without error adds none, even next to an infinite one.
    let part = |size: f64, error: f64| if error == 0. { 0. } else { size.abs() * error };
    // An error next to a rounded divisor or base.
    let over = |x: f64, by: f64, error| part(1. / (x.abs() - by).max(0.), error);
    let quotient = |q: f64| over(b, f, e + part(q, f));
    let error = match op {
        "+" | "-" => e + f,
        "*" => part(a, f) + part(b, e) + e * f,
        "/" => quotient(value),
        "%" => {
            let count = a / b;
            let error = quotient(count) + count.abs() * f64::EPSILON;
            let count = (count - error).trunc();
            (count == (a / b + error).trunc()).then_some(e + part(count, f))?
        }
        _ => part(
            value,
            (part(b.abs() + f, over(a, e, e)) + part(a.abs().ln(), f)).exp_m1(),
        ),
    };
    let error = Some(error + last_digit(value)).filter(|error| error.is_finite())?;
    // The divisor is not zero, or the error would be infinite.
    if let (Some(a), Some(b), "/") = (parts(x), parts(y), op) {
        if a.origin == b.origin {
            return arithmetic(op, &a.factor, &b.factor);
        }
    }
    if let Some((factor, origin)) = same_origin(op, x, y) {
        return Some(if exact(&factor)?.0.is_zero() {
            factor
        } else {
            multiple(value, error, factor, origin)
        });
    }
    let mut origins = [origin(x), origin(y)];
    if matches!(op, "+" | "*") {
        origins.sort_unstable();
    }
    let op = if op == "**" { "^" } else { op };
    Some(rounded(value, error, (op, origins)))
}

fn parts(number: &Literal) -> Option<&Rounded> {
    match number {
        Literal::Ratio(r) => r.exact.as_ref().err(),
        _ => None,
    }
}

// The result as a multiple of the number that an operand is a multiple of.
fn same_origin(op: &str, x: &Literal, y: &Literal) -> Option<(Literal, u64)> {
    let sum = matches!(op, "+" | "-");
    let zero = |n| sum && exact(n).is_some_and(|(top, _)| top.is_zero());
    let (a, b, origin) = match (parts(x), parts(y)) {
        (Some(a), Some(b)) if sum && a.origin == b.origin => (&a.factor, &b.factor, a.origin),
        (Some(a), None) if zero(y) || matches!(op, "*" | "/") => (&a.factor, y, a.origin),
        (None, Some(b)) if zero(x) || op == "*" => (x, &b.factor, b.origin),
        _ => return None,
    };
    let factor = arithmetic(op, a, b)?;
    exact(&factor).map(|_| (factor, origin))
}

/// The order of two multiples of one number, which its sign decides.
pub(super) fn order(x: &Literal, y: &Literal) -> Option<Ordering> {
    let (a, b) = (parts(x)?, parts(y)?);
    let order = super::operators::compare(&a.factor, &b.factor)?;
    let ((near, error), (factor, _)) = (about(x)?, about(&a.factor)?);
    match order {
        _ if a.origin != b.origin => None,
        Ordering::Equal => Some(order),
        _ if near.abs() <= error => None,
        _ if near.is_sign_negative() != factor.is_sign_negative() => Some(order.reverse()),
        _ => Some(order),
    }
}

/// A function with the error that its rounded argument causes. Fails if the
/// number has no value.
pub(super) fn function(
    name: &str,
    apply: fn(f64) -> f64,
    number: &Literal,
) -> Result<Literal, QuantityError> {
    let (x, error) = about(number).ok_or(Error::WrongKind)?;
    // A wave can turn between the ends, which then show no error.
    if error > 1. && matches!(name, "sin" | "cos") {
        return Err(QuantityError::Close);
    }
    // The two next to the number bound a function without turns, the outer two a wave.
    let ends = [-2., -1., 1., 2.].map(|n| apply(x + n * error));
    // Rounding can lead just out of the domain, as beyond the cosine 1.
    let places = [x, 0., 1., -1.]
        .into_iter()
        .filter(|at| *at == x || exact(number).is_none() && (at - x).abs() <= error);
    // An end out of the domain gives none, but the edge of the domain does.
    let edges = places.map(apply);
    let mut values = edges.clone();
    let value = values.find(|v| !v.is_nan()).ok_or(Error::WrongKind)?;
    let error = ends
        .into_iter()
        .chain(edges)
        .fold(0., |e, end| f64::max(e, (end - value).abs()));
    // The sine and the cosine of zero are whole numbers.
    if x == 0. && error == 0. && value.fract() == 0. {
        let whole = BigInt::from_f64(value).and_then(|n| real((n, 1.into())));
        return Ok(whole.ok_or(Error::WrongKind)?);
    }
    let error = error + last_digit(value);
    Ok(rounded(value, error, (name, origin(number))))
}

/// The square root, exact if it can be. Fails for a number below zero.
pub(super) fn root(number: &Literal) -> Result<Literal, QuantityError> {
    let exact = literal("0.5").and_then(|half| arithmetic("^", number, &half));
    exact.map_or_else(|| function("sqrt", f64::sqrt, number), Ok)
}

/// The angle of the point (x, y), which is not the origin. None if the errors
/// reach the origin or the other side of the negative x axis.
pub(super) fn angle(x: &Literal, y: &Literal) -> Option<Literal> {
    let ((a, e), (b, f)) = (about(x)?, about(y)?);
    let (error, size) = (e.hypot(f), a.hypot(b));
    if size <= 2. * error || a <= e && b.abs() <= f {
        return None;
    }
    let near = b.atan2(a);
    let error = 2. * error / (size - error) + last_digit(near);
    Some(rounded(near, error, ("arg", [origin(x), origin(y)])))
}

/// The number without its ratio.
pub(super) fn plain(number: Literal) -> Literal {
    match number {
        Literal::Ratio(r) => Literal::Real(r.near),
        Literal::Complex(z) => {
            let [re, im] = [&z.re, &z.im].map(|part| plain(part.clone()));
            Literal::Complex(super::EvaluatedComplex { re, im }.into())
        }
        number => number,
    }
}
