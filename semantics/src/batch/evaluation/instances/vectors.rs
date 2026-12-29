//! Vector functions by name. The library defines most of them for Cartesian
//! vectors and only declares the general ones, also those of quantities.
use super::super::{complex::is_complex, operators};
use super::arrays::{Space, Vector, CARTESIAN, NUMERICAL};
use super::frames::{TENSOR, VECTOR};
use super::functions::Standard;
use super::*;

enum Rule {
    /// The operator with the position of the operand that is a number.
    Operator(&'static str, Option<usize>),
    /// The function of the library for Cartesian vectors.
    Cartesian(&'static str),
    Outer,
}

fn rule(name: &str) -> Option<Rule> {
    use Rule::{Cartesian, Operator, Outer};
    Some(match name {
        "+" => Operator("+", None),
        // Its body in the library constructs a vector from a vector.
        "-" | "cartesian-" => Operator("-", None),
        "scalarVectorMult" | "scalarQuantityVectorMult" => Operator("*", Some(0)),
        "vectorScalarMult" | "vectorScalarQuantityMult" => Operator("*", Some(1)),
        "vectorScalarDiv" | "vectorScalarQuantityDiv" => Operator("/", Some(1)),
        "isZeroVector" | "isZeroVectorQuantity" => Cartesian("isCartesianZeroVector"),
        "inner" | "isUnitVectorQuantity" => Cartesian("cartesianInner"),
        // Its body leaves no value where the cosine is rounded beyond one.
        "angle" | "cartesianAngle" => Cartesian("cartesianInner"),
        "norm" => Cartesian("cartesianNorm"),
        "outer" => Outer,
        _ => return None,
    })
}

/// Whether the function has no definition in the library that applies.
pub(super) fn is_declared_only(package: &str, name: &str) -> bool {
    match package {
        "VectorFunctions" => {
            // These two are defined by scalarVectorMult.
            !matches!(name, "vectorScalarMult" | "vectorScalarDiv")
                && (rule(name).is_some() || NUMERICAL.iter().any(|(_, f)| *f == name))
        }
        _ => package == "VectorCalculations",
    }
}

impl Evaluator<'_> {
    pub(super) fn vector_function(
        &mut self,
        h: Handle,
        function: Standard<'_>,
        mut args: Vec<Values>,
    ) -> Answer<Values> {
        let Standard { package, name } = function;
        if let Some(ty) = NUMERICAL.iter().position(|(_, f)| *f == name) {
            if args.len() > 1 {
                return Err(Stop::NotEvaluable);
            }
            return self.vector_from(h, ty, args.pop().unwrap_or_default());
        }
        if name == "transform" {
            return self.transform(h, &args);
        }
        let rule = rule(name).ok_or(Stop::Unsupported)?;
        let unary = package == "VectorFunctions" && matches!(rule, Rule::Operator("+" | "-", _));
        if unary && args.get(1).is_some_and(Vec::is_empty) {
            args.pop();
        }
        let scalar = match rule {
            Rule::Operator(_, scalar) => scalar,
            Rule::Cartesian(_) | Rule::Outer => None,
        };
        let mut vectors = Vec::new();
        for (index, value) in args.iter().enumerate() {
            let [value] = value.as_slice() else {
                return Err(Stop::NotEvaluable);
            };
            match (self.as_vector(value)?, value) {
                (Some(vector), _) if matches!(vector.space, Space::Tensor(_)) => {
                    return Err(Stop::NotEvaluable)
                }
                (Some(vector), _) if scalar != Some(index) => vectors.push(vector),
                (None, Value::Data(_) | Value::Quantity(_)) if scalar == Some(index) => (),
                (None, Value::Unknown(_) | Value::Object(_)) => return Ok(vec![Value::Unknown(h)]),
                _ => return Err(Stop::NotEvaluable),
            }
        }
        match rule {
            Rule::Operator(op, _) if args.len() == 2 || unary && args.len() == 1 => {
                self.apply_operator(h, op, args)
            }
            Rule::Operator(..) => Err(Stop::NotEvaluable),
            Rule::Outer => self.outer(h, vectors, &args),
            Rule::Cartesian(body) => self.by_components(h, name, body, vectors),
        }
    }

    fn by_components(
        &mut self,
        h: Handle,
        name: &str,
        body: &str,
        vectors: Vec<Vector>,
    ) -> Answer<Values> {
        let mut linear = true;
        let mut args = Vec::with_capacity(vectors.len());
        let first = vectors.first().map(|vector| vector.space);
        for vector in vectors {
            let known = match (first, vector.space) {
                (Some(Space::Frame(first)), Space::Frame(frame)) => {
                    linear = self.is_linear(frame)?;
                    self.same_frame(first, frame)?
                        && (name.starts_with("isZero") || self.is_uniform(frame)?)
                }
                (Some(Space::Numbers(_)), Space::Numbers(_)) => true,
                _ => false,
            };
            if !known {
                return Ok(vec![Value::Unknown(h)]);
            }
            let numbers = vector.numbers;
            // The library defines products and lengths of real vectors only.
            let complex = |v: &Value| matches!(v, Value::Data(number) if is_complex(number));
            if numbers.iter().any(complex) {
                return Err(Stop::Unsupported);
            }
            let space = Space::Numbers(CARTESIAN);
            let bound = None;
            args.push(self.vector_of(Vector {
                numbers,
                space,
                bound,
            })?);
        }
        match (name, args.as_slice()) {
            ("isUnitVectorQuantity", [v]) => {
                let square = self.component_function(h, body, vec![v.clone(), v.clone()])?;
                let one = vec![Value::Data(Literal::Integer(1))];
                self.apply_operator(h, "==", vec![square, one])
            }
            ("angle" | "cartesianAngle", [v, w]) => {
                let product = self.component_function(h, body, args.clone())?;
                // One root of both squares gives equal vectors a cosine of
                // exactly one. The product of two rounded roots does not.
                let v = self.component_function(h, body, vec![v.clone(), v.clone()])?;
                let w = self.component_function(h, body, vec![w.clone(), w.clone()])?;
                let squares = self.apply_operator(h, "*", vec![v, w])?;
                let (package, name) = ("RealFunctions", "sqrt");
                let lengths = self.library_call(h, Standard { package, name }, vec![squares])?;
                let cosine = self.apply_operator(h, "/", vec![product, lengths])?;
                let (package, name) = ("TrigFunctions", "arccos");
                self.library_call(h, Standard { package, name }, vec![cosine])
            }
            ("isUnitVectorQuantity" | "angle" | "cartesianAngle", _) => Err(Stop::NotEvaluable),
            _ => {
                let values = self.component_function(h, body, args)?;
                Ok(match values.as_slice() {
                    // An angle that is not zero can belong to a zero vector.
                    [Value::Data(Literal::Boolean(false))] if !linear => vec![Value::Unknown(h)],
                    _ => values,
                })
            }
        }
    }

    // A function that the library defines on the components.
    fn component_function(&mut self, h: Handle, name: &str, args: Vec<Values>) -> Answer<Values> {
        let function = ["VectorFunctions", name];
        let function = self.batch.standard_target(&function)?;
        let function = function.ok_or(Stop::Unsupported)?;
        let inputs = self.interface(function)?.inputs.clone();
        if inputs.len() != args.len() {
            return Err(Stop::NotEvaluable);
        }
        let performance = self.object(function, PACKAGE, Vec::new())?;
        self.apply(
            h,
            performance,
            &inputs,
            args.into_iter().map(Some).collect(),
            &[],
        )
    }

    fn vector_from(&mut self, h: Handle, ty: usize, numbers: Values) -> Answer<Values> {
        for value in &numbers {
            match value {
                Value::Data(number) if operators::finite(number) => (),
                Value::Data(number) if ty > CARTESIAN && is_complex(number) => (),
                Value::Quantity(_) if ty > CARTESIAN => (),
                Value::Unknown(_) | Value::Object(_) => return Ok(vec![Value::Unknown(h)]),
                _ => return Err(Stop::NotEvaluable),
            }
        }
        // A dimension is a positive number.
        if numbers.is_empty() || ty < CARTESIAN && numbers.len() != 3 {
            return Err(Stop::NotEvaluable);
        }
        let space = Space::Numbers(ty);
        self.vector_of(Vector {
            numbers,
            space,
            bound: None,
        })
    }

    // Whether the frame has one unit along orthogonal axes, so that the
    // numbers alone give lengths and angles.
    pub(super) fn is_uniform(&mut self, frame: Instance) -> Answer<bool> {
        let (frame, _) = self.frame_origin(frame)?;
        let orthogonal = self.reference_member(frame, VECTOR, "isOrthogonal")?;
        let units = self.reference_member(frame, TENSOR, "mRefs")?;
        if !matches!(orthogonal.as_slice(), [Value::Data(Literal::Boolean(true))]) {
            return Ok(false);
        }
        let Some(first) = units.first() else {
            return Ok(false);
        };
        for unit in &units {
            if !self.same_unit(first, unit)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
