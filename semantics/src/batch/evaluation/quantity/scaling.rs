//! Apply conversion factors without narrowing integer measurements or
//! overflowing a temporary product that a later scale can restore.
use super::{operators, ratios, Answer, Budget, Literal, Product, Reduced, Stop, UnitPower};
use crate::batch::evaluation::integers;
use num_bigint::BigInt;
use num_traits::Float;

impl Product {
    pub(super) fn scale(&mut self, scale: Literal, mut power: UnitPower) -> Answer<()> {
        let factor = operators::real(&scale)?;
        let known = ratios::exact(&scale).is_some();
        if factor == 0.0 || factor < 0. && !matches!(power, UnitPower::Integer(_)) {
            return Err(Stop::Unsupported);
        }
        if let (UnitPower::Integer(power), true) = (power, factor > 0. && known) {
            // Each power of two, including a subnormal, has just one
            // significant bit. Combine exponents before multiplying.
            let (significand, shift, _) = factor.integer_decode();
            if significand.is_power_of_two() {
                let exponent = i128::from(shift) + i128::from(significand.trailing_zeros());
                self.binary_power = exponent
                    .checked_mul(power)
                    .and_then(|n| self.binary_power.checked_add(n))
                    .ok_or(Stop::Unsupported)?;
                return Ok(());
            }
        }
        // Cancel opposite powers and combine roots before evaluating.
        // Leave like-signed integer powers separate so each can be scaled
        // independently if the combined exponent would be too large.
        for (f, prior) in &mut self.scales {
            if *f != scale || *prior == UnitPower::ZERO {
                continue;
            }
            if matches!(
                (*prior, power),
                (UnitPower::Integer(_), UnitPower::Integer(_))
            ) && prior.negative() == power.negative()
            {
                continue;
            }
            let sum = prior.add(power)?;
            if sum == UnitPower::ZERO || sum.negative() != power.negative() {
                *prior = sum;
                return Ok(());
            }
            *prior = UnitPower::ZERO;
            power = sum;
        }
        if power != UnitPower::ZERO {
            self.scales.push((scale, power));
        }
        Ok(())
    }

    /// The number in reference units as a ratio, if nothing is rounded.
    fn exact(&self, number: &Literal, budget: &mut Budget) -> Option<(BigInt, BigInt)> {
        let (mut top, mut bottom) = ratios::exact(number)?;
        let two = (Literal::Integer(2), UnitPower::Integer(self.binary_power));
        for (factor, power) in self.scales.iter().chain([&two]) {
            let UnitPower::Integer(power) = power else {
                return None;
            };
            let (a, b) = ratios::exact(factor)?;
            let (a, b) = if *power < 0 { (b, a) } else { (a, b) };
            let count = u32::try_from(power.unsigned_abs()).ok()?;
            let size = (a.bits() + b.bits()).saturating_mul(count.into());
            budget.spend(size as usize).ok()?;
            top *= a.pow(count);
            bottom *= b.pow(count);
        }
        Some((top, bottom))
    }

    pub(super) fn finish(mut self, mut number: Literal, budget: &mut Budget) -> Answer<Reduced> {
        self.units.retain(|(_, power)| *power != UnitPower::ZERO);
        self.scales.retain(|(_, power)| *power != UnitPower::ZERO);
        if self.binary_power != 0 || !self.scales.is_empty() {
            // Whole factors keep the type of an integer.
            let whole = matches!(number, Literal::Integer(_) | Literal::BigInteger(_))
                && self.binary_power >= 0
                && !self.scales.iter().any(|(_, power)| power.negative());
            number = match self.exact(&number, budget) {
                Some((top, bottom)) if whole && bottom == 1.into() => integers::value(top),
                exact => match exact.and_then(ratios::real) {
                    Some(number) => number,
                    None => {
                        // Something is rounded. Each step adds its error.
                        let two = (Literal::Integer(2), UnitPower::Integer(self.binary_power));
                        for (factor, power) in self.scales.iter().chain([&two]) {
                            let power = match *power {
                                UnitPower::Integer(n) => Literal::Integer(n),
                                UnitPower::Real(n) => Literal::Real(n),
                            };
                            let factor = step("^", factor, &power, budget)?;
                            number = step("*", &number, &factor, budget)?;
                        }
                        number
                    }
                },
            };
        }
        Ok(Reduced {
            number,
            units: self.units,
        })
    }
}

fn step(op: &str, a: &Literal, b: &Literal, budget: &mut Budget) -> Answer<Literal> {
    let result = operators::arithmetic(op, a, b, budget)?;
    result.into_iter().next().ok_or(Stop::Unsupported)
}
