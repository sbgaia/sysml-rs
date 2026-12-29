//! Use inline integers whenever a result fits. Charge the upper bound on
//! wide results before allocating, including intermediate powers.
use super::{Answer, Budget, Error, Literal, Sequence, Stop};
use num_bigint::BigInt;
use num_traits::{FromPrimitive, ToPrimitive};
use std::borrow::Cow;
use std::cmp::Ordering;

pub(super) fn value(n: BigInt) -> Literal {
    match n.to_i128() {
        Some(n) => Literal::Integer(n),
        None => Literal::BigInteger(n.into()),
    }
}

pub(super) fn parse(text: &str, budget: &mut Budget) -> Answer<Literal> {
    if let Ok(n) = text.parse() {
        return Ok(Literal::Integer(n));
    }
    budget.spend(text.len().saturating_mul(4))?;
    text.parse().map(value).map_err(|_| Stop::Unsupported)
}

pub(super) fn compare_real(n: &BigInt, f: f64) -> Option<Ordering> {
    if f.is_infinite() {
        return 0.0_f64.partial_cmp(&f);
    }
    let order = n.cmp(&BigInt::from_f64(f)?);
    if order.is_eq() {
        0.0_f64.partial_cmp(&f.fract())
    } else {
        Some(order)
    }
}

pub(super) fn real(n: &BigInt) -> Answer<f64> {
    let v = n.to_f64().ok_or(Stop::Unsupported)?;
    if compare_real(n, v) != Some(Ordering::Equal) {
        return Err(Stop::Unsupported);
    }
    Ok(v)
}

fn wide(v: &Literal) -> Answer<Cow<'_, BigInt>> {
    match v {
        Literal::Integer(n) => Ok(Cow::Owned((*n).into())),
        Literal::BigInteger(n) => Ok(Cow::Borrowed(n)),
        _ => Err(Stop::Unsupported),
    }
}

pub(super) fn negate(v: &Literal, budget: &mut Budget) -> Answer<Literal> {
    if let Literal::Integer(n) = v {
        if let Some(result) = n.checked_neg() {
            return Ok(Literal::Integer(result));
        }
    }
    let n = wide(v)?;
    budget.spend(n.bits() as usize)?;
    Ok(value(-n.as_ref()))
}

/// The integer that a finite number is equal to.
pub(super) fn whole(n: &Literal) -> Option<Literal> {
    match n {
        Literal::Integer(_) | Literal::BigInteger(_) => Some(n.clone()),
        Literal::Real(x) if x.fract() == 0. => BigInt::from_f64(*x).map(value),
        Literal::Ratio(_) => {
            let (top, bottom) = super::ratios::exact(n)?;
            (bottom == 1.into()).then(|| value(top))
        }
        _ => None,
    }
}

/// The greatest common divisor, which is never negative.
pub(super) fn divisor(a: &Literal, b: &Literal, budget: &mut Budget) -> Answer<Literal> {
    let (mut a, mut b) = (wide(a)?.into_owned(), wide(b)?.into_owned());
    while b.bits() != 0 {
        budget.spend(b.bits() as usize)?;
        let rest = a % &b;
        a = std::mem::replace(&mut b, rest);
    }
    Ok(value(a.magnitude().clone().into()))
}

pub(super) fn exact_quotient(
    a: &Literal,
    b: &Literal,
    budget: &mut Budget,
) -> Answer<Option<Literal>> {
    use Literal::{Integer, Ratio, Real};
    if matches!(a, Real(_) | Ratio(_)) || matches!(b, Real(_) | Ratio(_) | Integer(0)) {
        return Ok(None);
    }
    if let (Integer(a), Integer(b)) = (a, b) {
        if let Some(q) = a.checked_div(*b) {
            return Ok((q * b == *a).then_some(Integer(q)));
        }
    }
    let (a, b) = (wide(a)?, wide(b)?);
    if b.bits() == 0 {
        return Ok(None);
    }
    budget.spend((a.bits() + b.bits()) as usize)?;
    Ok(integral(&a, &b))
}

fn integral(a: &BigInt, b: &BigInt) -> Option<Literal> {
    let q = a / b;
    (&q * b == *a).then(|| value(q))
}

pub(super) fn arithmetic(
    op: &str,
    left: &Literal,
    right: &Literal,
    budget: &mut Budget,
) -> Answer<Sequence> {
    if op == "%" && matches!(right, Literal::Integer(0)) {
        return Ok(Vec::new());
    }
    if let (Literal::Integer(a), Literal::Integer(b)) = (left, right) {
        let small = match op {
            "+" => a.checked_add(*b),
            "-" => a.checked_sub(*b),
            "*" => a.checked_mul(*b),
            "%" if *b == -1 => Some(0),
            "%" => a.checked_rem(*b),
            "^" | "**" => a.checked_pow(u32::try_from(*b).map_err(|_| Error::Limit)?),
            _ => return Err(Stop::Unsupported),
        };
        if let Some(n) = small {
            return Ok(vec![Literal::Integer(n)]);
        }
    }
    let left = wide(left)?;
    let right = wide(right)?;
    let (a, b) = (left.as_ref(), right.as_ref());
    let bits = a.bits() as usize;
    let other = b.bits() as usize;
    budget.spend(bits + other)?;
    let result = match op {
        "+" => a + b,
        "-" => a - b,
        "*" => a * b,
        "%" => a % b,
        "^" | "**" => {
            let exponent = b.to_u32().ok_or(Error::Limit)?;
            budget.spend(bits.saturating_mul(exponent as usize))?;
            a.pow(exponent)
        }
        _ => return Err(Stop::Unsupported),
    };
    Ok(vec![value(result)])
}

pub(super) fn range(left: &Literal, right: &Literal, budget: &mut Budget) -> Answer<Sequence> {
    let a = wide(left)?;
    let b = wide(right)?;
    if a > b {
        return Ok(Vec::new());
    }
    let bits = a.bits().max(b.bits()) as usize;
    budget.spend(bits)?;
    let count = (b.as_ref() - a.as_ref() + 1u32)
        .to_usize()
        .ok_or(Error::Limit)?;
    budget.spend(count.saturating_mul(bits))?;
    Ok((0..count).map(|i| value(a.as_ref() + i)).collect())
}
