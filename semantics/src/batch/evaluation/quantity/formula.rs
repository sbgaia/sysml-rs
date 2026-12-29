//! Combine evidence for scalar operators independently of whether a value
//! can be evaluated. Only the operator being checked can report an issue.
use super::super::calls::Operands;
use super::dimension::{agree, evidence, Dimension, Quantity};
use super::facts::QuantityFacts;
use super::{Answer, Batch, Budget, Error, Field, Handle, Kind, Literal, Result, Stop, UnitPower};
use std::collections::{HashMap, HashSet};

/// A scalar compatibility problem found in a quantity formula.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum QuantityIssue {
    Dimension,
    Kind,
    Role,
    UnknownDimension,
    UnknownRole,
}

type Outcome = std::result::Result<Quantity, QuantityIssue>;

impl Quantity {
    pub(super) fn compatible(&self, rhs: &Self) -> std::result::Result<(), QuantityIssue> {
        if let (Some(a), Some(b)) = (&self.dimension, &rhs.dimension) {
            a.agree(b)?;
        }
        if let (Some(a), Some(b)) = (self.kind, rhs.kind) {
            if a != b {
                return Err(QuantityIssue::Kind);
            }
        }
        if self.dimension.is_none() || rhs.dimension.is_none() {
            return Err(QuantityIssue::UnknownDimension);
        }
        Ok(())
    }

    pub(super) fn compare(&self, rhs: &Self) -> std::result::Result<(), QuantityIssue> {
        self.compatible(rhs)?;
        match (self.bound, rhs.bound) {
            (Some(a), Some(b)) if a == b => Ok(()),
            (Some(_), Some(_)) => Err(QuantityIssue::Role),
            _ => Err(QuantityIssue::UnknownRole),
        }
    }

    pub(super) fn sum(mut self, op: &str, mut rhs: Self) -> Outcome {
        if self.bound == Some(false) && rhs.bound == Some(true) {
            std::mem::swap(&mut self, &mut rhs);
        }
        match (self.bound, rhs.bound) {
            (Some(true), Some(true)) => {
                if op == "+" {
                    return Err(QuantityIssue::Role);
                }
                self.compatible(&rhs)?;
                self.bound = Some(false);
                self.kind = self.difference.take();
            }
            (Some(true), Some(false)) => {
                // Shifting a point by a difference preserves the point's kind.
                if self.difference.is_some() && self.difference == rhs.kind {
                    rhs.kind = self.kind;
                }
                self.compatible(&rhs)?;
            }
            _ => {
                self.compatible(&rhs)?;
                if self.bound == rhs.bound {
                    self.kind = self.kind.or(rhs.kind);
                }
                if rhs.bound.is_none() {
                    self.bound = None;
                }
            }
        }
        Ok(self)
    }
}

pub(super) const DEPTH: u8 = 32;

// Product bindings can form a shared graph. The inferred dimension depends
// on the depth remaining and on which binding is being checked.
struct Formula<'a> {
    batch: &'a Batch,
    checked: Handle,
    /// Only validation keeps facts across formulas.
    facts: Option<&'a QuantityFacts<'a>>,
    active: HashSet<Handle>,
    dimensions: HashMap<(Handle, u8), Option<Dimension>>,
    numbers: HashMap<Handle, bool>,
}

pub(super) fn derives_dimension(operator: &str) -> bool {
    matches!(operator, "*" | "/" | "^" | "**")
}

impl Batch {
    fn powered_dimension(&self, dimension: Dimension, exponent: Handle) -> Answer<Dimension> {
        let exponent = self.quantity_number(exponent, &mut Budget(1 << 20))?;
        dimension.power(UnitPower::read(&exponent)?)
    }

    pub(in crate::batch) fn quantity_issue(
        &self,
        expression: Handle,
    ) -> Result<Option<QuantityIssue>> {
        Ok(evidence(self.formula(expression).check())?.flatten())
    }

    // The feature that a name or a path ends at.
    fn quantity_path_end(&self, expr: Handle) -> Answer<Option<Handle>> {
        match self.kind(expr)? {
            Kind::FeatureReferenceExpression => self.quantity_referent(expr).map(Some),
            Kind::FeatureChainExpression => {
                let path = self.feature_referent(expr)?.ok_or(Error::Pending)?;
                Ok(Some(self.feature_target(path)?.ok_or(Error::Pending)?))
            }
            _ => Ok(None),
        }
    }

    fn formula(&self, checked: Handle) -> Formula<'_> {
        Formula {
            batch: self,
            checked,
            facts: None,
            active: HashSet::new(),
            dimensions: HashMap::new(),
            numbers: HashMap::new(),
        }
    }

    pub(super) fn quantity_call(
        &self,
        h: Handle,
        target: Handle,
    ) -> Result<Option<(&str, Operands)>> {
        let op = self.name(target)?;
        if self.standard_target(&["QuantityCalculations", op])? != Some(target) {
            return Ok(None);
        }
        let args = self.call_operands(h, target)?.ok_or(Error::Unsupported)?;
        Ok(Some((op, args)))
    }

    fn quantity_operation(&self, expr: Handle) -> Answer<(&str, Handle, Option<Handle>)> {
        if self.kind(expr)? != Kind::InvocationExpression {
            let op = self.quantity_operator(expr)?;
            return match *self.immediate_arguments(expr)?.as_slice() {
                [a] => Ok((op, a, None)),
                [a, b] => Ok((op, a, Some(b))),
                _ => Err(Stop::Unsupported),
            };
        }
        let target = self.instantiated_type(expr)?.ok_or(Error::Pending)?;
        let (op, args) = self.quantity_call(expr, target)?.ok_or(Stop::Unsupported)?;
        match args.values.as_slice() {
            [Some(a)] => Ok((op, *a, None)),
            [Some(a), b] => Ok((op, *a, *b)),
            _ => Err(Stop::Unsupported),
        }
    }

    pub(in crate::batch::evaluation) fn quantity_operator(
        &self,
        expression: Handle,
    ) -> Answer<&str> {
        if expression.slot() >= self.details.len()
            || !matches!(
                self.kind(expression)?,
                Kind::OperatorExpression | Kind::IndexExpression
            )
        {
            return Err(Stop::Unsupported);
        }
        let op = self
            .scalar_text(expression, Field::Operator)
            .ok_or(Stop::Unsupported)?;
        let package = if op == "[" {
            "BaseFunctions"
        } else {
            super::super::immediate_package(op).ok_or(Stop::Unsupported)?
        };
        let function = self.operator_function(op)?.ok_or(Stop::Unsupported)?;
        if self.standard_target(&[package, op])? != Some(function) {
            return Err(Stop::Unsupported);
        }
        Ok(op)
    }

    // A product or power of units, by its operator or by the name of the
    // function in MeasurementRefCalculations.
    pub(in crate::batch::evaluation) fn unit_operation(
        &self,
        h: Handle,
    ) -> Answer<Option<(&str, [Handle; 2])>> {
        if self.kind(h)? == Kind::OperatorExpression {
            return Ok(Some((self.quantity_operator(h)?, self.quantity_pair(h)?)));
        }
        if self.kind(h)? != Kind::InvocationExpression {
            return Ok(None);
        }
        let Some(function) = self.invocation_function(h)? else {
            return Ok(None);
        };
        let op = self.name(function)?;
        if !matches!(op, "*" | "/" | "^" | "**")
            || self.standard_target(&["MeasurementRefCalculations", op])? != Some(function)
        {
            return Ok(None);
        }
        let operands = self.call_operands(h, function)?.ok_or(Stop::Unsupported)?;
        match operands.values.as_slice() {
            &[Some(left), Some(right)] => Ok(Some((op, [left, right]))),
            _ => Err(Stop::Unsupported),
        }
    }

    pub(super) fn bound_quantity_value(&self, feature: Handle) -> Answer<Handle> {
        for &id in self.children(feature)? {
            if self.kind(id)? == Kind::FeatureValue
                && !self.flag(id, Field::IsDefault)
                && !self.flag(id, Field::IsInitial)
            {
                return self.value_of(id);
            }
        }
        Err(Stop::Unsupported)
    }

    pub(super) fn unit_expression(&self, expression: Handle, depth: u8) -> Answer<Quantity> {
        self.bound_unit_expression(expression, depth, &Default::default())
    }

    pub(super) fn bound_unit_expression(
        &self,
        expression: Handle,
        depth: u8,
        bindings: &super::UnitBindings,
    ) -> Answer<Quantity> {
        self.unit_expression_with(expression, depth, bindings, &|h| self.measurement(h))
    }

    // The caller can already know the measurement of a named unit.
    pub(super) fn unit_expression_with(
        &self,
        expression: Handle,
        depth: u8,
        bindings: &super::UnitBindings,
        measure: &impl Fn(Handle) -> Answer<Quantity>,
    ) -> Answer<Quantity> {
        let expression = bindings
            .factors
            .get(&expression)
            .copied()
            .unwrap_or(expression);
        if self.kind(expression)? == Kind::FeatureReferenceExpression {
            return measure(self.quantity_referent(expression)?);
        }
        if self.unit_one(expression)? {
            return Ok(Quantity::free(Dimension::default()));
        }
        // The argument of a calculation can name the unit itself.
        if !self.kind(expression)?.is_a(Kind::Expression) {
            return measure(expression);
        }
        let next = depth.checked_sub(1).ok_or(Stop::Unsupported)?;
        let (op, [a, b]) = self.unit_operation(expression)?.ok_or(Stop::Unsupported)?;
        let left = self
            .unit_expression_with(a, next, bindings, measure)?
            .free_dimension()?;
        let dimension = match op {
            "*" | "/" => left.product(
                op,
                self.unit_expression_with(b, next, bindings, measure)?
                    .free_dimension()?,
            )?,
            "^" | "**" => left.power(bindings.exponent(self, b, &mut Budget(1 << 20))?)?,
            _ => return Err(Stop::Unsupported),
        };
        Ok(Quantity::free(dimension))
    }
}

impl Batch {
    // The number one in a unit such as 1/h.
    pub(super) fn unit_one(&self, factor: Handle) -> Answer<bool> {
        Ok(self.kind(factor)? == Kind::LiteralInteger
            && self.literal(factor, Kind::LiteralInteger, &mut Budget(1))? == Literal::Integer(1))
    }
}

// Earlier entry points. Each call reads its facts anew. A pass over many
// formulas should keep one QuantityFacts instead.
impl Batch {
    #[doc(hidden)]
    pub fn validate_quantity(&self, expression: Handle) -> Result<Option<QuantityIssue>> {
        QuantityFacts::new(self).validate_quantity(expression)
    }

    #[doc(hidden)]
    pub fn number_beside_quantity(&self, expression: Handle) -> Result<Option<Handle>> {
        QuantityFacts::new(self).number_beside_quantity(expression)
    }

    #[doc(hidden)]
    pub fn quantity_with_second_unit(&self, expression: Handle) -> Result<Option<Handle>> {
        QuantityFacts::new(self).quantity_with_second_unit(expression)
    }
}

impl QuantityFacts<'_> {
    fn formula(&self, checked: Handle) -> Formula<'_> {
        Formula {
            facts: Some(self),
            ..self.batch.formula(checked)
        }
    }

    pub fn validate_quantity(&self, expression: Handle) -> Result<Option<QuantityIssue>> {
        Ok(evidence(self.formula(expression).check())?.flatten())
    }

    /// The operand of a sum or difference that is a plain number while the
    /// other one is a quantity of a known dimension.
    pub fn number_beside_quantity(&self, expression: Handle) -> Result<Option<Handle>> {
        let operation = self.batch.quantity_operation(expression);
        let Some((op, a, Some(b))) = evidence(operation)? else {
            return Ok(None);
        };
        if !matches!(op, "+" | "-") {
            return Ok(None);
        }
        let mut formula = self.formula(expression);
        for (number, other) in [(a, b), (b, a)] {
            if formula.has_unit(other)?
                && evidence(formula.plain_number(number, DEPTH))? == Some(true)
            {
                return Ok(Some(number));
            }
        }
        Ok(None)
    }

    /// The operand of a bracket with a unit that is a quantity of a known
    /// dimension already. A bracket takes a number.
    pub fn quantity_with_second_unit(&self, expression: Handle) -> Result<Option<Handle>> {
        let operation = self.batch.quantity_operation(expression);
        let Some(("[", a, Some(unit))) = evidence(operation)? else {
            return Ok(None);
        };
        let known = self.formula(expression).has_unit(a)?
            && evidence(self.unit_expression(unit))?.is_some();
        Ok(known.then_some(a))
    }
}

impl<'a> Formula<'a> {
    fn scalar_quantity(&self, feature: Handle) -> Answer<Quantity> {
        match self.facts {
            Some(facts) => facts.scalar_quantity(feature),
            None => self.batch.scalar_quantity(feature),
        }
    }

    fn unit_expression(&self, expression: Handle) -> Answer<Quantity> {
        match self.facts {
            Some(facts) => facts.unit_expression(expression),
            None => self.batch.unit_expression(expression, DEPTH),
        }
    }

    // What the feature that has the checked expression as its value declares.
    fn constraint(&self) -> Answer<Quantity> {
        let b = self.batch;
        let rel = b
            .owning_relationship(self.checked)
            .ok_or(Stop::Unsupported)?;
        if b.kind(rel)? != Kind::FeatureValue {
            return Err(Stop::Unsupported);
        }
        let feature = b.owning_related_element(rel).ok_or(Stop::Unsupported)?;
        if !b.kind(feature)?.is_a(Kind::Feature) {
            return Err(Stop::Unsupported);
        }
        // Inferred dimensions depend on the way to them, so start again.
        let mut formula = Formula {
            facts: self.facts,
            ..b.formula(self.checked)
        };
        formula.declared(feature, DEPTH)
    }

    // KerML 7.4.9.2. Only the chosen expression supplies a value.
    // Calculating the test can itself check quantities. Only validation
    // starts that calculation, never a check inside the evaluator.
    fn operation_of(&self, expr: Handle) -> Answer<(&'a str, Handle, Option<Handle>)> {
        let b = self.batch;
        if self.facts.is_none() || b.scalar_text(expr, Field::Operator) != Some("if") {
            return b.quantity_operation(expr);
        }
        let op = b.quantity_operator(expr)?;
        let [test, yes, no] = *b.immediate_arguments(expr)?.as_slice() else {
            return Err(Stop::Unsupported);
        };
        let branch = b.quantity_referent(if b.fixed_test(test)? { yes } else { no })?;
        if !b.kind(branch)?.is_a(Kind::Expression) {
            return Err(Stop::Unsupported);
        }
        Ok((op, self.selected_expression(branch)?, None))
    }

    // An untyped branch can name a fixed product. Check the product
    // itself, just as when it is written directly in the branch.
    fn selected_expression(&self, branch: Handle) -> Answer<Handle> {
        let b = self.batch;
        let Some(feature) = b.quantity_path_end(branch)? else {
            return Ok(branch);
        };
        if !self.inferred_type(feature)? || b.has_unknown_general(feature)? {
            return Ok(branch);
        }
        let Some(value) = evidence(b.bound_quantity_value(feature))? else {
            return Ok(branch);
        };
        if value != self.checked
            && evidence(b.quantity_operator(value))?.is_some_and(derives_dimension)
        {
            return Ok(value);
        }
        Ok(branch)
    }

    fn check(&mut self) -> Answer<Option<QuantityIssue>> {
        let (op, a, other) = self.operation_of(self.checked)?;
        if matches!(op, "==" | "!=" | "<" | ">" | "<=" | ">=") {
            let left = self.operand(a, DEPTH)?;
            let right = self.operand(other.ok_or(Stop::Unsupported)?, DEPTH)?;
            return Ok(left.compare(&right).err());
        }
        let result = match self.operation(op, a, other, DEPTH)? {
            Err(issue) => return Ok(Some(issue)),
            Ok(value) => value,
        };
        let expected = self.constraint()?;
        // The formula can itself specify the dimension of a generic scalar.
        if expected.dimension.is_none() && derives_dimension(op) {
            return Ok(None);
        }
        Ok(expected.compatible(&result).err())
    }

    fn operation(
        &mut self,
        op: &str,
        a: Handle,
        other: Option<Handle>,
        depth: u8,
    ) -> Answer<Outcome> {
        let next = depth.checked_sub(1).ok_or(Stop::Unsupported)?;
        let Some(b) = other else {
            let result = match op {
                "if" | "+" | "-" | "abs" | "floor" | "round" => self.operand(a, next)?,
                "sqrt" => {
                    let dim = self.operand(a, next)?.free_dimension()?;
                    Quantity::free(dim.power(UnitPower::Real(0.5))?)
                }
                _ => return Err(Stop::Unsupported),
            };
            return Ok(Ok(result));
        };
        match op {
            "[" => return self.unit_expression(b).map(Ok),
            "+" | "-" => {
                let left = self.operand(a, next)?;
                return Ok(left.sum(op, self.operand(b, next)?));
            }
            "min" | "max" => {
                let left = self.operand(a, next)?;
                return Ok(left.compare(&self.operand(b, next)?).map(|()| left));
            }
            "ConvertQuantity" => {
                let left = self.operand(a, next)?;
                let target = self.unit_expression(b)?;
                if left.bound != target.bound {
                    return Ok(left.compatible(&target).map(|()| target));
                }
                return Ok(left.compatible(&target).map(|()| left));
            }
            "*" | "/" | "^" | "**" => (),
            _ => return Err(Stop::Unsupported),
        }
        let mut left = evidence(self.operand(a, next))?;
        let mut right = evidence(self.operand(b, next))?;
        // A number without a unit beside a quantity is of dimension one.
        if matches!(op, "*" | "/") {
            if left.is_none() && right.is_some() && self.surely_number(a, next)? {
                left = Some(Quantity::free(Dimension::default()));
            } else if right.is_none() && left.is_some() && self.surely_number(b, next)? {
                right = Some(Quantity::free(Dimension::default()));
            }
        }
        if [&left, &right]
            .into_iter()
            .flatten()
            .any(|q| q.bound == Some(true))
        {
            return Ok(Err(QuantityIssue::Role));
        }
        let base = left.ok_or(Stop::Unsupported)?.free_dimension()?;
        let result = if matches!(op, "^" | "**") {
            // QuantityCalculations requires a real exponent.
            if right.is_some() {
                return Ok(Err(QuantityIssue::Dimension));
            }
            self.batch.powered_dimension(base, b)?
        } else {
            base.product(op, right.ok_or(Stop::Unsupported)?.free_dimension()?)?
        };
        Ok(Ok(Quantity::free(result)))
    }

    // Whether the dimension is known and not that of a number.
    fn has_unit(&mut self, expr: Handle) -> Result<bool> {
        let quantity = evidence(self.operand(expr, DEPTH))?;
        Ok(quantity
            .and_then(|q| q.dimension)
            .is_some_and(|d| d.agree(&Dimension::default()) == Err(QuantityIssue::Dimension)))
    }

    // Whether a literal, a feature with a numeric type, or arithmetic with
    // nothing else.
    fn plain_number(&mut self, expr: Handle, depth: u8) -> Answer<bool> {
        let b = self.batch;
        let next = depth.checked_sub(1).ok_or(Stop::Unsupported)?;
        if matches!(b.kind(expr)?, Kind::LiteralInteger | Kind::LiteralRational) {
            return Ok(true);
        }
        if let Some(feature) = b.quantity_path_end(expr)? {
            let number = b.standard_target(&["ScalarValues", "Number"])?;
            return Ok(b.specializes(feature, number.ok_or(Stop::Unsupported)?)?
                && evidence(self.operand(expr, next))?.is_none());
        }
        let (op, a, other) = self.operation_of(expr)?;
        Ok(matches!(op, "if" | "+" | "-" | "*" | "/" | "^" | "**")
            && self.plain_number(a, next)?
            && match other {
                Some(other) => self.plain_number(other, next)?,
                None => true,
            })
    }

    // Whether a plain number for certain: no general is missing and the value,
    // if there is one, is a plain number too.
    fn surely_number(&mut self, expr: Handle, depth: u8) -> Result<bool> {
        Ok(evidence(self.unitless(expr, depth))? == Some(true))
    }

    fn unitless(&mut self, expr: Handle, depth: u8) -> Answer<bool> {
        let b = self.batch;
        let next = depth.checked_sub(1).ok_or(Stop::Unsupported)?;
        let Some(feature) = b.quantity_path_end(expr)? else {
            if b.kind(expr)?.is_a(Kind::LiteralExpression) {
                return self.plain_number(expr, depth);
            }
            let (op, a, other) = self.operation_of(expr)?;
            return Ok(matches!(op, "if" | "+" | "-" | "*" | "/" | "^" | "**")
                && self.unitless(a, next)?
                && match other {
                    Some(other) => self.unitless(other, next)?,
                    None => true,
                });
        };
        if let Some(&known) = self.numbers.get(&feature) {
            return Ok(known);
        }
        // A value that depends on itself says nothing.
        self.numbers.insert(feature, false);
        let known = !b.has_unknown_general(feature)?
            && self.plain_number(expr, next)?
            && self.unitless_values(feature, next)?;
        self.numbers.insert(feature, known);
        Ok(known)
    }

    // Whether no value of the feature or of its generals could have a unit.
    fn unitless_values(&mut self, feature: Handle, depth: u8) -> Answer<bool> {
        let b = self.batch;
        let mut todo = vec![feature];
        let mut seen = HashSet::new();
        while let Some(h) = todo.pop() {
            if !seen.insert(h) {
                continue;
            }
            for value in b.owned_relationships(h, Kind::FeatureValue) {
                if !self.unitless(b.value_of(value)?, depth)? {
                    return Ok(false);
                }
            }
            for parent in b.session.inheritance_generals(h)? {
                if b.kind(parent)?.is_a(Kind::Feature) {
                    todo.push(parent);
                }
            }
        }
        Ok(true)
    }

    fn operand(&mut self, expr: Handle, depth: u8) -> Answer<Quantity> {
        let b = self.batch;
        let Some(feature) = b.quantity_path_end(expr)? else {
            let (op, a, other) = self.operation_of(expr)?;
            return self
                .operation(op, a, other, depth)?
                .map_err(|_| Stop::Unsupported);
        };
        let mut declared = evidence(self.declared(feature, depth))?;
        if declared.as_ref().is_none_or(|q| q.dimension.is_none()) {
            if let Some(value) = evidence(b.bound_quantity_value(feature))? {
                if let Some(("[", _, Some(unit))) = evidence(b.quantity_operation(value))? {
                    if let Some(quantity) = evidence(self.unit_expression(unit))? {
                        if let Some(q) = &mut declared {
                            q.dimension = quantity.dimension;
                        } else {
                            return Ok(quantity);
                        }
                    }
                }
            }
        }
        declared.ok_or(Stop::Unsupported)
    }

    fn declared(&mut self, feature: Handle, depth: u8) -> Answer<Quantity> {
        let mut declaration = self.scalar_quantity(feature)?;
        if declaration.dimension.is_none() && declaration.bound != Some(true) {
            if let Some(dim) = evidence(self.inherited_dimension(feature, depth))? {
                declaration.dimension = Some(dim);
                declaration.bound = Some(false);
            }
        }
        // A generic scalar parameter draws its dimension from the actual
        // argument. Completion may also infer the generic result typing on
        // an untyped binding. Neither inference constrains its dimension.
        if declaration.dimension.is_none()
            && declaration.kind.is_none()
            && declaration.bound != Some(true)
            && self.generic_call_value(feature)?
        {
            return Err(Stop::Unsupported);
        }
        Ok(declaration)
    }

    fn generic_call_value(&self, feature: Handle) -> Answer<bool> {
        let b = self.batch;
        if let Some(owner) = b.structural_owner(feature) {
            if b.kind(owner)? == Kind::InvocationExpression {
                return Ok(true);
            }
        }
        let Some(value) = evidence(b.bound_quantity_value(feature))? else {
            return Ok(false);
        };
        if b.kind(value)? != Kind::InvocationExpression {
            return Ok(false);
        }
        self.inferred_type(feature)
    }

    fn inferred_type(&self, feature: Handle) -> Answer<bool> {
        let b = self.batch;
        for edge in b.owned_relationships(feature, Kind::Specialization) {
            if !b.is_implied(edge)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn inherited_dimension(&mut self, feature: Handle, depth: u8) -> Answer<Dimension> {
        if depth == 0 || !self.active.insert(feature) {
            return Err(Stop::Unsupported);
        }
        let result = self.bindings(feature, depth);
        self.active.remove(&feature);
        result
    }

    fn bindings(&mut self, feature: Handle, depth: u8) -> Answer<Dimension> {
        let b = self.batch;
        b.complete_types(feature)?;
        let mut todo = vec![feature];
        let mut seen = HashSet::new();
        let mut common = None;
        while let Some(h) = todo.pop() {
            if !seen.insert(h) {
                continue;
            }
            for parent in b.session.inheritance_generals(h)? {
                if b.kind(parent)?.is_a(Kind::Feature) {
                    todo.push(parent);
                }
            }
            let Some(expr) = evidence(b.bound_quantity_value(h))? else {
                continue;
            };
            if expr == self.checked
                || !evidence(b.quantity_operator(expr))?.is_some_and(derives_dimension)
            {
                continue;
            }
            agree(&mut common, self.factor(expr, depth)?)?;
        }
        common.ok_or(Stop::Unsupported)
    }

    fn factor(&mut self, expr: Handle, depth: u8) -> Answer<Dimension> {
        let b = self.batch;
        if b.kind(expr)? == Kind::FeatureReferenceExpression {
            let feature = b.quantity_referent(expr)?;
            let key = (feature, depth);
            if let Some(dim) = self.dimensions.get(&key) {
                return dim.clone().ok_or(Stop::Unsupported);
            }
            let value = evidence(
                self.declared(feature, depth)
                    .and_then(Quantity::free_dimension),
            )?;
            self.dimensions.insert(key, value.clone());
            return value.ok_or(Stop::Unsupported);
        }
        let next = depth.checked_sub(1).ok_or(Stop::Unsupported)?;
        let op = b.quantity_operator(expr)?;
        let [a, c] = b.quantity_pair(expr)?;
        match op {
            "*" | "/" => self.factor(a, next)?.product(op, self.factor(c, next)?),
            "^" | "**" => b.powered_dimension(self.factor(a, next)?, c),
            _ => Err(Stop::Unsupported),
        }
    }
}
