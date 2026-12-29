use super::Literal::*;
use super::{
    complex, integers, ratios, Answer, Budget, Error, Handle, Literal, QuantityError, Sequence,
    Stop,
};
use std::cmp::Ordering;

fn one(v: Literal) -> Sequence {
    vec![v]
}

// Boolean functions declare operands of exactly one Boolean. Anything else,
// such as the empty result of a division by zero, is not taken for false.
fn truth(values: &[Literal]) -> Option<bool> {
    match values {
        [Boolean(x)] => Some(*x),
        _ => None,
    }
}

// The result of an operator that does not apply to its required operands.
// If all are known and one has no value, there is none. Otherwise the operation
// stands for itself, to show what it was given or what is not known.
pub(super) fn unapplied(invocation: Handle, operands: &[&[Literal]]) -> Sequence {
    let known = |v: &Literal| !matches!(v, Element(_) | Target(_) | Transient(_));
    if operands.iter().any(|o| o.is_empty()) && operands.iter().all(|o| o.iter().all(known)) {
        return Vec::new();
    }
    one(Element(invocation))
}

pub(super) fn unary(op: &str, values: Sequence, budget: &mut Budget) -> Answer<Sequence> {
    match (op, values.as_slice()) {
        ("not", [Boolean(x)]) => Ok(one(Boolean(!x))),
        ("+", [Integer(_) | BigInteger(_) | Real(_) | Ratio(_) | Infinity]) => Ok(values),
        ("-", [n @ (Integer(_) | BigInteger(_))]) => integers::negate(n, budget).map(one),
        ("-", [Real(x)]) => Ok(one(Real(-x))),
        ("-", [n @ Ratio(_)]) => arithmetic(op, &Integer(0), n, budget),
        ("+", [Complex(_)]) => Ok(values),
        ("-", [Complex(z)]) => Ok(one(complex::negated(z, budget).map_err(Stop::Quantity)?)),
        ("-", [Infinity]) => Ok(one(Real(f64::NEG_INFINITY))),
        ("not" | "+" | "-", _) => Ok(Vec::new()),
        _ => Err(Stop::Unsupported),
    }
}

pub(super) fn prefix(
    invocation: Handle,
    op: &str,
    values: Sequence,
    budget: &mut Budget,
) -> Answer<Sequence> {
    let otherwise = unapplied(invocation, &[&values]);
    let result = unary(op, values, budget)?;
    Ok(if result.is_empty() { otherwise } else { result })
}

fn is_number(value: &Literal) -> bool {
    matches!(
        value,
        Integer(_) | BigInteger(_) | Real(_) | Ratio(_) | Infinity
    )
}

pub(super) fn compare(a: &Literal, b: &Literal) -> Option<Ordering> {
    match (a, b) {
        (Integer(x), Integer(y)) => Some(x.cmp(y)),
        (BigInteger(x), BigInteger(y)) => Some(x.cmp(y)),
        (String(x), String(y)) => Some(x.encode_utf16().cmp(y.encode_utf16())),
        _ if a == b => Some(Ordering::Equal),
        _ => match (ratios::exact(a), ratios::exact(b)) {
            (Some((a, b)), Some((c, d))) => Some((a * d).cmp(&(c * b))),
            _ => ratios::order(a, b).or_else(|| {
                let ((x, e), (y, f)) = (ratios::about(a)?, ratios::about(b)?);
                let known = e + f == 0. || (x - y).abs() > e + f;
                known.then(|| x.partial_cmp(&y))?
            }),
        },
    }
}

/// Whether two values are equal. None if a rounded number leaves it open.
pub(super) fn same(a: &Literal, b: &Literal) -> Option<bool> {
    if complex::is_complex(a) || complex::is_complex(b) {
        return complex::same(a, b);
    }
    if is_number(a) && is_number(b) {
        return compare(a, b).map(Ordering::is_eq);
    }
    Some(a == b)
}

pub(super) fn holds_for(op: &str, order: Ordering) -> Option<bool> {
    Some(match op {
        "==" => order.is_eq(),
        "!=" => order.is_ne(),
        "<" => order.is_lt(),
        "<=" => order.is_le(),
        ">" => order.is_gt(),
        ">=" => order.is_ge(),
        _ => return None,
    })
}

pub(super) fn finite(value: &Literal) -> bool {
    match value {
        Integer(_) | BigInteger(_) | Ratio(_) => true,
        Real(x) => x.is_finite(),
        _ => false,
    }
}

pub(super) fn binary_less(a: &Literal, b: &Literal) -> bool {
    compare(a, b) == Some(Ordering::Less)
}

pub(super) fn equal(a: &Literal, b: &Literal) -> bool {
    a == b || same(a, b) == Some(true)
}

pub fn real(v: &Literal) -> Answer<f64> {
    match v {
        Real(x) => Ok(*x),
        Ratio(r) => Ok(r.to_f64()),
        BigInteger(n) => integers::real(n),
        Infinity => Ok(f64::INFINITY),
        // No more than the 53 bits of binary64 between the first and the last one.
        Integer(n) if n.unsigned_abs() >> n.trailing_zeros().min(127) < 1 << 53 => Ok(*n as f64),
        _ => Err(Stop::Unsupported),
    }
}

// Keep the selected value and its original type. In particular a mixed
// comparison must not round a large integer before choosing an operand.
pub(super) fn choose_right(op: &str, a: &Literal, b: &Literal) -> Answer<bool> {
    if !is_number(a) || !is_number(b) {
        return Err(Stop::Unsupported);
    }
    let order = compare(a, b).ok_or(Stop::Quantity(QuantityError::Close))?;
    match op {
        "min" => Ok(order.is_gt()),
        "max" => Ok(order.is_lt()),
        _ => Err(Stop::Unsupported),
    }
}

pub(super) fn arithmetic(
    op: &str,
    left: &Literal,
    right: &Literal,
    budget: &mut Budget,
) -> Answer<Sequence> {
    if matches!(op, "min" | "max") {
        let take_right = choose_right(op, left, right)?;
        return Ok(one(if take_right { right } else { left }.clone()));
    }
    if matches!(left, Integer(_) | BigInteger(_))
        && matches!(right, Integer(_) | BigInteger(_))
        && (matches!(op, "+" | "-" | "*" | "%")
            || matches!(op, "**" | "^") && !matches!(right, Integer(n) if *n < 0))
    {
        return integers::arithmetic(op, left, right, budget);
    }
    let a = real(left)?;
    let b = real(right)?;
    if let Some(number) = ratios::arithmetic(op, left, right) {
        return Ok(one(number));
    }
    let extended = a.is_infinite() || b.is_infinite();
    let value = match op {
        "+" => a + b,
        "-" => a - b,
        "*" => a * b,
        // A divisor that is only near zero has a quotient, but which one is open.
        "/" | "%" if equal(right, &Integer(0)) => return Ok(Vec::new()),
        "/" => a / b,
        "%" if b.is_infinite() && a.is_finite() => return Ok(one(left.clone())),
        "%" => a % b,
        "**" | "^" if equal(left, &Integer(0)) && b < 0.0 => return Ok(Vec::new()),
        "**" | "^" if !extended => a.powf(b),
        _ => return Err(Stop::Unsupported),
    };
    // A root of a negative number, or infinity less infinity, is no Real. A
    // rounded number can stand for one on the other side of zero.
    if value.is_nan() {
        if [left, right]
            .map(|n| compare(n, &Integer(0)))
            .contains(&None)
        {
            return Err(Stop::Quantity(QuantityError::Close));
        }
        return Ok(Vec::new());
    }
    // Finite numbers have a finite result, and no product, quotient or power
    // of numbers other than zero is zero. What binary64 makes of it instead
    // would decide a comparison.
    if !extended {
        let vanished = value == 0.0
            && a != 0.0
            && match op {
                "*" => b != 0.0,
                "/" | "**" | "^" => true,
                _ => false,
            };
        if !value.is_finite() || vanished {
            return Err(Stop::Quantity(QuantityError::Precision));
        }
    }
    // Keep a literal multiplicity distinct from overflow of real arithmetic.
    if value == f64::INFINITY && (matches!(left, Infinity) || matches!(right, Infinity)) {
        return Ok(one(Infinity));
    }
    if extended {
        return Ok(one(Real(value)));
    }
    let number = ratios::inexact(op, left, right, value);
    Ok(one(number.ok_or(Stop::Quantity(QuantityError::Close))?))
}

pub(super) fn binary(
    invocation: Handle,
    op: &str,
    mut a: Sequence,
    b: Sequence,
    budget: &mut Budget,
) -> Answer<Sequence> {
    match op {
        "&" | "|" | "xor" => {
            let value = match (op, truth(&a), truth(&b)) {
                // One operand decides a conjunction or disjunction on its own.
                ("&", Some(false), _) | ("&", _, Some(false)) => Some(false),
                ("|", Some(true), _) | ("|", _, Some(true)) => Some(true),
                ("xor", Some(a), Some(b)) => Some(a != b),
                (_, Some(both), Some(_)) => Some(both),
                _ => None,
            };
            return Ok(match value {
                Some(value) => one(Boolean(value)),
                None => unapplied(invocation, &[&a, &b]),
            });
        }
        "==" | "===" | "!=" | "!==" => {
            let pairs: Vec<_> = a.iter().zip(&b).map(|(x, y)| same(x, y)).collect();
            let yes = a.len() == b.len() && !pairs.contains(&Some(false));
            return Ok(one(if yes && pairs.contains(&None) {
                Element(invocation)
            } else {
                Boolean(yes != op.starts_with('!'))
            }));
        }
        "," => {
            budget.spend(b.len())?;
            a.extend(b);
            return Ok(a);
        }
        "#" => {
            if matches!(b.as_slice(), [BigInteger(_)]) {
                return Ok(Vec::new());
            }
            let [Integer(i)] = b.as_slice() else {
                return Ok(unapplied(invocation, &[&b]));
            };
            if *i < 1 || *i > a.len() as i128 {
                return Ok(Vec::new());
            }
            return Ok(one(a.swap_remove(*i as usize - 1)));
        }
        _ => {}
    }
    let ([x], [y]) = (a.as_slice(), b.as_slice()) else {
        return Ok(unapplied(invocation, &[&a, &b]));
    };
    match (op, x, y) {
        ("..", Integer(first), Integer(last)) => {
            if first > last {
                return Ok(Vec::new());
            }
            let count = first
                .abs_diff(*last)
                .checked_add(1)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or(Error::Limit)?;
            budget.spend(count)?;
            Ok((*first..=*last).map(Integer).collect())
        }
        ("..", Integer(_) | BigInteger(_), Integer(_) | BigInteger(_)) => {
            integers::range(x, y, budget)
        }
        ("+", String(left), String(right)) => {
            budget.spend(left.len() + right.len())?;
            Ok(one(String(format!("{left}{right}"))))
        }
        ("<" | "<=" | ">" | ">=", _, _) => {
            let Some(order) = compare(x, y) else {
                return Ok(one(Element(invocation)));
            };
            Ok(one(Boolean(holds_for(op, order).ok_or(Stop::Unsupported)?)))
        }
        ("min" | "max", _, _) => arithmetic(op, x, y, budget),
        _ if is_number(x) && is_number(y) => arithmetic(op, x, y, budget),
        _ => Ok(one(Element(invocation))),
    }
}
