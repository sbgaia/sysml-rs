//! Frames that follow from another one by a unit, multiples of vectors by a
//! quantity, and vectors transformed into another frame.
use super::super::{integers, operators};
use super::arrays::{Space, Vector};
use super::functions::Standard;
use super::*;

const PRODUCT: [&str; 2] = ["MeasurementRefCalculations", "CoordinateFrame*"];
pub(super) const TENSOR: &str = "TensorMeasurementReference";
const TRANSFORMATION: &str = "CoordinateTransformation";
pub(super) const VECTOR: &str = "VectorMeasurementReference";

/// The target of a transformation as it lies in the source.
struct Placement {
    origin: Option<Values>,
    turn: Turn,
}

enum Turn {
    None,
    /// The directions of the axes.
    Axes(Vec<Values>),
    /// The axis and the angle, right-handed.
    Rotation(Values, Value),
}

impl Evaluator<'_> {
    /// The values that an instance has for a feature of the library.
    pub(super) fn library_member(&mut self, object: Instance, role: &[&str]) -> Answer<Values> {
        let role = self.batch.standard_target(role)?;
        self.follow(vec![Value::Object(object)], role.ok_or(Stop::Unsupported)?)
    }

    pub(super) fn reference_member(
        &mut self,
        frame: Instance,
        ty: &str,
        name: &str,
    ) -> Answer<Values> {
        self.library_member(frame, &["MeasurementReferences", ty, name])
    }

    pub(super) fn is_reference(&self, value: &Value, name: &str) -> Answer<bool> {
        let Value::Object(object) = value else {
            return Ok(false);
        };
        let feature = self.objects[*object].feature.ok_or(Stop::Unsupported)?;
        self.is_typed(feature, &["MeasurementReferences", name])
    }

    /// The frame that a product started from and its unit. Any other frame
    /// has no unit of this kind.
    pub(super) fn frame_origin(&self, frame: Instance) -> Answer<(Instance, Option<Magnitude>)> {
        let object = &self.objects[frame];
        if object.constructed && object.owner != PACKAGE {
            let call = &self.objects[object.owner];
            if call.feature.is_some() && call.feature == self.batch.standard_target(&PRODUCT)? {
                if let [(_, frame), (_, unit)] = call.fields.as_slice() {
                    if let ([Value::Object(frame)], [Value::Quantity(unit)]) =
                        (frame.as_slice(), unit.as_slice())
                    {
                        return Ok((*frame, Some(unit.clone())));
                    }
                }
            }
        }
        Ok((frame, None))
    }

    /// None if neither is a product with a unit. Two such products are equal
    /// or not known to be.
    pub(super) fn frames_equal(&self, a: Instance, b: Instance) -> Answer<Option<Option<bool>>> {
        let product = |frame| Ok::<_, Stop>(self.frame_origin(frame)?.1.is_some());
        if !product(a)? && !product(b)? {
            return Ok(None);
        }
        Ok(Some(self.same_frame(a, b)?.then_some(true)))
    }

    pub(super) fn same_frame(&self, a: Instance, b: Instance) -> Answer<bool> {
        let ((a, x), (b, y)) = (self.frame_origin(a)?, self.frame_origin(b)?);
        let one = |unit: Option<Magnitude>| {
            unit.unwrap_or_else(|| Magnitude::of_dimension_one(Literal::Integer(1)))
        };
        let (x, y) = (one(x), one(y));
        let mut units = y.units.clone();
        let same = x.units.iter().all(|unit| {
            let place = units.iter().position(|other| other == unit);
            place.map(|place| units.swap_remove(place)).is_some()
        });
        Ok(self.same_object(a, b)
            && same
            && units.is_empty()
            && operators::equal(&x.number, &y.number))
    }

    /// CoordinateFrame* and CoordinateFrame/. A product with a free vector is
    /// free, otherwise the frame stays bound if it was.
    fn frame_by_unit(
        &mut self,
        op: &str,
        frame: Instance,
        unit: Magnitude,
        free: bool,
    ) -> Answer<Instance> {
        let (origin, known) = self.frame_origin(frame)?;
        let known = known.unwrap_or_else(|| Magnitude::scalar(Literal::Integer(1)));
        let unit = self.combine(op, known, unit)?;
        let bound = if free {
            vec![Value::Data(Literal::Boolean(false))]
        } else {
            self.reference_member(frame, TENSOR, "isBound")?
        };
        let function = self.batch.standard_target(&PRODUCT)?;
        let function = function.ok_or(Stop::Unsupported)?;
        let inputs = self.interface(function)?.inputs.clone();
        let &[x, y] = inputs.as_slice() else {
            return Err(Stop::Unsupported);
        };
        let given = vec![
            (x, vec![Value::Object(origin)]),
            (y, vec![Value::Quantity(unit)]),
        ];
        let call = self.object(function, PACKAGE, given)?;
        let mut fields = Vec::new();
        let mut result = self.interface(function)?.output;
        let mut stated = vec![(TENSOR, "isBound", bound)];
        if self.is_reference(&Value::Object(origin), VECTOR)? {
            let orthogonal = self.reference_member(origin, VECTOR, "isOrthogonal")?;
            stated.push((VECTOR, "isOrthogonal", orthogonal));
        } else {
            // The library has such a product for frames only.
            let tensor = self.batch.standard_target(&["TensorCalculations", "["])?;
            let tensor = self.interface(tensor.ok_or(Stop::Unsupported)?)?;
            result = tensor.inputs.get(1).copied();
        }
        let result = result.ok_or(Stop::Unsupported)?;
        for (ty, name, values) in stated {
            let role = self
                .batch
                .standard_target(&["MeasurementReferences", ty, name])?;
            let role = self.member_role(result, role.ok_or(Stop::Unsupported)?)?;
            fields.push((role.ok_or(Stop::Unsupported)?, values));
        }
        let object = self.object(result, call, fields)?;
        self.objects[object].constructed = true;
        Ok(object)
    }

    // None if the value is not known to be a unit.
    fn unit_value(&mut self, value: &Value) -> Answer<Option<Magnitude>> {
        let unit = match value {
            Value::Object(_) if self.is_reference(value, "MeasurementUnit")? => {
                let Value::Object(object) = value else {
                    return Ok(None);
                };
                self.objects[*object].feature.ok_or(Stop::Unsupported)?
            }
            // The product of units is the expression that names them.
            Value::Unknown(h) if self.batch.unit_operation(*h)?.is_some() => *h,
            _ => return Ok(None),
        };
        if !self.unit_constant(unit)? {
            return Ok(None);
        }
        let one = Literal::Integer(1);
        let unit = self.batch.measured_number(one, unit, Default::default());
        Ok(Some(unit.map_err(Self::quantity_stop)?))
    }

    /// Whether both values are known to be the same unit. A product can have
    /// a name in one place and be written out in another.
    pub(super) fn same_unit(&mut self, a: &Value, b: &Value) -> Answer<bool> {
        if let (Value::Object(a), Value::Object(b)) = (a, b) {
            if self.same_object(*a, *b) {
                return Ok(true);
            }
        }
        let (Some(a), Some(b)) = (self.unit_value(a)?, self.unit_value(b)?) else {
            return Ok(false);
        };
        Ok(a.comparable(&b).is_ok() && operators::equal(&a.number, &b.number))
    }

    /// None if the operands are not a frame and a unit.
    pub(super) fn frame_arithmetic(
        &mut self,
        op: &str,
        left: &Value,
        right: &Value,
    ) -> Answer<Option<Values>> {
        if !matches!(op, "*" | "/")
            || !self.is_reference(left, "CoordinateFrame")?
            || self.is_reference(left, "ScalarMeasurementReference")?
        {
            return Ok(None);
        }
        let (Value::Object(frame), Some(unit)) = (left, self.unit_value(right)?) else {
            return Ok(None);
        };
        let frame = self.frame_by_unit(op, *frame, unit, false)?;
        Ok(Some(vec![Value::Object(frame)]))
    }

    pub(super) fn frame_function(
        &mut self,
        h: Handle,
        op: &str,
        args: Vec<Values>,
    ) -> Answer<Values> {
        let [frame, unit] = args.as_slice() else {
            return Err(Stop::NotEvaluable);
        };
        let ([frame], [unit]) = (frame.as_slice(), unit.as_slice()) else {
            return Err(Stop::NotEvaluable);
        };
        if matches!(frame, Value::Object(_)) && !self.is_reference(frame, "CoordinateFrame")?
            || !matches!(frame, Value::Object(_) | Value::Unknown(_))
            || !matches!(unit, Value::Object(_) | Value::Unknown(_))
        {
            return Err(Stop::NotEvaluable);
        }
        let frame = self.frame_arithmetic(op, frame, unit)?;
        Ok(frame.unwrap_or_else(|| vec![Value::Unknown(h)]))
    }

    /// The number of a free quantity as it is written and the frame of its
    /// product with a vector. The number of a computed quantity depends on
    /// the unit that it is read in, so that None is the answer.
    pub(super) fn scaled_frame(
        &mut self,
        op: &str,
        frame: Instance,
        scale: &Magnitude,
    ) -> Answer<Option<(Value, Instance)>> {
        if let Some(number) = scale.plain() {
            return Ok(Some((Value::Data(number.clone()), frame)));
        }
        if !scale.is_linear() {
            return Ok(None);
        }
        let unit = self.batch.unit_of(scale).map_err(Self::quantity_stop)?;
        let (Some(number), Some(unit)) = (scale.reading(), unit) else {
            return Ok(None);
        };
        let number = Value::Data(number.clone());
        Ok(Some((number, self.frame_by_unit(op, frame, unit, true)?)))
    }

    /// The outer product has the frame of its operands.
    /// It is free if both are.
    pub(super) fn outer(
        &mut self,
        h: Handle,
        vectors: Vec<Vector>,
        args: &[Values],
    ) -> Answer<Values> {
        let [a, b] = <[Vector; 2]>::try_from(vectors).map_err(|_| Stop::NotEvaluable)?;
        let (Space::Frame(x), Space::Frame(y)) = (a.space, b.space) else {
            return Err(Stop::NotEvaluable);
        };
        if a.numbers.len() != 3 || b.numbers.len() != 3 {
            return Err(Stop::NotEvaluable);
        }
        if !self.same_frame(x, y)? || !self.is_uniform(x)? {
            return Ok(vec![Value::Unknown(h)]);
        }
        let mut bound = false;
        for (value, frame) in args.iter().flatten().zip([x, y]) {
            match self.is_position(value, frame)? {
                Some(position) => bound |= position,
                None => return Ok(vec![Value::Unknown(h)]),
            }
        }
        let numbers = self.cross(h, &a.numbers, &b.numbers)?;
        self.vector_of(Vector {
            numbers,
            space: a.space,
            bound: Some(bound),
        })
    }

    fn cross(&mut self, h: Handle, a: &[Value], b: &[Value]) -> Answer<Values> {
        let mut result = Vec::with_capacity(3);
        for (i, j) in [(1, 2), (2, 0), (0, 1)] {
            let x = self.number(h, "*", &a[i], &b[j])?;
            let y = self.number(h, "*", &a[j], &b[i])?;
            result.push(self.number(h, "-", &x, &y)?);
        }
        Ok(result)
    }

    fn dot(&mut self, h: Handle, a: &[Value], b: &[Value]) -> Answer<Value> {
        let mut sum = Value::Data(Literal::Integer(0));
        for (x, y) in a.iter().zip(b) {
            let product = self.number(h, "*", x, y)?;
            sum = self.number(h, "+", &sum, &product)?;
        }
        Ok(sum)
    }

    // Both operands are numbers.
    fn number(&mut self, h: Handle, op: &str, a: &Value, b: &Value) -> Answer<Value> {
        one(self.arithmetic(h, op, a.clone(), b.clone())?).ok_or(Stop::NotEvaluable)
    }

    fn call_real(&mut self, h: Handle, package: &str, name: &str, value: Value) -> Answer<Value> {
        let function = Standard { package, name };
        one(self.library_call(h, function, vec![vec![value]])?).ok_or(Stop::NotEvaluable)
    }

    /// The same vector in the target frame of a transformation.
    pub(super) fn transform(&mut self, h: Handle, args: &[Values]) -> Answer<Values> {
        let open = Ok(vec![Value::Unknown(h)]);
        let [transformation, vector] = args else {
            return Err(Stop::NotEvaluable);
        };
        let ([transformation], [value]) = (transformation.as_slice(), vector.as_slice()) else {
            return Err(Stop::NotEvaluable);
        };
        let Value::Object(object) = transformation else {
            return match transformation {
                Value::Unknown(_) => open,
                _ => Err(Stop::NotEvaluable),
            };
        };
        if !self.is_reference(transformation, TRANSFORMATION)? {
            return Err(Stop::NotEvaluable);
        }
        let Some(vector) = self.as_vector(value)? else {
            return match value {
                Value::Unknown(_) | Value::Object(_) => open,
                _ => Err(Stop::NotEvaluable),
            };
        };
        let source = self.reference_member(*object, TRANSFORMATION, "source")?;
        let target = self.reference_member(*object, TRANSFORMATION, "target")?;
        let (Some(Value::Object(source)), Some(Value::Object(target)), Space::Frame(frame)) =
            (one(source), one(target), vector.space)
        else {
            return open;
        };
        if !self.same_frame(frame, source)? {
            return open;
        }
        let Some(placement) = self.placement(h, transformation, source)? else {
            return open;
        };
        // A position stays one, a free vector stays free.
        let bound = self.is_position(value, frame)?;
        let target_free = self.is_free_frame(target)?;
        if bound.is_none() || target_free && bound == Some(true) {
            return open;
        }
        let position = bound == Some(true);
        let frames = [frame, target];
        let Some(numbers) = self.placed(h, position, vector.numbers, placement, frames)? else {
            return open;
        };
        self.vector_of(Vector {
            numbers,
            space: Space::Frame(target),
            bound,
        })
    }

    fn placed(
        &mut self,
        h: Handle,
        position: bool,
        mut numbers: Values,
        placement: Placement,
        [source, target]: [Instance; 2],
    ) -> Answer<Option<Values>> {
        let Some(factor) = self.lengths(source, target)? else {
            return Ok(None);
        };
        // A position is counted from the origin, a difference is not.
        if let (Some(origin), true) = (placement.origin, position) {
            for (number, start) in numbers.iter_mut().zip(&origin) {
                *number = self.number(h, "-", number, start)?;
            }
        }
        let mut result = match placement.turn {
            Turn::None => numbers,
            Turn::Axes(axes) => {
                let mut result = Vec::with_capacity(axes.len());
                for axis in &axes {
                    let along = self.dot(h, &numbers, axis)?;
                    let length = self.length(h, axis)?;
                    result.push(match length {
                        Value::Data(Literal::Integer(1)) => along,
                        length => self.number(h, "/", &along, &length)?,
                    });
                }
                result
            }
            // The components turn against the frame.
            Turn::Rotation(axis, angle) => {
                let cosine = self.call_real(h, "TrigFunctions", "cos", angle.clone())?;
                let sine = self.call_real(h, "TrigFunctions", "sin", angle)?;
                let length = self.length(h, &axis)?;
                let mut unit = Vec::with_capacity(axis.len());
                for number in &axis {
                    unit.push(self.number(h, "/", number, &length)?);
                }
                let one = Value::Data(Literal::Integer(1));
                let rest = self.number(h, "-", &one, &cosine)?;
                let along = self.dot(h, &unit, &numbers)?;
                let along = self.number(h, "*", &along, &rest)?;
                let across = self.cross(h, &unit, &numbers)?;
                let mut result = Vec::with_capacity(numbers.len());
                for index in 0..numbers.len() {
                    let x = self.number(h, "*", &numbers[index], &cosine)?;
                    let y = self.number(h, "*", &across[index], &sine)?;
                    let z = self.number(h, "*", &unit[index], &along)?;
                    let x = self.number(h, "-", &x, &y)?;
                    result.push(self.number(h, "+", &x, &z)?);
                }
                result
            }
        };
        if !matches!(factor, Literal::Integer(1)) {
            let factor = Value::Data(factor);
            for number in &mut result {
                *number = self.number(h, "*", number, &factor)?;
            }
        }
        Ok(Some(result))
    }

    // An integer for a direction with whole length.
    fn length(&mut self, h: Handle, direction: &[Value]) -> Answer<Value> {
        let square = self.dot(h, direction, direction)?;
        if matches!(square, Value::Data(Literal::Integer(1))) {
            return Ok(square);
        }
        self.call_real(h, "RealFunctions", "sqrt", square)
    }

    // How many units of the target make one unit of the source, if both have
    // orthogonal axes with one unit.
    fn lengths(&mut self, source: Instance, target: Instance) -> Answer<Option<Literal>> {
        let mut units = Vec::with_capacity(2);
        for frame in [source, target] {
            if !self.is_uniform(frame)? {
                return Ok(None);
            }
            let (origin, factor) = self.frame_origin(frame)?;
            let unit = self.reference_member(origin, TENSOR, "mRefs")?;
            let Some(first) = unit.first() else {
                return Ok(None);
            };
            let Some(mut unit) = self.unit_value(first)? else {
                return Ok(None);
            };
            if let Some(factor) = factor {
                unit = self.combine("*", unit, factor)?;
            }
            units.push(unit);
        }
        let [source, target] = <[Magnitude; 2]>::try_from(units).map_err(|_| Stop::Unsupported)?;
        let ratio = self.combine("/", source, target)?;
        let ratio = ratio.ratio().ok_or(Stop::NotEvaluable)?.clone();
        Ok(Some(integers::whole(&ratio).unwrap_or(ratio)))
    }

    // None if the transformation leaves open where the target lies. The
    // library does not tell which way its matrix maps.
    fn placement(
        &mut self,
        h: Handle,
        value: &Value,
        source: Instance,
    ) -> Answer<Option<Placement>> {
        let Value::Object(object) = *value else {
            return Ok(None);
        };
        if self.is_reference(value, "NullTransformation")? {
            return Ok(Some(Placement {
                origin: None,
                turn: Turn::None,
            }));
        }
        if self.is_reference(value, "CoordinateFramePlacement")? {
            let kind = "CoordinateFramePlacement";
            let origin = self.reference_member(object, kind, "origin")?;
            let Some(origin) = self.in_frame(&origin, source)? else {
                return Ok(None);
            };
            let directions = self.reference_member(object, kind, "basisDirections")?;
            let mut axes = Vec::with_capacity(directions.len());
            for direction in directions {
                let Some(axis) = self.in_frame(&[direction], source)? else {
                    return Ok(None);
                };
                axes.push(axis);
            }
            if axes.is_empty() {
                let turn = Turn::None;
                let origin = Some(origin);
                return Ok(Some(Placement { origin, turn }));
            }
            if axes.len() != origin.len() {
                return Err(Stop::NotEvaluable);
            }
            for (index, a) in axes.iter().enumerate() {
                for b in &axes[..index] {
                    let product = self.dot(h, a, b)?;
                    let lengths = (self.length(h, a)?, self.length(h, b)?);
                    let lengths = self.number(h, "*", &lengths.0, &lengths.1)?;
                    // The axes are not those of the orthogonal target.
                    let cosine = self.number(h, "/", &product, &lengths)?;
                    let right =
                        matches!(&cosine, Value::Data(x) if operators::real(x)?.abs() < 1e-12);
                    if !right {
                        return Err(Stop::NotEvaluable);
                    }
                }
            }
            return Ok(Some(Placement {
                origin: Some(origin),
                turn: Turn::Axes(axes),
            }));
        }
        if self.is_reference(value, "TranslationRotationSequence")? {
            return self.sequence(h, object, source);
        }
        Ok(None)
    }

    // Translations in the source frame, then at most one rotation. The
    // standard does not define what follows a rotation is measured in.
    fn sequence(
        &mut self,
        h: Handle,
        object: Instance,
        source: Instance,
    ) -> Answer<Option<Placement>> {
        let steps = self.library_member(object, &["Collections", "Collection", "elements"])?;
        let mut origin: Option<Values> = None;
        let mut turn = Turn::None;
        for step in steps {
            let Value::Object(step_object) = step else {
                return Ok(None);
            };
            if !matches!(turn, Turn::None) {
                return Ok(None);
            }
            if self.is_reference(&step, "Translation")? {
                let vector =
                    self.reference_member(step_object, "Translation", "translationVector")?;
                let Some(vector) = self.in_frame(&vector, source)? else {
                    return Ok(None);
                };
                origin = Some(match origin {
                    None => vector,
                    Some(origin) => {
                        let mut sum = Vec::with_capacity(origin.len());
                        for (x, y) in origin.iter().zip(&vector) {
                            sum.push(self.number(h, "+", x, y)?);
                        }
                        sum
                    }
                });
            } else if self.is_reference(&step, "Rotation")? {
                let intrinsic = self.reference_member(step_object, "Rotation", "isIntrinsic")?;
                if !matches!(intrinsic.as_slice(), [Value::Data(Literal::Boolean(true))]) {
                    return Ok(None);
                }
                let axis = self.reference_member(step_object, "Rotation", "axisDirection")?;
                let angle = one(self.reference_member(step_object, "Rotation", "angle")?);
                let (Some(axis), Some(angle @ Value::Quantity(_))) =
                    (self.in_frame(&axis, source)?, angle)
                else {
                    return Ok(None);
                };
                if axis.len() != 3 {
                    return Err(Stop::NotEvaluable);
                }
                turn = Turn::Rotation(axis, angle);
            } else {
                return Ok(None);
            }
        }
        Ok((origin.is_some() || !matches!(turn, Turn::None)).then_some(Placement { origin, turn }))
    }

    // The numbers of a vector in this frame.
    fn in_frame(&mut self, values: &[Value], frame: Instance) -> Answer<Option<Values>> {
        let [value] = values else {
            return Ok(None);
        };
        Ok(match self.as_vector(value)? {
            Some(Vector {
                numbers,
                space: Space::Frame(own),
                ..
            }) if self.same_frame(own, frame)? => Some(numbers),
            _ => None,
        })
    }
}
