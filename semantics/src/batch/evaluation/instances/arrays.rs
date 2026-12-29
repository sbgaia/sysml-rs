//! Vectors with a measurement reference, and collections with more than one
//! dimension. A vector is an instance with the numbers and the reference as
//! they are written, so that the features of its type apply to it.
use super::super::complex::is_number;
use super::frames::TENSOR;
use super::*;

/// The library features that hold the parts of a vector.
#[derive(Clone, Copy)]
pub(super) struct VectorRoles {
    pub(super) num: Handle,
    pub(super) reference: Handle,
    bound: Handle,
}

/// The space that the numbers of a vector belong to.
#[derive(Clone, Copy)]
pub(super) enum Space {
    Frame(Instance),
    /// A measurement reference of a tensor, also of a derived one.
    Tensor(Instance),
    /// Numbers alone, of the type with this position in NUMERICAL.
    Numbers(usize),
}

pub(super) struct Vector {
    pub(super) numbers: Values,
    pub(super) space: Space,
    /// Whether the vector is a position, if it says so.
    pub(super) bound: Option<bool>,
}

/// The types of vectors without a measurement reference, the most specific
/// one first, and the functions that construct them.
pub(super) const NUMERICAL: [(&str, &str); 3] = [
    ("CartesianThreeVectorValue", "CartesianThreeVectorOf"),
    ("CartesianVectorValue", "CartesianVectorOf"),
    ("NumericalVectorValue", "VectorOf"),
];
pub(super) const CARTESIAN: usize = 1;

impl Evaluator<'_> {
    pub(super) fn vector_roles(&self) -> Answer<Option<VectorRoles>> {
        let part = |name| {
            self.batch
                .standard_target(&["Quantities", "TensorQuantityValue", name])
        };
        let (Some(num), Some(reference), Some(bound)) =
            (part("num")?, part("mRef")?, part("isBound")?)
        else {
            return Ok(None);
        };
        Ok(Some(VectorRoles {
            num,
            reference,
            bound,
        }))
    }

    // Several numbers with one coordinate frame.
    pub(super) fn vector(
        &mut self,
        h: Handle,
        numbers: Values,
        unit: Handle,
        context: Instance,
    ) -> Answer<Values> {
        let b = self.batch;
        let mut known = true;
        for value in &numbers {
            match value {
                Value::Data(number) if is_number(number) => (),
                Value::Unknown(_) | Value::Object(_) => known = false,
                _ => return Err(Stop::NotEvaluable),
            }
        }
        let Some(Value::Object(reference)) = one(self.eval(unit, context)?) else {
            return Ok(vec![Value::Unknown(h)]);
        };
        let frame = self.objects[reference].feature.ok_or(Stop::Unsupported)?;
        let kind = |name| b.standard_target(&["MeasurementReferences", name]);
        let (Some(tensors), Some(vectors), Some(scalars)) = (
            kind("TensorMeasurementReference")?,
            kind("VectorMeasurementReference")?,
            kind("ScalarMeasurementReference")?,
        ) else {
            return Err(Stop::Unsupported);
        };
        if !b.specializes(frame, tensors)? || b.specializes(frame, scalars)? {
            return Err(Stop::Unsupported);
        }
        let space = if b.specializes(frame, vectors)? {
            Space::Frame(reference)
        } else {
            Space::Tensor(reference)
        };
        let dimensions = self.dimensions(reference)?;
        let mut size = (!dimensions.is_empty()).then_some(1_i128);
        for dimension in dimensions {
            size = match (size, dimension) {
                (Some(size), Value::Data(Literal::Integer(n))) => size.checked_mul(n),
                _ => None,
            };
        }
        match (size, space) {
            (Some(size), _) if usize::try_from(size) != Ok(numbers.len()) => {
                return Err(Stop::NotEvaluable);
            }
            // Without its dimensions the numbers of a tensor have no place.
            (None, Space::Tensor(_)) => known = false,
            _ => (),
        }
        if !known {
            return Ok(vec![Value::Unknown(h)]);
        }
        self.vector_of(Vector {
            numbers,
            space,
            bound: None,
        })
    }

    pub(super) fn vector_of(&mut self, vector: Vector) -> Answer<Values> {
        let constructor = match vector.space {
            Space::Frame(_) => ["VectorCalculations", "["],
            Space::Tensor(_) => ["TensorCalculations", "["],
            Space::Numbers(ty) => ["VectorFunctions", NUMERICAL[ty].1],
        };
        let function = self.batch.standard_target(&constructor)?;
        let result = match function {
            Some(function) => self.interface(function)?.output,
            None => None,
        };
        let result = result.ok_or(Stop::Unsupported)?;
        let object = self.vector_object(result, PACKAGE, vector)?;
        Ok(vec![Value::Object(object.ok_or(Stop::Unsupported)?)])
    }

    // None if the feature is not declared as a vector.
    fn vector_object(
        &mut self,
        feature: Handle,
        owner: Instance,
        vector: Vector,
    ) -> Answer<Option<Instance>> {
        let (roles, given) = match vector.space {
            Space::Frame(reference) | Space::Tensor(reference) => {
                let roles = self.vector_roles()?;
                let roles = roles.map(|roles| [roles.num, roles.reference]);
                (roles, Value::Object(reference))
            }
            Space::Numbers(_) => {
                let size = Literal::Integer(vector.numbers.len() as i128);
                (self.array_roles()?, Value::Data(size))
            }
        };
        let Some([numbers, given_role]) = roles else {
            return Ok(None);
        };
        let numbers = self.member_role(feature, numbers)?;
        let role = self.member_role(feature, given_role)?;
        let (Some(numbers), Some(role)) = (numbers, role) else {
            return Ok(None);
        };
        let mut fields = vec![(numbers, vector.numbers), (role, vec![given])];
        let mut declared = None;
        if let (Some(bound), Some(roles)) = (vector.bound, self.vector_roles()?) {
            if let Some(role) = self.member_role(feature, roles.bound)? {
                if self.batch.other_fixed_value(role, None)? {
                    declared = Some((role, bound));
                } else {
                    fields.push((role, vec![Value::Data(Literal::Boolean(bound))]));
                }
            }
        }
        let object = self.object(feature, owner, fields)?;
        self.objects[object].constructed = true;
        // A difference is no value of a feature for positions.
        if let Some((role, bound)) = declared {
            let stated = self.member(object, role)?;
            if !matches!(stated.as_slice(), [Value::Data(Literal::Boolean(b))] if *b == bound) {
                return Err(Stop::NotEvaluable);
            }
        }
        Ok(Some(object))
    }

    // A feature can declare more about its vector, such as names for the
    // components.
    pub(super) fn declared_vector(
        &mut self,
        holder: Instance,
        field: Handle,
        values: Values,
    ) -> Answer<Values> {
        let [value] = values.as_slice() else {
            return Ok(values);
        };
        let Some(vector) = self.measured_vector(value)? else {
            return Ok(values);
        };
        Ok(match self.vector_object(field, holder, vector)? {
            Some(object) => vec![Value::Object(object)],
            None => values,
        })
    }

    fn array_roles(&self) -> Answer<Option<[Handle; 2]>> {
        let role = |path: &[&str]| self.batch.standard_target(path);
        let elements = role(&["Collections", "Collection", "elements"])?;
        Ok(elements
            .zip(role(&["Collections", "Array", "dimensions"])?)
            .map(|(elements, dimensions)| [elements, dimensions]))
    }

    pub(super) fn is_vector(&mut self, values: &[Value]) -> Answer<bool> {
        Ok(match values {
            [value] => self.as_vector(value)?.is_some(),
            _ => false,
        })
    }

    // None if the value is no vector or not all of its numbers are known.
    pub(super) fn as_vector(&mut self, value: &Value) -> Answer<Option<Vector>> {
        if let Some(vector) = self.measured_vector(value)? {
            return Ok(Some(vector));
        }
        let Value::Object(object) = value else {
            return Ok(None);
        };
        let feature = self.objects[*object].feature.ok_or(Stop::Unsupported)?;
        let mut space = None;
        for (index, (name, _)) in NUMERICAL.iter().enumerate().rev() {
            if !self.is_typed(feature, &["VectorValues", name])? {
                break;
            }
            space = Some(Space::Numbers(index));
        }
        let (Some(space), Some([elements, dimensions])) = (space, self.array_roles()?) else {
            return Ok(None);
        };
        // A quantity has a frame, even where none is known.
        if let Some(roles) = self.vector_roles()? {
            if self.member_role(feature, roles.num)?.is_some() {
                return Ok(None);
            }
        }
        let numbers = self.follow(vec![value.clone()], elements)?;
        let known = |v: &Value| match v {
            Value::Data(number) => is_number(number),
            Value::Quantity(_) => true,
            _ => false,
        };
        let size = match one(self.follow(vec![value.clone()], dimensions)?) {
            Some(Value::Data(Literal::Integer(size))) => usize::try_from(size).ok(),
            _ => None,
        };
        Ok(
            (numbers.iter().all(known) && size == Some(numbers.len())).then_some(Vector {
                numbers,
                space,
                bound: None,
            }),
        )
    }

    /// Whether the values of a feature have a type of the library, also an
    /// inherited one or the one that a constructor gives its result.
    pub(super) fn is_typed(&self, feature: Handle, ty: &[&str]) -> Answer<bool> {
        self.batch.classified_as(&Literal::Element(feature), ty)
    }

    fn measured_vector(&self, value: &Value) -> Answer<Option<Vector>> {
        let Value::Object(object) = value else {
            return Ok(None);
        };
        let object = &self.objects[*object];
        if !object.constructed || !matches!(object.fields.len(), 2 | 3) {
            return Ok(None);
        }
        let Some(roles) = self.vector_roles()? else {
            return Ok(None);
        };
        let [(num, numbers), (role, reference), stated @ ..] = object.fields.as_slice() else {
            return Ok(None);
        };
        let b = self.batch;
        let bound = match stated {
            [(role, values)] if b.redefines_role(*role, roles.bound)? => match values.as_slice() {
                [Value::Data(Literal::Boolean(bound))] => Some(*bound),
                _ => return Ok(None),
            },
            [] => None,
            _ => return Ok(None),
        };
        if !b.redefines_role(*num, roles.num)? || !b.redefines_role(*role, roles.reference)? {
            return Ok(None);
        }
        let [Value::Object(reference)] = reference.as_slice() else {
            return Ok(None);
        };
        let (origin, _) = self.frame_origin(*reference)?;
        let space = if self.is_reference(&Value::Object(origin), "VectorMeasurementReference")? {
            Space::Frame(*reference)
        } else {
            Space::Tensor(*reference)
        };
        Ok(Some(Vector {
            numbers: numbers.clone(),
            space,
            bound,
        }))
    }

    // Sums of vectors in one space and multiples by a number. None if no
    // operand is a vector.
    pub(super) fn vector_arithmetic(
        &mut self,
        h: Handle,
        op: &str,
        left: &[Value],
        right: &[Value],
    ) -> Answer<Option<Values>> {
        let ([left], [right]) = (left, right) else {
            return Ok(None);
        };
        let (a, b) = (self.as_vector(left)?, self.as_vector(right)?);
        let open = Ok(Some(vec![Value::Unknown(h)]));
        let own = (a.as_ref().map(|a| a.space), b.as_ref().map(|b| b.space));
        let (numbers, space) = match (op, a, b) {
            (_, None, None) => return self.frame_arithmetic(op, left, right),
            ("+" | "-", Some(a), Some(b)) => {
                let space = match (a.space, b.space) {
                    (Space::Frame(x), Space::Frame(y)) if self.same_frame(x, y)? => a.space,
                    (Space::Tensor(x), Space::Tensor(y)) if self.same_frame(x, y)? => a.space,
                    (Space::Numbers(x), Space::Numbers(y)) => {
                        if a.numbers.len() != b.numbers.len() {
                            return Err(Stop::NotEvaluable);
                        }
                        Space::Numbers(x.max(y))
                    }
                    _ => return open,
                };
                let pairs = a.numbers.into_iter().zip(b.numbers);
                (pairs.collect::<Vec<_>>(), space)
            }
            ("*" | "/", Some(a), None) if matches!(right, Value::Data(_)) => {
                let pairs = a.numbers.into_iter().map(|x| (x, right.clone()));
                (pairs.collect(), a.space)
            }
            ("*", None, Some(b)) if matches!(left, Value::Data(_)) => {
                let pairs = b.numbers.into_iter().map(|x| (left.clone(), x));
                (pairs.collect(), b.space)
            }
            ("*" | "/", Some(a), None) if matches!(right, Value::Quantity(_)) => {
                let Some((number, space)) = self.scaled(op, &a, right)? else {
                    return open;
                };
                let pairs = a.numbers.into_iter().map(|x| (x, number.clone()));
                (pairs.collect(), space)
            }
            ("*", None, Some(b)) if matches!(left, Value::Quantity(_)) => {
                let Some((number, space)) = self.scaled(op, &b, left)? else {
                    return open;
                };
                let pairs = b.numbers.into_iter().map(|x| (number.clone(), x));
                (pairs.collect(), space)
            }
            _ => return open,
        };
        // Positions are bound to the origin of their frame. Two of them have
        // a difference and no sum, and none has a multiple.
        let mut bound = None;
        for (value, own) in [(left, own.0), (right, own.1)] {
            let Some(Space::Frame(frame) | Space::Tensor(frame)) = own else {
                continue;
            };
            let Some(position) = self.is_position(value, frame)? else {
                return open;
            };
            if !self.is_linear(frame)? {
                return open;
            }
            bound = match (op, bound, position) {
                ("+", Some(true), true) | ("*" | "/", _, true) => return Err(Stop::NotEvaluable),
                (_, before, position) => Some(before.unwrap_or(false) != position),
            };
        }
        let mut result = Vec::with_capacity(numbers.len());
        for (x, y) in numbers {
            result.extend(self.arithmetic(h, op, x, y)?);
        }
        if result.iter().any(|v| matches!(v, Value::Unknown(_))) {
            return open;
        }
        let numbers = result;
        let vector = Vector {
            numbers,
            space,
            bound,
        };
        self.vector_of(vector).map(Some)
    }

    fn scaled(&mut self, op: &str, v: &Vector, scale: &Value) -> Answer<Option<(Value, Space)>> {
        let (space, frame): (fn(Instance) -> Space, _) = match v.space {
            Space::Frame(frame) => (Space::Frame, frame),
            Space::Tensor(reference) => (Space::Tensor, reference),
            Space::Numbers(_) => return Ok(None),
        };
        let Value::Quantity(scale) = scale else {
            return Ok(None);
        };
        let scaled = self.scaled_frame(op, frame, scale)?;
        Ok(scaled.map(|(number, frame)| (number, space(frame))))
    }

    /// Whether a vector is bound to the origin of its frame. A free frame
    /// has free vectors only. In a bound one the vector has to tell.
    pub(super) fn is_position(&mut self, vector: &Value, frame: Instance) -> Answer<Option<bool>> {
        let role = self.vector_roles()?.ok_or(Stop::Unsupported)?.bound;
        let stated = self.follow(vec![vector.clone()], role)?;
        let stated = match stated.as_slice() {
            [Value::Data(Literal::Boolean(bound))] => Some(*bound),
            _ => None,
        };
        let of_frame = self.reference_member(frame, TENSOR, "isBound")?;
        Ok(match (of_frame.as_slice(), stated) {
            ([Value::Data(Literal::Boolean(false))], Some(true)) => {
                return Err(Stop::NotEvaluable);
            }
            ([Value::Data(Literal::Boolean(false))], _) => Some(false),
            ([Value::Data(Literal::Boolean(true))], stated) => stated,
            _ => None,
        })
    }

    // Different numbers stand for different vectors.
    pub(super) fn is_linear(&mut self, frame: Instance) -> Answer<bool> {
        Ok(self.is_free_frame(frame)? || self.is_cartesian(frame)?)
    }

    pub(super) fn is_free_frame(&mut self, frame: Instance) -> Answer<bool> {
        let bound = self.reference_member(frame, TENSOR, "isBound")?;
        Ok(matches!(
            bound.as_slice(),
            [Value::Data(Literal::Boolean(false))]
        ))
    }

    fn is_cartesian(&self, frame: Instance) -> Answer<bool> {
        let (frame, _) = self.frame_origin(frame)?;
        let frame = self.objects[frame].feature.ok_or(Stop::Unsupported)?;
        let name = ["ISQSpaceTime", "CartesianSpatial3dCoordinateFrame"];
        Ok(self.batch.specializes_standard(frame, &name)?)
    }

    // None if one of the values is not a vector.
    pub(super) fn vectors_equal(&mut self, a: &Value, b: &Value) -> Answer<Option<Option<bool>>> {
        let (a, b) = match (self.as_vector(a)?, self.as_vector(b)?) {
            (None, None) => return Ok(None),
            (Some(a), Some(b)) => (a, b),
            _ => return Ok(Some(None)),
        };
        // A position and a difference are not one value.
        if a.bound.is_some() && b.bound.is_some() && a.bound != b.bound {
            return Ok(Some(None));
        }
        let linear = match (a.space, b.space) {
            // Two angles can denote one direction.
            (Space::Frame(x), Space::Frame(y)) if self.same_frame(x, y)? => self.is_linear(x)?,
            (Space::Tensor(x), Space::Tensor(y)) if self.same_frame(x, y)? => self.is_linear(x)?,
            // CollectionFunctions::'==' compares the elements.
            (Space::Numbers(_), Space::Numbers(_)) => true,
            // The same vector can be written in two frames.
            _ => return Ok(Some(None)),
        };
        let equal = self.sequences_equal(&a.numbers, &b.numbers)?;
        Ok(Some(equal.filter(|&equal| equal || linear)))
    }

    // CollectionFunctions::'array#'. The elements are in row-major order.
    pub(super) fn array_index(
        &mut self,
        h: Handle,
        array: Instance,
        indexes: Values,
    ) -> Answer<Values> {
        let (dimensions, mut elements) = match self.measured_vector(&Value::Object(array))? {
            // A vector has one dimension.
            Some(Vector {
                numbers,
                space: Space::Frame(_),
                ..
            }) => {
                if indexes.len() != 1 {
                    return Err(Stop::NotEvaluable);
                }
                return self.index(h, numbers, indexes);
            }
            Some(tensor) => match self.tensor_shape(tensor)? {
                Some([dimensions, elements]) => (dimensions, elements),
                None => return Err(Stop::Unsupported),
            },
            None => {
                let mut read = |ty, name| self.library_member(array, &["Collections", ty, name]);
                (
                    read("Array", "dimensions")?,
                    read("Collection", "elements")?,
                )
            }
        };
        let open = |values: &Values| {
            let open = |v: &Value| matches!(v, Value::Unknown(_) | Value::Object(_));
            values.iter().any(open)
        };
        if open(&dimensions)
            || open(&indexes)
            || elements.iter().any(|v| matches!(v, Value::Unknown(_)))
        {
            return Ok(vec![Value::Unknown(h)]);
        }
        let positions = |values: Values| -> Answer<Vec<i128>> {
            let position = |value| match value {
                Value::Data(Literal::Integer(n)) => Ok(n),
                _ => Err(Stop::NotEvaluable),
            };
            values.into_iter().map(position).collect()
        };
        let (dimensions, indexes) = (positions(dimensions)?, positions(indexes)?);
        let size = dimensions.iter().try_fold(1_i128, |n, &d| n.checked_mul(d));
        if dimensions.len() != indexes.len() || size != i128::try_from(elements.len()).ok() {
            return Err(Stop::NotEvaluable);
        }
        let mut position = 0;
        for (&index, &dimension) in indexes.iter().zip(&dimensions) {
            if index < 1 || index > dimension {
                return Ok(Vec::new());
            }
            position = position * dimension + index - 1;
        }
        let position = usize::try_from(position).map_err(|_| Stop::NotEvaluable)?;
        if dimensions.is_empty() || position >= elements.len() {
            return Ok(Vec::new());
        }
        Ok(vec![elements.swap_remove(position)])
    }
}
