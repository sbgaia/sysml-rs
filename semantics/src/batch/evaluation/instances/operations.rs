//! Expressions and operators over the values of an instance. An operand that
//! the model leaves open never becomes false, zero or an empty sequence.
use super::super::quantity::{rounded, Magnitude};
use super::super::{complex, operators, short_circuit};
use super::*;

#[derive(Clone, Copy)]
enum Test {
    Known(bool),
    Open,
    /// No Boolean, such as the empty result of a division by zero.
    Undefined,
}

impl Evaluator<'_> {
    pub(super) fn eval(&mut self, h: Handle, context: Instance) -> Answer<Values> {
        self.budget.spend(1)?;
        self.noted(h, |e| e.nested(|e| e.expression(h, context)))
    }

    fn expression(&mut self, h: Handle, context: Instance) -> Answer<Values> {
        let b = self.batch;
        let kind = b.kind(h)?;
        if h.slot() >= b.details.len() {
            return Err(Stop::Unsupported);
        }
        match kind {
            Kind::NullExpression => Ok(Vec::new()),
            Kind::FeatureReferenceExpression => self.reference(h, context),
            Kind::InvocationExpression => self.invocation(h, context),
            Kind::ConstructorExpression => self.construct(h, context),
            Kind::MetadataAccessExpression => {
                let values = b.metadata_access(h, &mut self.budget)?;
                self.reflected(values)
            }
            Kind::Expression => Ok(vec![Value::Object(self.object(h, context, Vec::new())?)]),
            k if k.is_a(Kind::LiteralExpression) => {
                Ok(vec![Value::Data(b.literal(h, k, &mut self.budget)?)])
            }
            k if k.is_a(Kind::OperatorExpression) => self.operator(h, context),
            _ => Err(Stop::Unsupported),
        }
    }

    /// What model-level evaluation says about the elements of the model.
    pub(super) fn reflected(&mut self, values: Vec<Literal>) -> Answer<Values> {
        let mut result = Vec::with_capacity(values.len());
        for value in values {
            result.push(match value {
                Literal::Element(feature) => {
                    let owner = self.context(self.batch.structural_owner(feature))?;
                    Value::Object(self.object(feature, owner, Vec::new())?)
                }
                value => Value::Data(value),
            });
        }
        Ok(result)
    }

    fn reference(&mut self, h: Handle, context: Instance) -> Answer<Values> {
        let b = self.batch;
        if b.unresolved_reference(h)? {
            return Err(Stop::Unresolved(h));
        }
        let feature = b.feature_referent(h)?.ok_or(Stop::Unsupported)?;
        if b.structural_owner(feature) == Some(h) && b.kind(feature)?.is_a(Kind::Expression) {
            return self.eval(feature, context);
        }
        if b.conforms_to_self(feature)? {
            return Err(Stop::Unsupported);
        }
        self.read(feature, context)
    }

    // An operand written as a body runs only when it is needed.
    pub(super) fn delayed(&mut self, h: Handle, context: Instance) -> Answer<Values> {
        let values = self.eval(h, context)?;
        self.body_values(values)
    }

    fn body_values(&mut self, values: Values) -> Answer<Values> {
        if let [Value::Object(object)] = values.as_slice() {
            let body = self.objects[*object].feature.ok_or(Stop::Unsupported)?;
            if self.batch.kind(body)? == Kind::Expression {
                return self.result(*object);
            }
        }
        Ok(values)
    }

    fn operator(&mut self, h: Handle, context: Instance) -> Answer<Values> {
        let b = self.batch;
        let op = b.scalar_text(h, Field::Operator).ok_or(Stop::Unsupported)?;
        // The operand of the last two is the metadata of an element.
        let classification = match op {
            "istype" | "hastype" | "@" | "as" => Some(op),
            "meta" => Some("as"),
            "@@" => Some("@"),
            _ => None,
        };
        if let Some(op) = classification {
            let source = self.eval(b.first_argument(h)?, context)?;
            return self.classify(h, op, source);
        }
        let args = b.immediate_arguments(h)?;
        match (op, args.as_slice()) {
            (".", &[source]) => return self.chain(h, source, context),
            ("collect" | "select", &[source, body]) => {
                let source = self.eval(source, context)?;
                let body = self.eval(body, context)?;
                return self.iterate(h, op, source, body);
            }
            _ => (),
        }
        // An overriding declaration of the operator has its own meaning.
        let op = b.quantity_operator(h)?;
        match (op, args.as_slice()) {
            ("[", &[number, unit]) => self.bracket(h, number, unit, context),
            ("if", &[test, yes, no]) => {
                let test = self.eval(test, context)?;
                match Self::test(&test) {
                    Test::Known(true) => self.delayed(yes, context),
                    Test::Known(false) => self.delayed(no, context),
                    Test::Open => Ok(vec![Value::Unknown(h)]),
                    Test::Undefined => Err(Stop::NotEvaluable),
                }
            }
            ("??", &[first, second]) => {
                let first = self.eval(first, context)?;
                match first.as_slice() {
                    [] => self.delayed(second, context),
                    [Value::Unknown(_)] => Ok(vec![Value::Unknown(h)]),
                    _ => Ok(first),
                }
            }
            ("and" | "or" | "implies", &[first, second]) => {
                let first = self.eval(first, context)?;
                if let Some(answer) = Self::decided(op, &first) {
                    return Ok(answer);
                }
                let second = self.delayed(second, context)?;
                Self::logical(h, op, &first, &second)
            }
            ("not", &[operand]) => {
                let operand = self.eval(operand, context)?;
                match Self::test(&operand) {
                    Test::Known(value) => Ok(vec![Value::Data(Literal::Boolean(!value))]),
                    Test::Open => Ok(vec![Value::Unknown(h)]),
                    Test::Undefined => Err(Stop::NotEvaluable),
                }
            }
            (_, &[operand]) => {
                let operand = self.eval(operand, context)?;
                self.apply_operator(h, op, vec![operand])
            }
            (_, &[left, right]) => {
                let sources = [left, right];
                let left = self.eval(left, context)?;
                let right = self.eval(right, context)?;
                let unclear = match op {
                    "#" => self.lacks_place(sources[0], &left, &right, context)?,
                    "==" | "!=" => self.can_be_in_order(sources, &left, &right, context)?,
                    _ => false,
                };
                let values = self.apply_operator(h, op, vec![left, right])?;
                if unclear && !values.is_empty() {
                    return self.open(h, "depends on the order of values that have none");
                }
                Ok(values)
            }
            _ => Err(Stop::Unsupported),
        }
    }

    /// The same operators called as functions by their names.
    pub(super) fn named_condition(
        &mut self,
        h: Handle,
        op: &str,
        first: &[Value],
        second: Values,
    ) -> Answer<Values> {
        if let Some(answer) = Self::decided(op, first) {
            return Ok(answer);
        }
        let second = self.body_values(second)?;
        Self::logical(h, op, first, &second)
    }

    // The first operand can make the second one irrelevant.
    fn decided(op: &str, first: &[Value]) -> Option<Values> {
        let Test::Known(left) = Self::test(first) else {
            return None;
        };
        let answer = short_circuit(op, left)?;
        Some(vec![Value::Data(Literal::Boolean(answer))])
    }

    // Whether these are different members of a feature that is not ordered, or
    // what a path or a name reads from them. Then nothing says which of them is
    // the first (KerML 7.3.4.2).
    pub(super) fn lacks_order(
        &mut self,
        source: Handle,
        values: &[Value],
        context: Instance,
    ) -> Answer<bool> {
        let b = self.batch;
        let mut same = true;
        for pair in values.windows(2) {
            same &= match (&pair[0], &pair[1]) {
                (&Value::Object(x), &Value::Object(y)) => {
                    let (x, y) = (&self.objects[x], &self.objects[y]);
                    (x.feature, x.owner) == (y.feature, y.owner)
                }
                (x, y) => {
                    let (x, y) = (std::slice::from_ref(x), std::slice::from_ref(y));
                    self.sequences_equal(x, y)? == Some(true)
                }
            };
        }
        if same {
            return Ok(false);
        }
        // The first feature on the path that has several values.
        let path = b.named_path(source)?;
        let mut found = None;
        for end in 1..=path.links.len() {
            match self.place(&path.links[..end], context)? {
                Some(place) => found = Some(place),
                None => break,
            }
        }
        let Some((holder, field)) = found else {
            return match self.handed_on(source, context)? {
                Some(source) => self.nested(|e| e.lacks_order(source, values, context)),
                None => self.joins_unordered(source, context),
            };
        };
        if self.unordered.contains(&(holder, field)) {
            return Ok(true);
        }
        if self.supplied(holder, field).is_some() {
            return Ok(false);
        }
        // Its value can be such a feature too.
        if let Some(lacks) = self.value_lacks_order((holder, field), values)? {
            return Ok(lacks);
        }
        let roles = self.roles(field)?;
        if !roles.0.iter().any(|&role| b.flag(role, Field::IsOrdered)) {
            return Ok(true);
        }
        // Its values come from what is equated with it. One list is enough to say
        // which is the first.
        let equated = self.equated(holder, field)?;
        let mut lost = false;
        for place @ &(holder, field) in &equated.places {
            if self.unordered.contains(place) {
                lost = true;
            } else if self.supplied(holder, field).is_some() {
                return Ok(false);
            }
            if equated.follows.contains(place) {
                continue;
            }
            match self.value_lacks_order(*place, values)? {
                Some(false) => return Ok(false),
                Some(true) => lost = true,
                None => (),
            }
        }
        Ok(lost)
    }

    // The same for what its feature value reads. None if it has none.
    fn value_lacks_order(
        &mut self,
        (holder, field): super::equations::Place,
        values: &[Value],
    ) -> Answer<Option<bool>> {
        let b = self.batch;
        for &role in &self.roles(field)?.0 {
            if let Some(edge) = b.parameter_binding(role).map_err(binding_error)? {
                let value = b.value_of(edge)?;
                let context = self.scope(holder, value)?;
                return self
                    .nested(|e| e.lacks_order(value, values, context))
                    .map(Some);
            }
        }
        Ok(None)
    }

    // Whether nothing says which value has this position. In a list only the item
    // that has it counts: (9, u)#(1) is 9 in whatever order u is.
    fn lacks_place(
        &mut self,
        source: Handle,
        values: &[Value],
        position: &[Value],
        context: Instance,
    ) -> Answer<bool> {
        if let [Value::Data(Literal::Integer(position))] = position {
            let mut left = *position;
            for item in self.items(source)? {
                let own = self.eval(item, context)?;
                if left <= own.len() as i128 {
                    return self.lacks_order(item, &own, context);
                }
                left -= own.len() as i128;
            }
        }
        // The items of a collection are at their places, whatever its order is. Another
        // collection of the same things can have them at other ones.
        let object = |value: &Value| match *value {
            Value::Object(x) => Some(&self.objects[x]),
            _ => None,
        };
        let path = self.batch.named_path(source)?;
        let item = values.iter().find_map(|value| object(value)?.item);
        if let (Some((_, of)), Some(&last)) = (item.filter(|_| path.named), path.links.last()) {
            let owner = |value| object(value).map(|object| object.owner);
            if self.batch.redefines_role(of, last).map_err(binding_error)?
                && values.iter().all(|value| owner(value) == owner(&values[0]))
            {
                return Ok(false);
            }
        }
        self.lacks_order(source, values, context)
    }

    // Whether an item of the list, or an argument of a function that has a body, has
    // values in no order. The result can begin with any of them.
    fn joins_unordered(&mut self, source: Handle, context: Instance) -> Answer<bool> {
        let b = self.batch;
        let mut items = self.items(source)?;
        if b.kind(source)? == Kind::InvocationExpression {
            let function = b.invocation_function(source)?.ok_or(Stop::Unsupported)?;
            if self.standard(function)?.is_none() {
                items = b.immediate_arguments(source)?;
            }
        }
        for item in items {
            let own = self.eval(item, context)?;
            if self.nested(|e| e.lacks_order(item, &own, context))? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // The expressions between the commas. None if this is no list.
    pub(super) fn items(&self, source: Handle) -> Answer<Vec<Handle>> {
        let b = self.batch;
        let (mut items, mut todo) = (Vec::new(), vec![source]);
        while let Some(h) = todo.pop() {
            if b.scalar_text(h, Field::Operator) == Some(",") {
                todo.extend(b.immediate_arguments(h)?.into_iter().rev());
            } else if h != source {
                items.push(h);
            }
        }
        Ok(items)
    }

    // The operand whose values, in their order, the expression selects from, maps or
    // takes over.
    fn handed_on(&mut self, source: Handle, context: Instance) -> Answer<Option<Handle>> {
        let b = self.batch;
        let mut name = b.scalar_text(source, Field::Operator);
        if b.kind(source)? == Kind::InvocationExpression {
            if let Some(function) = b.invocation_function(source)? {
                name = self.standard(function)?.map(|f| f.name);
            }
        }
        let Some(name @ ("select" | "collect" | "reject" | "as" | "??" | "if")) = name else {
            return Ok(None);
        };
        let passed = match (name, b.immediate_arguments(source)?.as_slice()) {
            ("if", &[test, yes, no]) => match Self::test(&self.eval(test, context)?) {
                Test::Known(true) => yes,
                _ => no,
            },
            ("??", &[first, second]) if self.eval(first, context)?.is_empty() => second,
            (_, &[first, ..]) => first,
            _ => return Ok(None),
        };
        // An operand that is only read when it is needed is a body.
        let mut body = passed;
        if let Some(own) = b.feature_referent(passed)? {
            if b.structural_owner(own) == Some(passed) && b.kind(own)?.is_a(Kind::Expression) {
                body = own;
            }
        }
        if b.kind(body)? == Kind::Expression {
            return Ok(self.interface(body)?.expression);
        }
        Ok(Some(body))
    }

    fn test(values: &[Value]) -> Test {
        match values {
            [Value::Data(Literal::Boolean(value))] => Test::Known(*value),
            [Value::Unknown(_) | Value::Object(_)] => Test::Open,
            _ => Test::Undefined,
        }
    }

    // KerML declares operands of exactly one Boolean. One that is open or has
    // no value never counts as false, but the other can decide on its own.
    fn logical(h: Handle, op: &str, left: &[Value], right: &[Value]) -> Answer<Values> {
        use Test::{Known, Undefined};
        let value = match (op, Self::test(left), Self::test(right)) {
            ("and" | "&", Known(false), _) | ("and" | "&", _, Known(false)) => false,
            ("or" | "|", Known(true), _) | ("or" | "|", _, Known(true)) => true,
            ("implies", Known(false), _) | ("implies", _, Known(true)) => true,
            ("xor", Known(left), Known(right)) => left != right,
            (_, Known(_), Known(right)) => right,
            (_, Undefined, _) | (_, _, Undefined) => return Err(Stop::NotEvaluable),
            _ => return Ok(vec![Value::Unknown(h)]),
        };
        Ok(vec![Value::Data(Literal::Boolean(value))])
    }

    fn chain(&mut self, h: Handle, source: Handle, context: Instance) -> Answer<Values> {
        let values = self.eval(source, context)?;
        let items = self.unplaced(source, &values, context)?;
        let links = self.batch.dotted_path(h)?;
        // It can be open which of them it is, but not what all of them say.
        let mut said: Vec<Values> = Vec::new();
        let mut alike = true;
        for item in items {
            let next = self.follow_path(vec![item], &links)?;
            alike = alike
                && match said.last() {
                    Some(last) => self.sequences_equal(last, &next)? == Some(true),
                    None => true,
                };
            said.push(next);
        }
        match said.pop() {
            Some(value) if alike => Ok(value),
            _ => self.follow_path(values, &links),
        }
    }

    // The members that can be at a position that is only open because they have no
    // order, such as wheels#(1).
    fn unplaced(&mut self, source: Handle, value: &Values, context: Instance) -> Answer<Values> {
        let b = self.batch;
        let position = b.kind(source)?.is_a(Kind::OperatorExpression)
            && b.scalar_text(source, Field::Operator) == Some("#");
        if !position || !matches!(value[..], [Value::Unknown(_)]) {
            return Ok(Vec::new());
        }
        let &[list, index] = b.immediate_arguments(source)?.as_slice() else {
            return Ok(Vec::new());
        };
        let items = self.eval(list, context)?;
        let index = self.eval(index, context)?;
        let at = self.apply_operator(source, "#", vec![items.clone(), index])?;
        Ok(if matches!(at[..], [Value::Object(_)]) {
            items
        } else {
            Vec::new()
        })
    }

    // A quantity of dimension one is a number once it takes part in an
    // operation. Its own unit no longer matters.
    pub(super) fn operand(&self, values: Values) -> Answer<Option<Value>> {
        let Some(value) = one(values) else {
            return Ok(None);
        };
        Ok(Some(match value {
            Value::Quantity(q) => match q.ratio() {
                Some(number) => Value::Data(number.clone()),
                None => Value::Quantity(q),
            },
            other => other,
        }))
    }

    pub(super) fn apply_operator(
        &mut self,
        h: Handle,
        op: &str,
        mut args: Vec<Values>,
    ) -> Answer<Values> {
        let right = if args.len() == 2 { args.pop() } else { None };
        let left = args.pop().ok_or(Stop::Unsupported)?;
        // Two declared kinds of one dimension, such as torque and energy or
        // an angle and a ratio, have no sum and no order.
        if matches!(
            op,
            "+" | "-" | "==" | "!=" | "<" | ">" | "<=" | ">=" | "min" | "max"
        ) && Self::measured(&left)
            && right.as_deref().is_some_and(Self::measured)
            && self.batch.quantity_issue(h)? == Some(QuantityIssue::Kind)
        {
            return Err(QuantityIssue::Kind.into());
        }
        self.check_cycle(op, &left, right.as_deref().unwrap_or_default())?;
        match (op, right) {
            (",", Some(right)) => {
                self.budget.spend(right.len())?;
                Ok([left, right].concat())
            }
            ("#", Some(index)) => self.index(h, left, index),
            ("==" | "!=" | "===" | "!==", Some(right)) => {
                let equal = self.sequences_equal(&left, &right)?;
                Ok(vec![equal.map_or(Value::Unknown(h), |equal| {
                    Value::Data(Literal::Boolean(equal != op.starts_with('!')))
                })])
            }
            ("+", None) if self.is_vector(&left)? => Ok(left),
            ("-", None) if self.is_vector(&left)? => {
                let factor = vec![Value::Data(Literal::Integer(-1))];
                self.apply_operator(h, "*", vec![factor, left])
            }
            ("&" | "|" | "xor", Some(right)) => Self::logical(h, op, &left, &right),
            ("+" | "-", None) => self.negated(h, op, left),
            (_, Some(right)) => {
                if let Some(values) = self.vector_arithmetic(h, op, &left, &right)? {
                    return Ok(values);
                }
                let measured = Self::measured(&left) || Self::measured(&right);
                let (Some(left), Some(right)) = (self.operand(left)?, self.operand(right)?) else {
                    return Ok(vec![Value::Unknown(h)]);
                };
                let values = self.arithmetic(h, op, left, right)?;
                Ok(Self::ratios(values, measured))
            }
            _ => Err(Stop::Unsupported),
        }
    }

    /// An angle is a plain number later on, which has lost its scale.
    pub(super) fn check_cycle(&self, op: &str, a: &[Value], b: &[Value]) -> Answer<()> {
        let mut operands = Vec::new();
        for values in [a, b] {
            if let [Value::Quantity(q)] = values {
                operands.push(q);
            }
        }
        match Magnitude::leaves_cycle(op, &operands) {
            true => Err(Stop::Quantity(QuantityError::NoConversion)),
            false => Ok(()),
        }
    }

    fn measured(values: &[Value]) -> bool {
        matches!(values, [Value::Quantity(_)])
    }

    // A number computed from quantities is a quantity of dimension one.
    fn ratios(mut values: Values, measured: bool) -> Values {
        if let ([Value::Data(number)], true) = (values.as_mut_slice(), measured) {
            if complex::is_number(number) {
                let number = std::mem::replace(number, Literal::Integer(0));
                return vec![Value::Quantity(Magnitude::of_dimension_one(number))];
            }
        }
        values
    }

    fn negated(&mut self, h: Handle, op: &str, operand: Values) -> Answer<Values> {
        let measured = Self::measured(&operand);
        Ok(match self.operand(operand)? {
            Some(Value::Data(number)) => {
                let values = operators::unary(op, vec![number], &mut self.budget)?;
                Self::ratios(self.data(h, values), measured)
            }
            Some(Value::Quantity(q)) => {
                let q = q.unary(op, &mut self.budget);
                vec![Value::Quantity(q.map_err(Self::quantity_stop)?)]
            }
            Some(Value::Zero) => vec![Value::Zero],
            _ => vec![Value::Unknown(h)],
        })
    }

    // Scalar operators return the expression itself for an unusable operand.
    fn data(&self, h: Handle, values: Vec<Literal>) -> Values {
        let convert = |value| match value {
            Literal::Element(_) => Value::Unknown(h),
            other => Value::Data(other),
        };
        values.into_iter().map(convert).collect()
    }

    pub(super) fn arithmetic(
        &mut self,
        h: Handle,
        op: &str,
        left: Value,
        right: Value,
    ) -> Answer<Values> {
        use Value::{Data, Object, Quantity, Unknown, Zero};
        let compares = matches!(op, "<" | "<=" | ">" | ">=" | "min" | "max");
        let zero = || Literal::Integer(0);
        let (left, right) = match (left, right) {
            (Unknown(_) | Object(_), _) | (_, Unknown(_) | Object(_)) => {
                return Ok(vec![Unknown(h)])
            }
            (Data(a), Data(b)) => {
                let both = |test: fn(&Literal) -> bool| test(&a) && test(&b);
                let complex = complex::is_complex(&a) || complex::is_complex(&b);
                if complex
                    || matches!(op, "+" | "-" | "*" | "/" | "%" | "^" | "**")
                        && both(operators::finite)
                {
                    let number = rounded(op, &a, &b, &mut self.budget);
                    return Ok(vec![Data(number.map_err(Self::quantity_stop)?)]);
                }
                let open = compares && !matches!(op, "min" | "max");
                if open && self.settle(operators::same(&a, &b)).is_none() {
                    return Ok(vec![Unknown(h)]);
                }
                let values = operators::binary(h, op, vec![a], vec![b], &mut self.budget)?;
                return Ok(self.data(h, values));
            }
            // No quantity was added, so the other operand keeps its unit.
            (a, Zero) if matches!(op, "+" | "-") => return Ok(vec![a]),
            (Zero, b) if op == "+" => return Ok(vec![b]),
            (Zero, b) if op == "-" => return self.negated(h, "-", vec![b]),
            (Zero, _) | (_, Zero) if op == "*" => return Ok(vec![Zero]),
            (Zero, Quantity(b)) if compares => (b.zero(), b),
            (Quantity(a), Zero) if compares => {
                let b = a.zero();
                (a, b)
            }
            (Zero, b) => return self.arithmetic(h, op, Data(zero()), b),
            (a, Zero) => return self.arithmetic(h, op, a, Data(zero())),
            (Quantity(a), Quantity(b)) => (a, b),
            (Quantity(a), Data(b)) if !compares => (a, Magnitude::scalar(b)),
            (Data(a), Quantity(b)) if !compares => (Magnitude::scalar(a), b),
            // A number has no unit to compare with a mass or a length.
            _ => return Err(QuantityIssue::Dimension.into()),
        };
        if !left.is_numeric() || !right.is_numeric() {
            return Err(Stop::NotEvaluable);
        }
        let complex = complex::is_complex(&left.number) || complex::is_complex(&right.number);
        if complex && (compares || op == "%") {
            return Err(Stop::NotEvaluable);
        }
        if op == "%" {
            let result = left.remainder(&right, &mut self.budget);
            let result = result.map_err(Self::quantity_stop)?;
            return Ok(vec![Quantity(result)]);
        }
        if matches!(op, "min" | "max") {
            let result = left.extremum(op, right).map_err(Self::quantity_stop)?;
            return Ok(vec![Quantity(result)]);
        }
        if compares {
            let order = left.order(&right);
            let order = self.settle(order.map_err(Self::quantity_stop)?);
            let holds = order.and_then(|order| operators::holds_for(op, order));
            return Ok(vec![
                holds.map_or(Unknown(h), |holds| Data(Literal::Boolean(holds)))
            ]);
        }
        Ok(vec![Quantity(self.combine(op, left, right)?)])
    }

    pub(super) fn combine(&mut self, op: &str, a: Magnitude, b: Magnitude) -> Answer<Magnitude> {
        a.combine(op, b, self.strict, &mut self.budget)
            .map_err(Self::quantity_stop)
    }

    pub(super) fn index(&mut self, h: Handle, mut source: Values, index: Values) -> Answer<Values> {
        if let [Value::Object(object)] = source.as_slice() {
            let feature = self.objects[*object].feature.ok_or(Stop::Unsupported)?;
            if self.is_collection(feature, "Array")? {
                return self.array_index(h, *object, index);
            }
            if let Some(elements) = self.collection_elements(feature)? {
                source = self.follow(source, elements)?;
            }
        }
        let index = match self.operand(index)? {
            Some(Value::Data(index)) => index,
            Some(Value::Unknown(_) | Value::Object(_)) => return Ok(vec![Value::Unknown(h)]),
            _ => return Err(Stop::NotEvaluable),
        };
        let position = match index {
            Literal::Integer(i) => usize::try_from(i).ok().and_then(|i| i.checked_sub(1)),
            Literal::BigInteger(_) => None,
            _ => return Err(Stop::NotEvaluable),
        };
        // An open operand can contribute any number of values, after those before it.
        let open = source.iter().position(|v| matches!(v, Value::Unknown(_)));
        if open.is_some_and(|open| position.is_none_or(|at| at >= open)) {
            return Ok(vec![Value::Unknown(h)]);
        }
        Ok(match position {
            Some(at) if at < source.len() => vec![source.swap_remove(at)],
            _ => Vec::new(),
        })
    }

    fn is_collection(&self, feature: Handle, name: &str) -> Answer<bool> {
        self.is_typed(feature, &["Collections", name])
    }

    fn collection_elements(&self, feature: Handle) -> Answer<Option<Handle>> {
        if !self.is_collection(feature, "OrderedCollection")? {
            return Ok(None);
        }
        Ok(self
            .batch
            .standard_target(&["Collections", "Collection", "elements"])?)
    }

    // Ordered collections are equal if their elements are (KerML 9.4.15). That
    // of two arrays says nothing about their dimensions.
    fn lists_equal(&mut self, a: Instance, b: Instance) -> Answer<Option<Option<bool>>> {
        let mut found = Vec::with_capacity(2);
        for object in [a, b] {
            let feature = self.objects[object].feature.ok_or(Stop::Unsupported)?;
            let elements = match self.is_collection(feature, "Array")? {
                true => None,
                false => self.collection_elements(feature)?,
            };
            let Some(elements) = elements else {
                return Ok(None);
            };
            found.push(self.follow(vec![Value::Object(object)], elements)?);
        }
        self.nested(|e| e.sequences_equal(&found[0], &found[1]))
            .map(Some)
    }

    pub(super) fn sequences_equal(&mut self, a: &[Value], b: &[Value]) -> Answer<Option<bool>> {
        if a.iter().chain(b).any(|v| matches!(v, Value::Unknown(_))) {
            return Ok(None);
        }
        if a.len() != b.len() {
            return Ok(Some(false));
        }
        self.budget.spend(a.len())?;
        let mut result = Some(true);
        for (x, y) in a.iter().zip(b) {
            match self.values_equal(x, y)? {
                Some(true) => (),
                Some(false) => return Ok(Some(false)),
                None => result = None,
            }
        }
        Ok(result)
    }

    // KerML 8.4.4.6.2. Whether the ends of a binding can have a common value.
    pub(super) fn can_be_equal(
        &mut self,
        paths: &[Vec<Handle>; 2],
        context: Instance,
    ) -> Answer<bool> {
        let mut ends = [Vec::new(), Vec::new()];
        for (end, links) in ends.iter_mut().zip(paths) {
            *end = self.along(links, context)?;
            if matches!(end[..], [] | [Value::Unknown(_) | Value::Object(_), ..]) {
                return Ok(true);
            }
        }
        let mut found = false;
        for a in &ends[0] {
            for b in &ends[1] {
                found |= self.values_equal(a, b)? != Some(false);
            }
        }
        Ok(found)
    }

    fn values_equal(&mut self, a: &Value, b: &Value) -> Answer<Option<bool>> {
        if let (Value::Object(x), Value::Object(y)) = (a, b) {
            if self.same_object(*x, *y) {
                return Ok(Some(true));
            }
            if let Some(answer) = self.vectors_equal(a, b)? {
                return Ok(answer);
            }
            if let Some(answer) = self.frames_equal(*x, *y)? {
                return Ok(answer);
            }
            if let Some(answer) = self.lists_equal(*x, *y)? {
                return Ok(answer);
            }
            let (x, y) = (&self.objects[*x], &self.objects[*y]);
            let known = |object: &Object| -> Answer<bool> {
                let feature = object.feature.ok_or(Stop::Unsupported)?;
                Ok(object.constructed || self.batch.enumerated(feature)?)
            };
            // Two data values with equal features are the same value.
            let data = |object: &Object| -> Answer<bool> {
                let feature = object.feature.ok_or(Stop::Unsupported)?;
                let Some(call) = self.batch.constructor_of(feature)? else {
                    return Ok(false);
                };
                let ty = self.batch.instantiated_type(call)?;
                Ok(self
                    .batch
                    .kind(ty.ok_or(Stop::Unresolved(call))?)?
                    .is_a(Kind::DataType))
            };
            let distinct = known(x)? && known(y)? && !(data(x)? && data(y)?);
            return Ok(distinct.then_some(false));
        }
        let pair = (
            self.operand(vec![a.clone()])?,
            self.operand(vec![b.clone()])?,
        );
        let equal = match pair {
            (Some(Value::Data(x)), Some(Value::Data(y))) => operators::same(&x, &y),
            (Some(Value::Quantity(x)), Some(Value::Quantity(y)))
                if complex::is_complex(&x.number) || complex::is_complex(&y.number) =>
            {
                x.comparable(&y).map_err(Self::quantity_stop)?;
                operators::same(&x.number, &y.number)
            }
            (Some(Value::Quantity(x)), Some(Value::Quantity(y))) => {
                let order = x.order(&y);
                order.map_err(Self::quantity_stop)?.map(|o| o.is_eq())
            }
            (Some(Value::Zero), Some(Value::Zero)) => Some(true),
            (Some(Value::Zero), Some(Value::Quantity(q)))
            | (Some(Value::Quantity(q)), Some(Value::Zero)) => {
                operators::same(&q.number, &Literal::Integer(0))
            }
            (Some(Value::Zero), Some(Value::Data(n)))
            | (Some(Value::Data(n)), Some(Value::Zero)) => {
                operators::same(&n, &Literal::Integer(0))
            }
            (Some(Value::Quantity(_)), Some(Value::Data(_)))
            | (Some(Value::Data(_)), Some(Value::Quantity(_))) => {
                return Err(QuantityIssue::Dimension.into())
            }
            _ => return Ok(None),
        };
        Ok(self.settle(equal))
    }

    // Remember that a comparison is too close, as the reason for an open answer.
    fn settle<T>(&mut self, answer: Option<T>) -> Option<T> {
        self.close |= answer.is_none();
        answer
    }

    pub(super) fn same_object(&self, mut a: Instance, mut b: Instance) -> bool {
        let actual = |object: Instance| {
            let source = &self.objects[object];
            source.same.or(source.usage).unwrap_or(object)
        };
        (a, b) = (actual(a), actual(b));
        while a != b {
            let (x, y) = (&self.objects[a], &self.objects[b]);
            // An item is the same whatever redefines the feature that names it.
            let named = |item: Option<(Handle, Handle)>| item.map(|(value, _)| value);
            if x.feature != y.feature && (x.item.is_none() || named(x.item) != named(y.item))
                || x.index != y.index
                || x.constructed
                || !x.fields.is_empty()
                || !y.fields.is_empty()
            {
                return false;
            }
            (a, b) = (actual(x.owner), actual(y.owner));
        }
        true
    }

    // The type of the test, or one that the value can have, is unresolved.
    fn undecided_class(&mut self, h: Handle) -> Values {
        self.lost.get_or_insert(h);
        vec![Value::Unknown(h)]
    }

    fn classify(&mut self, h: Handle, op: &str, source: Values) -> Answer<Values> {
        let b = self.batch;
        let ty = match b.classification_type(h) {
            Err(Error::Pending) => return Ok(self.undecided_class(h)),
            ty => ty?,
        };
        let any = op == "@";
        let mut kept = Vec::new();
        let (mut open, mut lost) = (false, false);
        for value in source {
            self.budget.spend(1)?;
            let answer = match &value {
                Value::Unknown(_) => Ok(None),
                Value::Object(object) => {
                    let mut subjects = Vec::new();
                    for name in [&[*object], &*self.other_names(*object)?].concat() {
                        let feature = self.objects[name].feature.ok_or(Stop::Unsupported)?;
                        subjects.extend(b.declaration_of(&Literal::Element(feature))?);
                    }
                    b.is_instance(&subjects, ty, op == "hastype")
                }
                Value::Data(data) if op == "as" && b.accepts_quantity(ty, None)? => Ok(Some(true)),
                Value::Data(data) => b.tested(data, ty, op == "hastype"),
                Value::Quantity(q) if op == "as" => b.accepts_quantity(ty, Some(q)).map(Some),
                Value::Quantity(_) => Ok(None),
                Value::Zero => Ok(Some(op == "as")),
            };
            match answer {
                Ok(Some(matches)) if op == "as" => kept.extend(matches.then_some(value)),
                Ok(Some(matches)) if matches == any => {
                    return Ok(vec![Value::Data(Literal::Boolean(any))])
                }
                Ok(Some(_)) => (),
                Ok(None) => {
                    open = true;
                    if let Value::Object(object) = value {
                        let why = match op {
                            "hastype" => "can be of a more specific type than the declared one",
                            _ => "has no declaration that decides whether it is of this type",
                        };
                        self.open(self.objects[object].feature.unwrap_or(h), why)?;
                    }
                }
                Err(Stop::Error(Error::Pending)) => lost = true,
                Err(stop) => return Err(stop),
            }
        }
        if lost {
            return Ok(self.undecided_class(h));
        }
        if open {
            return Ok(vec![Value::Unknown(h)]);
        }
        if op != "as" {
            kept.push(Value::Data(Literal::Boolean(!any)));
        }
        Ok(kept)
    }
}
