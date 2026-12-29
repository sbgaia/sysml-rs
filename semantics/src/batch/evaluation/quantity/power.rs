//! Unit and dimension exponents are real. Keep integer exponents exact.
//! Reject inexact operations so two dimensions cannot become interchangeable
//! because of rounding.
use super::{operators, Answer, Literal, Stop};
use num_traits::Float;

/// The power of a reference unit. Integral results retain every bit.
/// A real result from the engine is finite and has a fractional part.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UnitPower {
    Integer(i128),
    Real(f64),
}

impl UnitPower {
    pub(super) const ZERO: Self = Self::Integer(0);

    pub(in crate::batch::evaluation) fn read(value: &Literal) -> Answer<Self> {
        match value {
            Literal::Integer(n) => Ok(Self::Integer(*n)),
            _ => Self::from_real(operators::real(value)?),
        }
    }

    fn from_real(n: f64) -> Answer<Self> {
        if !(i128::MIN as f64..-(i128::MIN as f64)).contains(&n) {
            return Err(Stop::Unsupported);
        }
        Ok(if n.fract() == 0. {
            Self::Integer(n as i128)
        } else {
            Self::Real(n)
        })
    }

    pub(super) fn real(self) -> Answer<f64> {
        match self {
            Self::Integer(n) => operators::real(&Literal::Integer(n)),
            Self::Real(n) => Ok(n),
        }
    }

    pub(super) fn negative(self) -> bool {
        match self {
            Self::Integer(n) => n < 0,
            Self::Real(n) => n < 0.,
        }
    }

    pub(super) fn negate(self) -> Answer<Self> {
        match self {
            Self::Integer(n) => n.checked_neg().map(Self::Integer).ok_or(Stop::Unsupported),
            Self::Real(n) => Ok(Self::Real(-n)),
        }
    }

    pub(super) fn add(self, rhs: Self) -> Answer<Self> {
        if let (Self::Integer(a), Self::Integer(b)) = (self, rhs) {
            return a.checked_add(b).map(Self::Integer).ok_or(Stop::Unsupported);
        }
        let (mut a, mut b) = (self.real()?, rhs.real()?);
        // FastTwoSum. The larger operand must be first for the residual
        // to expose all lost bits, including at the subnormal boundary.
        if a.abs() < b.abs() {
            std::mem::swap(&mut a, &mut b);
        }
        let sum = a + b;
        if sum - a != b {
            return Err(Stop::Unsupported);
        }
        Self::from_real(sum)
    }

    pub(super) fn multiply(self, rhs: Self) -> Answer<Self> {
        if let (Self::Integer(a), Self::Integer(b)) = (self, rhs) {
            return a.checked_mul(b).map(Self::Integer).ok_or(Stop::Unsupported);
        }
        if self == Self::ZERO || rhs == Self::ZERO {
            return Ok(Self::ZERO);
        }
        let (a, b) = (self.real()?, rhs.real()?);
        let product = a * b;
        if product == 0. || !product.is_finite() {
            return Err(Stop::Unsupported);
        }
        // Each significand uses at most 53 bits. Compare the exact product
        // after removing factors of two, even if a residual would underflow.
        let (x, i) = significant(a);
        let (y, j) = significant(b);
        if significant(product) != (x * y, i + j) {
            return Err(Stop::Unsupported);
        }
        Self::from_real(product)
    }
}

fn significant(value: f64) -> (u128, i32) {
    let (bits, shift, _) = value.integer_decode();
    let zeros = bits.trailing_zeros();
    (u128::from(bits >> zeros), i32::from(shift) + zeros as i32)
}
