//! Standard functions between numbers, truth values and their text. The
//! standard gives no format for numbers and no rounding for conversions. Only
//! what every reading of it shares has an answer here.
use super::super::{complex, integers, operators, ratios};
use super::functions::Standard;
use super::*;

impl Evaluator<'_> {
    pub(super) fn conversion(
        &mut self,
        h: Handle,
        function: Standard<'_>,
        args: Vec<Values>,
    ) -> Answer<Values> {
        let mut operands = Vec::with_capacity(args.len());
        for values in args {
            // The number of a quantity depends on the unit it is read in,
            // unless it is one of dimension one that has no other unit.
            if let [Value::Quantity(quantity)] = values.as_slice() {
                if quantity.plain().is_none() {
                    return Err(Stop::Unsupported);
                }
            }
            operands.push(match self.operand(values)?.ok_or(Stop::NotEvaluable)? {
                Value::Unknown(_) | Value::Object(_) => return Ok(vec![Value::Unknown(h)]),
                Value::Quantity(_) => return Err(Stop::Unsupported),
                Value::Zero => Literal::Integer(0),
                Value::Data(value) => value,
            });
        }
        let Standard { package, name } = function;
        let result = match (name, operands.as_slice()) {
            (
                "Substring",
                [Literal::String(text), Literal::Integer(from), Literal::Integer(to)],
            ) => Literal::String(substring(text, *from, *to).ok_or(Stop::NotEvaluable)?),
            ("rat", [numerator, denominator]) if exact(numerator) && exact(denominator) => {
                let (left, right) = (numerator.clone(), denominator.clone());
                return self.arithmetic(h, "/", Value::Data(left), Value::Data(right));
            }
            ("gcd", [a, b]) if operators::finite(a) && operators::finite(b) => {
                // The divisor of two fractions is none of the integers.
                let whole = |n| integers::whole(n).ok_or(Stop::Unsupported);
                integers::divisor(&whole(a)?, &whole(b)?, &mut self.budget)?
            }
            (_, [value]) => {
                self.budget.spend(if let Literal::String(text) = value {
                    text.len()
                } else {
                    1
                })?;
                let target = name.strip_prefix("To");
                if target.is_some() && target == package.strip_suffix("Functions") {
                    self.read_text(name, value)?
                } else {
                    converted(package, name, value)?
                }
            }
            _ => return Err(Stop::NotEvaluable),
        };
        Ok(vec![if name == "ToDimensionOneValue" {
            Value::Quantity(Magnitude::of_dimension_one(result))
        } else {
            Value::Data(result)
        }])
    }

    // Texts in the notation of a literal, with an optional sign.
    fn read_text(&mut self, name: &str, value: &Literal) -> Answer<Literal> {
        let Literal::String(text) = value else {
            return Err(Stop::NotEvaluable);
        };
        if name == "ToString" {
            return Ok(value.clone());
        }
        if name == "ToBoolean" {
            let value = text.parse().map_err(|_| Stop::NotEvaluable)?;
            return Ok(Literal::Boolean(value));
        }
        let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        let sign = |text| str::strip_prefix(text, ['+', '-']).unwrap_or(text);
        if digits(sign(text)) {
            let number = integers::parse(text, &mut self.budget)?;
            let negative = operators::binary_less(&number, &Literal::Integer(0));
            if name == "ToNatural" && negative {
                return Err(Stop::NotEvaluable);
            }
            return Ok(number);
        }
        let (mantissa, exponent) = match text.split_once(['e', 'E']) {
            Some((mantissa, exponent)) => (mantissa, Some(exponent)),
            None => (text.as_str(), None),
        };
        let (whole, fraction) = match sign(mantissa).split_once('.') {
            Some((whole, fraction)) => (whole, Some(fraction)),
            None => (sign(mantissa), None),
        };
        let written = (digits(whole) || whole.is_empty() && fraction.is_some())
            && fraction.is_none_or(digits)
            && exponent.is_none_or(|e| digits(sign(e)));
        if !written && name == "ToComplex" {
            // The standard has no notation for a complex number.
            return Err(Stop::Unsupported);
        }
        if !written || !matches!(name, "ToRational" | "ToReal" | "ToComplex") {
            return Err(Stop::NotEvaluable);
        }
        let number: f64 = text.parse().map_err(|_| Stop::NotEvaluable)?;
        // The number lies outside the range of binary64.
        let vanished = number == 0. && mantissa.contains(|c| matches!(c, '1'..='9'));
        if vanished || !number.is_finite() {
            return Err(Stop::Unsupported);
        }
        ratios::literal(text).ok_or(Stop::Unsupported)
    }
}

fn exact(value: &Literal) -> bool {
    matches!(value, Literal::Integer(_) | Literal::BigInteger(_))
}

// The value of a function with one operand that is not a text to be read.
fn converted(package: &str, name: &str, value: &Literal) -> Answer<Literal> {
    let natural = || !operators::binary_less(value, &Literal::Integer(0));
    let accepted = match package {
        "BooleanFunctions" => matches!(value, Literal::Boolean(_)),
        "NaturalFunctions" => exact(value) && natural(),
        "IntegerFunctions" => exact(value) && (name != "ToNatural" || natural()),
        "RationalFunctions" | "RealFunctions" | "QuantityCalculations" => operators::finite(value),
        "ComplexFunctions" => complex::is_number(value),
        _ => true,
    };
    if !accepted {
        return Err(Stop::NotEvaluable);
    }
    let whole = || integers::whole(value);
    let result = match (name, value) {
        ("not", Literal::Boolean(value)) => return Ok(Literal::Boolean(!value)),
        ("not", _) => return Err(Stop::NotEvaluable),
        ("ToString", _) => written(value).map(Literal::String),
        ("ToNatural", _) => Some(value.clone()),
        ("ToRational" | "ToReal" | "ToDimensionOneValue", _) => {
            operators::finite(value).then(|| value.clone())
        }
        // Rounding is a matter of floor and round.
        ("ToInteger", _) => whole(),
        ("numer", _) => ratios::exact(value).map(|(top, _)| integers::value(top)),
        ("denom", _) => ratios::exact(value).map(|(_, bottom)| integers::value(bottom)),
        _ => None,
    };
    result.ok_or(Stop::Unsupported)
}

// Implementations differ in the text of a whole real number and in when they
// write an exponent. Any other real is written with the fewest digits.
fn written(value: &Literal) -> Option<String> {
    match &ratios::plain(value.clone()) {
        Literal::Boolean(value) => Some(value.to_string()),
        Literal::Integer(value) => Some(value.to_string()),
        Literal::BigInteger(value) => Some(value.to_string()),
        Literal::String(value) => Some(value.clone()),
        Literal::Real(x) if x.fract() != 0. && (1e-3..1e7).contains(&x.abs()) => {
            Some(x.to_string())
        }
        _ => None,
    }
}

// Characters count from 1 and both bounds are included.
fn substring(text: &str, from: i128, to: i128) -> Option<String> {
    let count = to.checked_sub(from)?.checked_add(1)?;
    let start = usize::try_from(from.checked_sub(1)?).ok()?;
    let count = usize::try_from(count).ok()?;
    let mut rest = text.chars();
    if start > 0 {
        rest.nth(start - 1)?;
    }
    let result: String = rest.by_ref().take(count).collect();
    (result.chars().count() == count).then_some(result)
}
