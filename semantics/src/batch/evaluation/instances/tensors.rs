//! Tensors of any order. Their numbers are in row-major order and belong to
//! a measurement reference with the same dimensions. The standard does not
//! say in which reference a contraction, a product of tensors or a
//! transformed tensor is measured, nor what a unit tensor is.
use super::super::operators;
use super::arrays::{Space, Vector};
use super::*;

impl Evaluator<'_> {
    pub(super) fn tensor_function(
        &mut self,
        h: Handle,
        name: &str,
        args: Vec<Values>,
    ) -> Answer<Values> {
        let (op, scalar) = match name {
            "+" | "-" => (name, None),
            "scalarTensorMult" | "scalarQuantityTensorMult" => ("*", Some(0)),
            "TensorScalarMult" | "TensorScalarQuantityMult" => ("*", Some(1)),
            "isZeroTensorQuantity" => ("==", None),
            _ => return Err(Stop::Unsupported),
        };
        if args.len() != if op == "==" { 1 } else { 2 } {
            return Err(Stop::NotEvaluable);
        }
        for (index, value) in args.iter().enumerate() {
            let [value] = value.as_slice() else {
                return Err(Stop::NotEvaluable);
            };
            match (self.as_vector(value)?.map(|v| v.space), value) {
                (Some(Space::Frame(_) | Space::Tensor(_)), _) if scalar != Some(index) => (),
                (None, Value::Data(_) | Value::Quantity(_)) if scalar == Some(index) => (),
                (None, Value::Unknown(_) | Value::Object(_)) => return Ok(vec![Value::Unknown(h)]),
                // A scalar quantity is a tensor of order zero.
                (None, Value::Quantity(_)) => return Err(Stop::Unsupported),
                _ => return Err(Stop::NotEvaluable),
            }
        }
        if op != "==" {
            return self.apply_operator(h, op, args);
        }
        let Some(tensor) = self.as_vector(&args[0][0])? else {
            return Ok(vec![Value::Unknown(h)]);
        };
        let (Space::Frame(reference) | Space::Tensor(reference)) = tensor.space else {
            return Err(Stop::NotEvaluable);
        };
        let zero = |v: &Value| matches!(v, Value::Data(number) if operators::equal(number, &Literal::Integer(0)));
        let zero = tensor.numbers.iter().all(zero);
        // An angle that is not zero can belong to a zero vector.
        Ok(vec![if zero || self.is_linear(reference)? {
            Value::Data(Literal::Boolean(zero))
        } else {
            Value::Unknown(h)
        }])
    }

    /// The dimensions and the numbers of a tensor.
    pub(super) fn tensor_shape(&mut self, tensor: Vector) -> Answer<Option<[Values; 2]>> {
        let Space::Tensor(reference) = tensor.space else {
            return Ok(None);
        };
        Ok(Some([self.dimensions(reference)?, tensor.numbers]))
    }

    pub(super) fn dimensions(&mut self, reference: Instance) -> Answer<Values> {
        let (origin, _) = self.frame_origin(reference)?;
        self.library_member(origin, &["Collections", "Array", "dimensions"])
    }
}
