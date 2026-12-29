//! Functions of complex numbers that the library declares without a body.
use super::super::complex::{argument, arithmetic, cartesian, is_complex, is_number, polar};
use super::super::{operators, ratios};
use super::functions::Standard;
use super::*;

/// Whether the library declares the function without a definition.
pub(super) fn is_declared_only(name: &str) -> bool {
    !matches!(name, "isZero" | "isUnit" | "sum" | "product")
}

impl Evaluator<'_> {
    pub(super) fn complex_function(
        &mut self,
        h: Handle,
        function: Standard<'_>,
        mut args: Vec<Values>,
    ) -> Answer<Values> {
        let name = function.name;
        if name == "==" {
            return self.apply_operator(h, name, args);
        }
        // The second operand of + and - can be a null sequence.
        if matches!(name, "+" | "-") && args.get(1).is_some_and(Vec::is_empty) {
            args.pop();
        }
        if matches!(name, "ToString" | "ToComplex") {
            return self.conversion(h, function, args);
        }
        let mut operands = Vec::with_capacity(args.len());
        for values in args {
            operands.push(match self.operand(values)?.ok_or(Stop::NotEvaluable)? {
                Value::Unknown(_) | Value::Object(_) => return Ok(vec![Value::Unknown(h)]),
                Value::Zero => Literal::Integer(0),
                Value::Data(number) if is_number(&number) => number,
                _ => return Err(Stop::NotEvaluable),
            });
        }
        let budget = &mut self.budget;
        let result = match (name, operands.as_slice()) {
            ("rect", [re, im]) => Ok(cartesian(re.clone(), im.clone())),
            ("polar", [size, angle]) => polar(size, angle, budget),
            ("re", [Literal::Complex(z)]) => Ok(z.re.clone()),
            ("re", [x]) => Ok(x.clone()),
            ("im", [Literal::Complex(z)]) => Ok(z.im.clone()),
            ("im", [_]) => Ok(Literal::Real(0.)),
            ("abs", [number]) => {
                return self.unary_function(function, Value::Data(number.clone()));
            }
            ("arg", [number]) => argument(number),
            // Only this power leads from real numbers to complex ones.
            ("^" | "**", [x, y]) if operators::binary_less(x, &Literal::Integer(0)) => {
                arithmetic(name, x, y, budget)
            }
            ("+" | "-" | "*" | "/" | "^" | "**", [x, y]) => {
                let (x, y) = (Value::Data(x.clone()), Value::Data(y.clone()));
                return self.arithmetic(h, name, x, y);
            }
            ("+" | "-", [x]) => {
                let values = operators::unary(name, vec![x.clone()], budget)?;
                return Ok(values.into_iter().map(Value::Data).collect());
            }
            _ => return Err(Stop::NotEvaluable),
        };
        Ok(vec![Value::Data(result.map_err(Self::quantity_stop)?)])
    }

    /// A function of real numbers has no value for a complex one.
    pub(super) fn check_complex(&self, inputs: &[Handle], values: &[Option<Values>]) -> Answer<()> {
        let b = self.batch;
        for (&input, values) in inputs.iter().zip(values) {
            for value in values.iter().flatten() {
                let Value::Data(number) = value else { continue };
                if !is_complex(number) {
                    continue;
                }
                for ty in b.complete_types(input)? {
                    if !b.tested(number, ty, false)?.ok_or(Stop::Unsupported)? {
                        return Err(Stop::NotEvaluable);
                    }
                }
            }
        }
        Ok(())
    }

    /// The number as a public value, which a caller reads as binary64 parts.
    pub(super) fn published_number(number: Literal) -> Answer<Literal> {
        match &number {
            Literal::Complex(z) if z.to_f64().is_none() => Err(Stop::Unsupported),
            _ => Ok(ratios::plain(number)),
        }
    }
}
