//! Calls of model functions, of calculation usages and of the standard
//! functions that the library declares without a body.
use super::super::quantity::{adjust, Magnitude};
use super::super::{complex::is_complex, integers, operators, ratios};
use super::{complex, vectors, *};
use std::cmp::Ordering;

/// The packages whose arithmetic functions agree on their operands.
const NUMERIC: &[&str] = &[
    "BaseFunctions",
    "DataFunctions",
    "ScalarFunctions",
    "NumericalFunctions",
    "NaturalFunctions",
    "IntegerFunctions",
    "RationalFunctions",
    "RealFunctions",
    "QuantityCalculations",
    "BooleanFunctions",
    "StringFunctions",
];

#[derive(Clone, Copy)]
pub(super) struct Standard<'a> {
    pub(super) package: &'a str,
    pub(super) name: &'a str,
}

struct Argument {
    /// The input designated by name.
    input: Option<Handle>,
    expression: Handle,
}

impl<'a> Evaluator<'a> {
    pub(super) fn invocation(&mut self, h: Handle, context: Instance) -> Answer<Values> {
        let b = self.batch;
        if b.lacks_function(h)? {
            return Err(Stop::Unresolved(h));
        }
        let target = b.instantiated_type(h)?.ok_or(Stop::Unresolved(h))?;
        let arguments = self.arguments(h)?;
        if b.kind(target)?.is_a(Kind::Feature) {
            // The feature can be bound to another calculation.
            let object = match one(self.read(target, context)?) {
                Some(Value::Object(object)) => self.actual(object)?,
                Some(Value::Unknown(_)) => None,
                _ => return Err(Stop::NotEvaluable),
            };
            let Some(object) = object else {
                return Ok(vec![Value::Unknown(h)]);
            };
            return self.call(h, object, arguments, context);
        }
        // Any other behavior yields its performance instead of a result.
        if !b.kind(target)?.is_a(Kind::Function) {
            return Err(Stop::Unsupported);
        }
        // The body of a function in a part reads the part that calls it.
        let mut owner = PACKAGE;
        if let Some(home) = b.structural_owner(target) {
            if b.kind(home)?.is_a(Kind::Type) && !b.in_language_library(target)? {
                owner = context;
                while let Some(feature) = self.objects[owner].feature {
                    if b.specializes(feature, home)? {
                        break;
                    }
                    owner = self.objects[owner].owner;
                }
            }
        }
        let performance = self.object(target, owner, Vec::new())?;
        self.call(h, performance, arguments, context)
    }

    fn arguments(&mut self, call: Handle) -> Answer<Vec<Argument>> {
        let b = self.batch;
        let mut arguments = Vec::new();
        for parameter in b.links(
            call,
            crate::batch::LinkProperty::OwnedMember(Kind::ParameterMembership),
        )? {
            let Some(edge) = b.owned_feature_value(parameter)? else {
                continue;
            };
            let expression = b.value_of(edge)?;
            let mut input = None;
            for edge in b.owned_relationships(parameter, Kind::Redefinition) {
                if !b.is_implied(edge)? && input.replace(b.target_of(edge)?).is_some() {
                    return Err(Stop::NotEvaluable);
                }
            }
            arguments.push(Argument { input, expression });
        }
        Ok(arguments)
    }

    fn call(
        &mut self,
        h: Handle,
        performance: Instance,
        arguments: Vec<Argument>,
        context: Instance,
    ) -> Answer<Values> {
        let b = self.batch;
        let function = self.objects[performance].feature.ok_or(Stop::Unsupported)?;
        if let [Argument { expression, .. }] = arguments[..] {
            for name in ["head", "last"] {
                if b.standard_target(&["SequenceFunctions", name])? == Some(function) {
                    if let Some(end) = self.value_at_end(expression, name == "last", context)? {
                        return Ok(vec![end]);
                    }
                }
            }
        }
        // Positions suffice for the operands of a standard operator.
        let native = self.standard(function)?;
        let standard = native.is_some();
        let inputs = if standard {
            let function = b.function_of(function)?.ok_or(Stop::Unsupported)?;
            b.function_inputs(function)?
        } else {
            self.interface(function)?.inputs.clone()
        };
        let mut values: Vec<Option<Handle>> = vec![None; inputs.len()];
        for (index, argument) in arguments.into_iter().enumerate() {
            let slot = match argument.input {
                None => index,
                Some(target) => {
                    let mut slot = None;
                    for (index, &input) in inputs.iter().enumerate() {
                        if b.redefines_role(input, target)? || b.redefines_role(target, input)? {
                            slot = Some(index);
                            break;
                        }
                    }
                    slot.ok_or(Stop::NotEvaluable)?
                }
            };
            if standard && slot >= values.len() {
                values.resize(slot + 1, None);
            }
            let value = values.get_mut(slot).ok_or(Stop::NotEvaluable)?;
            if value.is_some() {
                return Err(Stop::NotEvaluable);
            }
            *value = Some(argument.expression);
        }
        // A measurement reference is a declaration, not a value.
        match (native.map(|f| f.name), values.as_slice()) {
            (Some("["), &[Some(number), Some(unit)]) => {
                return self.bracket(h, number, unit, context)
            }
            (Some("ConvertQuantity"), &[Some(value), Some(unit)]) => {
                return self.converted(h, value, unit, context)
            }
            _ => (),
        }
        // Of the built-in functions only these do not read all values alike.
        let makes_vector = |name| arrays::NUMERICAL.iter().any(|&(_, f)| f == name);
        let by_order =
            native.is_none_or(|f| matches!(f.name, "#" | "reduce") || makes_vector(f.name));
        let mut given = Vec::with_capacity(values.len());
        let mut unordered = Vec::new();
        for (index, argument) in values.into_iter().enumerate() {
            let mut value = argument.map(|v| self.eval(v, context)).transpose()?;
            // A total over what is only read as one thing is not known.
            let counts = argument.filter(|_| !self.several.is_empty() && !self.counting);
            if let (Some(argument), Some(&input)) = (counts, inputs.get(index)) {
                let bounds = self.declared_bounds(PACKAGE, input)?;
                if matches!(bounds, Some((_, None | Some(2..)))) {
                    let slots = std::mem::take(&mut self.slots);
                    let clashes = std::mem::take(&mut self.clashes);
                    let (inside, outdated) = (self.inside.len(), self.outdated);
                    self.counting = true;
                    let counted = self.eval(argument, context);
                    self.counting = false;
                    self.forget_values(inside);
                    self.outdated = outdated;
                    self.slots = slots;
                    self.clashes = clashes;
                    value = Some(counted?);
                }
            }
            if let (true, Some(argument), Some(value)) = (by_order, argument, &value) {
                if self.lacks_order(argument, value, context)? {
                    unordered.push(index);
                }
            }
            given.push(value);
        }
        let ordered = match native.map(|f| f.name) {
            Some(name) if name == "#" || makes_vector(name) => true,
            Some("reduce") => !self.is_symmetric(&given)?,
            _ => false,
        };
        let result = self.apply(h, performance, &inputs, given, &unordered)?;
        if ordered && unordered.contains(&0) && !result.is_empty() {
            return self.open(h, "depends on the order of values that have none");
        }
        Ok(result)
    }

    // The value that surely is the first one or the last one, whatever the others are
    // and in whatever order: 9 is the first of (9, u).
    fn value_at_end(
        &mut self,
        source: Handle,
        last: bool,
        context: Instance,
    ) -> Answer<Option<Value>> {
        let values = self.eval(source, context)?;
        let end = if last { values.last() } else { values.first() };
        let end = end.filter(|v| !matches!(v, Value::Unknown(_))).cloned();
        if end.is_none() || !self.lacks_order(source, &values, context)? {
            return Ok(end);
        }
        let mut items = self.items(source)?;
        if last {
            items.reverse();
        }
        for item in items {
            if !self.eval(item, context)?.is_empty() {
                return self.nested(|e| e.value_at_end(item, last, context));
            }
        }
        Ok(None)
    }

    pub(super) fn apply(
        &mut self,
        h: Handle,
        performance: Instance,
        inputs: &[Handle],
        values: Vec<Option<Values>>,
        unordered: &[usize],
    ) -> Answer<Values> {
        let b = self.batch;
        let function = self.objects[performance].feature.ok_or(Stop::Unsupported)?;
        self.check_complex(inputs, &values)?;
        if let Some(standard) = self.standard(function)? {
            let count = values.iter().flatten().count();
            let values: Vec<_> = values.into_iter().flatten().collect();
            // Only a trailing input can be omitted.
            if count != values.len() {
                return Err(Stop::NotEvaluable);
            }
            return self.library_call(h, standard, values);
        }
        let owner = self.objects[performance].owner;
        let mut fields = self.objects[performance].fields.clone();
        let mut supplied = Vec::new();
        let mut loose = Vec::new();
        for (index, (&input, value)) in inputs.iter().zip(values).enumerate() {
            // Names in the body can refer to any feature with this role.
            let input = self.member_role(function, input)?.unwrap_or(input);
            match value {
                Some(value) => {
                    // A fixed value of the input excludes any argument.
                    if b.other_fixed_value(input, None)? {
                        return Err(Stop::NotEvaluable);
                    }
                    self.check_dimension(input, &value)?;
                    supplied.push(input);
                    if unordered.contains(&index) {
                        loose.push(input);
                    }
                    fields.push((input, value));
                }
                None => {
                    let bound = b.parameter_binding(input).map_err(binding_error)?.is_some();
                    if !bound {
                        if !b.optional_operand(input)? {
                            return Err(Stop::NotEvaluable);
                        }
                        fields.push((input, Vec::new()));
                    }
                }
            }
        }
        let performance = self.object(function, owner, fields)?;
        let loose = loose.into_iter().map(|input| (performance, input));
        self.unordered.extend(loose);
        if b.in_language_library(function)? && !self.presupposed(performance, function)? {
            return Err(Stop::NotEvaluable);
        }
        for input in supplied {
            // A bound can depend on another input of the same call.
            let values = self.member(performance, input)?;
            self.check_count(performance, input, &values)?;
        }
        // The same call within itself never ends.
        for &active in &self.calls {
            if self.same_call(active, performance) {
                return Err(Stop::Unbounded);
            }
        }
        self.calls.push(performance);
        let result = self.result(performance);
        self.calls.pop();
        result
    }

    // The library states in invariants which arguments a function is for. True
    // unless one of them is false.
    fn presupposed(&mut self, performance: Instance, function: Handle) -> Answer<bool> {
        let b = self.batch;
        for edge in b.owned_relationships(function, Kind::FeatureMembership) {
            let member = b.session.store.get(edge)?.target;
            let member = member.ok_or(Stop::Unsupported)?;
            if b.kind(member)? != Kind::Invariant {
                continue;
            }
            let invariant = self.object(member, performance, Vec::new())?;
            if let [Value::Data(Literal::Boolean(false))] = self.result(invariant)?.as_slice() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn same_call(&self, a: Instance, b: Instance) -> bool {
        let (a, b) = (&self.objects[a], &self.objects[b]);
        let equal = |(x, y): (&Value, &Value)| match (x, y) {
            (Value::Data(x), Value::Data(y)) => x == y,
            (Value::Quantity(x), Value::Quantity(y)) => x.number == y.number && x.units == y.units,
            (Value::Object(x), Value::Object(y)) => x == y,
            (Value::Unknown(x), Value::Unknown(y)) => x == y,
            (Value::Zero, Value::Zero) => true,
            _ => false,
        };
        a.feature == b.feature
            && a.owner == b.owner
            && a.fields.len() == b.fields.len()
            && a.fields
                .iter()
                .zip(&b.fields)
                .all(|((f, x), (g, y))| f == g && x.len() == y.len() && x.iter().zip(y).all(equal))
    }

    // An expression that only names an expression input stands for the actual
    // expression, or for none if the input has no value.
    fn actual(&mut self, mut object: Instance) -> Answer<Option<Instance>> {
        let b = self.batch;
        loop {
            self.budget.spend(1)?;
            let feature = self.objects[object].feature.ok_or(Stop::Unsupported)?;
            let mut wrapped = None;
            if b.kind(feature)? == Kind::Expression {
                for edge in b.owned_relationships(feature, Kind::FeatureTyping) {
                    let target = b.target_of(edge)?;
                    if b.kind(target)?.is_a(Kind::Feature) {
                        wrapped = Some(target);
                    }
                }
            }
            let Some(target) = wrapped else {
                return Ok(Some(object));
            };
            object = match one(self.read(target, self.objects[object].owner)?) {
                Some(Value::Object(next)) if next != object => next,
                _ => return Ok(None),
            };
        }
    }

    // Apply an expression that was passed as an argument.
    fn apply_body(&mut self, h: Handle, body: &Values, args: Vec<Values>) -> Answer<Values> {
        let object = match body.as_slice() {
            [Value::Object(object)] => *object,
            [Value::Unknown(_)] => return Ok(vec![Value::Unknown(h)]),
            _ => return Err(Stop::Unsupported),
        };
        let Some(object) = self.actual(object)? else {
            return Ok(vec![Value::Unknown(h)]);
        };
        let function = self.objects[object].feature.ok_or(Stop::Unsupported)?;
        let complex = |v: &Value| matches!(v, Value::Data(number) if is_complex(number));
        let inputs = match self.standard(function)? {
            Some(_) if args.iter().flatten().any(complex) => {
                let function = self.batch.function_of(function)?;
                self.batch
                    .function_inputs(function.ok_or(Stop::Unsupported)?)?
            }
            Some(_) => Vec::new(),
            None => self.interface(function)?.inputs.clone(),
        };
        if self.standard(function)?.is_none() && inputs.len() < args.len() {
            return Err(Stop::Unsupported);
        }
        self.apply(
            h,
            object,
            &inputs,
            args.into_iter().map(Some).collect(),
            &[],
        )
    }

    // A standard function without a body, or a reference to one.
    pub(super) fn standard(&mut self, function: Handle) -> Answer<Option<Standard<'a>>> {
        let b = self.batch;
        let function = if b.kind(function)?.is_a(Kind::Feature) {
            if b.kind(function)? != Kind::Expression
                || self.interface(function)?.expression.is_some()
            {
                return Ok(None);
            }
            match b.function_of(function) {
                Ok(Some(function)) => function,
                Ok(None) | Err(Error::Pending) => return Ok(None),
                Err(error) => return Err(error.into()),
            }
        } else {
            function
        };
        if !b.in_language_library(function)? {
            return Ok(None);
        }
        let Some(package) = b.structural_owner(function) else {
            return Ok(None);
        };
        let (package, name) = (b.name(package)?, b.name(function)?);
        let native = match package {
            "ControlFunctions" => matches!(
                name,
                "collect"
                    | "select"
                    | "reject"
                    | "reduce"
                    | "exists"
                    | "forAll"
                    | "allTrue"
                    | "anyTrue"
                    | "and"
                    | "or"
                    | "implies"
            ),
            "SequenceFunctions" => matches!(name, "size" | "#"),
            "TrigFunctions" => matches!(name, "sin" | "cos" | "arcsin" | "arccos" | "arctan"),
            "OccurrenceFunctions" => name == "===",
            "VectorFunctions" | "VectorCalculations" => vectors::is_declared_only(package, name),
            "MeasurementRefCalculations" => true,
            "TensorCalculations" => true,
            "ComplexFunctions" => complex::is_declared_only(name),
            // The library itself defines these.
            "DataFunctions" if name == "===" => false,
            "NumericalFunctions" if matches!(name, "sum0" | "product1") => false,
            "RealFunctions" if matches!(name, "re" | "im" | "arg") => false,
            _ => NUMERIC.contains(&package),
        };
        Ok(native.then_some(Standard { package, name }))
    }

    pub(super) fn library_call(
        &mut self,
        h: Handle,
        function: Standard<'_>,
        mut args: Vec<Values>,
    ) -> Answer<Values> {
        let Standard { package, name } = function;
        if args.is_empty() && matches!(name, "size" | "allTrue" | "anyTrue") {
            args.push(Vec::new());
        }
        match (package, name, args.len()) {
            ("ControlFunctions", "allTrue" | "anyTrue", 1) => {
                let values = args.pop().unwrap_or_default();
                let decisive = name == "anyTrue";
                let (mut open, mut decided) = (false, false);
                for value in values {
                    match value {
                        Value::Data(Literal::Boolean(v)) => decided |= v == decisive,
                        Value::Unknown(_) | Value::Object(_) => open = true,
                        _ => return Err(Stop::Unsupported),
                    }
                }
                Ok(vec![if open && !decided {
                    Value::Unknown(h)
                } else {
                    Value::Data(Literal::Boolean(decided == decisive))
                }])
            }
            ("ControlFunctions", "reduce", 2) => {
                let body = args.pop().unwrap_or_default();
                self.reduce(h, args.pop().unwrap_or_default(), body)
            }
            ("ControlFunctions", "and" | "or" | "implies", 2) => {
                let second = args.pop().unwrap_or_default();
                self.named_condition(h, name, &args[0], second)
            }
            ("ControlFunctions", _, 2) => {
                let body = args.pop().unwrap_or_default();
                self.iterate(h, name, args.pop().unwrap_or_default(), body)
            }
            ("SequenceFunctions", "size", 1) => {
                let values = args.pop().unwrap_or_default();
                if values.iter().any(|v| matches!(v, Value::Unknown(_))) {
                    return Ok(vec![Value::Unknown(h)]);
                }
                Ok(vec![Value::Data(Literal::Integer(values.len() as i128))])
            }
            ("VectorFunctions" | "VectorCalculations", _, _) => {
                self.vector_function(h, function, args)
            }
            ("TensorCalculations", _, _) => self.tensor_function(h, name, args),
            ("ComplexFunctions", _, _) => self.complex_function(h, function, args),
            // The product of two units is the expression that names them.
            ("MeasurementRefCalculations", "*" | "/" | "^" | "**", 2) => {
                Ok(vec![Value::Unknown(h)])
            }
            ("MeasurementRefCalculations", "CoordinateFrame*", _) => {
                self.frame_function(h, "*", args)
            }
            ("MeasurementRefCalculations", "CoordinateFrame/", _) => {
                self.frame_function(h, "/", args)
            }
            // The symbol of a unit is its short name.
            ("MeasurementRefCalculations", "ToString", 1) => {
                let Some(Value::Object(unit)) = args.pop().and_then(one) else {
                    return Ok(vec![Value::Unknown(h)]);
                };
                let unit = self.objects[unit].feature.ok_or(Stop::Unsupported)?;
                if !self.declared_unit(unit)? {
                    return Ok(vec![Value::Unknown(h)]);
                }
                let symbol = self.batch.declared_short_name(unit)?;
                let symbol = symbol.ok_or(Stop::NotEvaluable)?;
                Ok(vec![Value::Data(Literal::String(symbol.into()))])
            }
            (_, "sum" | "product", 1) => {
                let values = args.pop().unwrap_or_default();
                self.total(h, function, values)
            }
            (
                _,
                "+" | "-" | "*" | "/" | "%" | "^" | "**" | "<" | "<=" | ">" | ">=" | "==" | "!="
                | "," | "#" | ".." | "min" | "max" | "&" | "|" | "xor",
                1 | 2,
            ) => self.apply_operator(h, name, args),
            // Portions of one life. Only the same occurrence is known to be.
            ("OccurrenceFunctions", "===", 2) => {
                let occurrence = |v: &Value| matches!(v, Value::Object(_) | Value::Unknown(_));
                if !args.iter().flatten().all(occurrence) {
                    return Err(Stop::NotEvaluable);
                }
                self.apply_operator(h, name, args)
            }
            (
                _,
                "not"
                | "rat"
                | "numer"
                | "denom"
                | "gcd"
                | "Substring"
                | "ToString"
                | "ToBoolean"
                | "ToNatural"
                | "ToInteger"
                | "ToRational"
                | "ToReal"
                | "ToDimensionOneValue",
                _,
            ) => self.conversion(h, function, args),
            (_, _, 1) => {
                let Some(value) = self.operand(args.pop().unwrap_or_default())? else {
                    return Err(Stop::NotEvaluable);
                };
                match value {
                    Value::Unknown(_) | Value::Object(_) => Ok(vec![Value::Unknown(h)]),
                    Value::Zero => self.unary_function(function, Value::Data(Literal::Integer(0))),
                    value => self.unary_function(function, value),
                }
            }
            _ => Err(Stop::Unsupported),
        }
    }

    pub(super) fn unary_function(
        &mut self,
        function: Standard<'_>,
        value: Value,
    ) -> Answer<Values> {
        let Standard { package, name } = function;
        let number = match value {
            Value::Quantity(q) => {
                let result = match name {
                    "sqrt" => self.combine("^", q, Magnitude::scalar(Self::half()?))?,
                    "abs" | "floor" | "round" => {
                        let result = self.batch.adjusted_quantity(name, q, &mut self.budget);
                        result.map_err(Self::quantity_stop)?
                    }
                    // The test applies to the number in the quantity's own unit.
                    "isZero" | "isUnit" => {
                        let number = q.reading().ok_or(Stop::Unsupported)?.clone();
                        return self.unary_function(function, Value::Data(number));
                    }
                    _ => return Err(Stop::Unsupported),
                };
                return Ok(vec![Value::Quantity(result)]);
            }
            Value::Data(number) => number,
            _ => return Err(Stop::Unsupported),
        };
        if let Literal::String(text) = &number {
            return match (package, name) {
                ("StringFunctions", "Length") => Ok(vec![Value::Data(Literal::Integer(
                    text.chars().count() as i128,
                ))]),
                _ => Err(Stop::Unsupported),
            };
        }
        if matches!(name, "isZero" | "isUnit") {
            let expected = Literal::Integer(i128::from(name == "isUnit"));
            let equal = operators::same(&number, &expected);
            let equal = equal.ok_or(Stop::Quantity(QuantityError::Close))?;
            return Ok(vec![Value::Data(Literal::Boolean(equal))]);
        }
        if let (Literal::Complex(z), "abs") = (&number, name) {
            let size = super::super::complex::modulus(z, &mut self.budget);
            return Ok(vec![Value::Data(size.map_err(Self::quantity_stop)?)]);
        }
        if matches!(name, "abs" | "floor" | "round") {
            let mut number = adjust(name, number, &mut self.budget).map_err(Self::quantity_stop)?;
            // RealFunctions::floor and round have an Integer result.
            if name != "abs" {
                number = integers::whole(&number).ok_or(Stop::Unsupported)?;
            }
            return Ok(vec![Value::Data(number)]);
        }
        let function = match (package, name) {
            (_, "sqrt") => f64::sqrt,
            ("TrigFunctions", "sin") => f64::sin,
            ("TrigFunctions", "cos") => f64::cos,
            ("TrigFunctions", "arcsin") => f64::asin,
            ("TrigFunctions", "arccos") => f64::acos,
            ("TrigFunctions", "arctan") => f64::atan,
            _ => return Err(Stop::Unsupported),
        };
        operators::real(&number)?;
        // UnitBoundedReal. The nearest binary64 number can be 1 all the same.
        if matches!(name, "arcsin" | "arccos") {
            let size = adjust("abs", number.clone(), &mut self.budget);
            let size = size.map_err(Self::quantity_stop)?;
            if operators::compare(&size, &Literal::Integer(1)) == Some(Ordering::Greater) {
                return Err(Stop::NotEvaluable);
            }
        }
        let result = match name {
            "sqrt" => ratios::root(&number),
            _ => ratios::function(name, function, &number),
        };
        Ok(vec![Value::Data(result.map_err(Self::quantity_stop)?)])
    }

    fn half() -> Answer<Literal> {
        ratios::literal("0.5").ok_or(Stop::Unsupported)
    }

    fn total(&mut self, h: Handle, function: Standard<'_>, values: Values) -> Answer<Values> {
        let sum = function.name == "sum";
        for pair in values.windows(2) {
            self.check_cycle("+", &pair[..1], &pair[1..])?;
        }
        let mut values = values.into_iter();
        let Some(first) = values.next() else {
            return Ok(vec![match function.package {
                "NumericalFunctions" | "QuantityCalculations" if sum => Value::Zero,
                "RealFunctions" | "RationalFunctions" => Value::Data(
                    ratios::literal(if sum { "0" } else { "1" }).ok_or(Stop::Unsupported)?,
                ),
                _ => Value::Data(Literal::Integer(i128::from(!sum))),
            }]);
        };
        let mut total = self.operand(vec![first])?.ok_or(Stop::Unsupported)?;
        for value in values {
            self.budget.spend(1)?;
            let value = self.operand(vec![value])?.ok_or(Stop::Unsupported)?;
            let next = self.arithmetic(h, if sum { "+" } else { "*" }, total, value)?;
            total = one(next).ok_or(Stop::NotEvaluable)?;
        }
        Ok(vec![match total {
            Value::Object(_) => Value::Unknown(h),
            total => total,
        }])
    }

    fn reduce(&mut self, h: Handle, source: Values, body: Values) -> Answer<Values> {
        let mut source = source.into_iter();
        let Some(mut total) = source.next() else {
            return Ok(Vec::new());
        };
        for value in source {
            if matches!(value, Value::Unknown(_)) {
                return Ok(vec![Value::Unknown(h)]);
            }
            let next = self.apply_body(h, &body, vec![vec![total], vec![value]])?;
            total = one(next).ok_or(Stop::Unsupported)?;
        }
        Ok(vec![match total {
            Value::Unknown(_) => Value::Unknown(h),
            total => total,
        }])
    }

    // Whether two lists are equal in some order, and one of them has none.
    pub(super) fn can_be_in_order(
        &mut self,
        sources: [Handle; 2],
        left: &[Value],
        right: &[Value],
        context: Instance,
    ) -> Answer<bool> {
        let b = self.batch;
        if left.len() != right.len() || left.len() < 2 {
            return Ok(false);
        }
        // A list equals itself.
        let [one, other] = [b.named_path(sources[0])?, b.named_path(sources[1])?];
        if one.named && other.named && one.links == other.links {
            return Ok(false);
        }
        let mut rest = right.to_vec();
        for value in left {
            let mut found = None;
            for (index, other) in rest.iter().enumerate() {
                let pair = [value, other].map(std::slice::from_ref);
                if self.sequences_equal(pair[0], pair[1])? != Some(false) {
                    found = Some(index);
                    break;
                }
            }
            let Some(index) = found else {
                return Ok(false);
            };
            rest.swap_remove(index);
        }
        Ok(self.lacks_order(sources[0], left, context)?
            || self.lacks_order(sources[1], right, context)?)
    }

    // Whether these values can be reduced in any order with the same result.
    fn is_symmetric(&mut self, given: &[Option<Values>]) -> Answer<bool> {
        let [Some(values), Some(body)] = given else {
            return Ok(false);
        };
        let &[Value::Object(body)] = body.as_slice() else {
            return Ok(false);
        };
        let function = match self.actual(body)? {
            Some(object) => self.objects[object].feature.ok_or(Stop::Unsupported)?,
            None => return Ok(false),
        };
        let text = |v: &Value| matches!(v, Value::Data(Literal::String(_)));
        Ok(match self.standard(function)?.map(|f| f.name) {
            Some("+") => !values.iter().any(text),
            Some("*") => !values.iter().any(|v| matches!(v, Value::Object(_))),
            Some("min" | "max" | "and" | "or" | "xor" | "&" | "|") => true,
            _ => false,
        })
    }

    pub(super) fn iterate(
        &mut self,
        h: Handle,
        op: &str,
        source: Values,
        body: Values,
    ) -> Answer<Values> {
        let mut result = Vec::new();
        let mut open = false;
        for value in source {
            if matches!(value, Value::Unknown(_)) {
                // What is known before and after it keeps its place.
                result.push(Value::Unknown(h));
                open = true;
                continue;
            }
            let answer = self.apply_body(h, &body, vec![vec![value.clone()]])?;
            if op == "collect" {
                self.budget.spend(answer.len())?;
                result.extend(answer);
                continue;
            }
            let answer = match answer.as_slice() {
                [Value::Data(Literal::Boolean(answer))] => *answer,
                [Value::Unknown(_) | Value::Object(_)] => {
                    result.push(Value::Unknown(h));
                    open = true;
                    continue;
                }
                _ => return Err(Stop::Unsupported),
            };
            match op {
                "select" | "reject" if answer == (op == "select") => result.push(value),
                // One value decides, whatever the open ones are.
                "exists" | "forAll" if answer == (op == "exists") => {
                    return Ok(vec![Value::Data(Literal::Boolean(answer))])
                }
                _ => (),
            }
        }
        Ok(match op {
            "exists" | "forAll" if open => vec![Value::Unknown(h)],
            "exists" | "forAll" => vec![Value::Data(Literal::Boolean(op == "forAll"))],
            _ => result,
        })
    }
}
