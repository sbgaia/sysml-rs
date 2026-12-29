//! Apply an expression to a sequence on the evaluator's work stack.
//! Arguments are scoped to one iteration, including nested applications.
use super::{
    calculations::{Body, Source},
    references::Reads,
    Answer, Batch, Budget, Error, Field, Handle, Kind, Literal, Sequence, Step, Stop,
};

#[derive(Clone, Copy, PartialEq)]
enum Operation {
    Collect,
    Select,
    Reject,
    Exists,
    ForAll,
}

pub(super) struct Apply {
    call: Handle,
    body: Handle,
    operation: Operation,
    input: Option<Handle>,
    locals: Vec<(Handle, Handle)>,
    result: Option<Source>,
}

pub(super) struct Iteration {
    apply: Apply,
    remaining: std::vec::IntoIter<Literal>,
    gathered: Sequence,
    answer: bool,
}

impl Batch {
    pub(super) fn plain_body(
        &self,
        body: Handle,
        inputs: &mut [Option<Handle>],
    ) -> Answer<Option<Handle>> {
        let mut inputs = inputs.iter_mut();
        let mut result = None;
        let mut output = None;
        for &id in self.children(body)? {
            if id.slot() >= self.details.len() {
                continue;
            }
            let item = self.session.store.get(id)?;
            if item.kind.is_a(Kind::Specialization) && !self.is_implied(id)? {
                return Err(Stop::Unsupported);
            }
            if !item.kind.is_a(Kind::FeatureMembership) {
                continue;
            }
            let feature = item.target.ok_or(Stop::Unsupported)?;
            if item.kind == Kind::ResultExpressionMembership {
                if result.replace(feature).is_some() {
                    return Err(Stop::Unsupported);
                }
                continue;
            }
            if item.kind == Kind::ReturnParameterMembership {
                if output.replace(feature).is_some() {
                    return Err(Stop::Unsupported);
                }
            } else {
                if self.scalar_text(feature, Field::Direction) != Some("in") {
                    return Err(Stop::Unsupported);
                }
                *inputs.next().ok_or(Stop::Unsupported)? = Some(feature);
            }
            for &edge in self.children(feature)? {
                let k = self.kind(edge)?;
                if k == Kind::FeatureValue || k.is_a(Kind::FeatureMembership) {
                    return Err(Stop::Unsupported);
                }
            }
        }
        Ok(result)
    }

    // The shorthand for a named function wraps it in an expression
    // typed by the function. Ignore neither a local input nor a binding.
    pub(super) fn sequence_expression(
        &self,
        argument: Handle,
        reads: &Reads,
        budget: &mut Budget,
    ) -> Answer<(Handle, Option<Handle>)> {
        let Some(body) = self.feature_referent(argument)? else {
            if reads.calculation && self.unresolved_reference(argument)? {
                return Err(Stop::Unresolved(argument));
            }
            return Err(Stop::Unsupported);
        };
        if self.kind(body)? != Kind::Expression {
            return Err(Stop::Unsupported);
        }
        if reads.calculation {
            return self.expression_body(body, budget, |h, budget| {
                reads.supplied_expression(self, h, budget)
            });
        }
        Ok((body, None))
    }

    pub(super) fn schedule_sequence(
        &self,
        call: Handle,
        work: &mut Vec<Step<'_>>,
        reads: &mut Reads,
        check: bool,
        budget: &mut Budget,
    ) -> Answer<bool> {
        let invocation = reads.invocation();
        let function = match self.kind(call)? {
            Kind::CollectExpression => self
                .operator_function("collect")?
                .ok_or(Stop::NotEvaluable)?,
            Kind::SelectExpression => self
                .operator_function("select")?
                .ok_or(Stop::NotEvaluable)?,
            // The callee can be an expression typed by a quantifier.
            _ => match self.invocation_function(call) {
                Ok(Some(function)) => function,
                Ok(None) | Err(Error::Pending) => return Ok(false),
                Err(error) => return Err(error.into()),
            },
        };
        let name = self.name(function)?;
        let unary = match name {
            "allTrue" | "anyTrue" if !check => {
                return self.schedule_booleans(call, function, reads, work)
            }
            "collect" => Some(Operation::Collect),
            "select" => Some(Operation::Select),
            "reject" if reads.calculation => Some(Operation::Reject),
            "reduce" if reads.calculation => None,
            "exists" => Some(Operation::Exists),
            "forAll" => Some(Operation::ForAll),
            _ => return Ok(false),
        };
        if !self.kind(function)?.is_a(Kind::Function)
            || self.standard_target(&["ControlFunctions", name])? != Some(function)
        {
            // An ordinary function with this spelling has its own body.
            return Ok(false);
        }
        let args = self.supplied_operands(call, function)?;
        let &[Some(source), Some(argument)] = args.as_slice() else {
            return Err(Stop::NotEvaluable);
        };
        let Some(operation) = unary else {
            return self.schedule_reduction(call, source, argument, reads, work, budget);
        };
        let quantified = matches!(operation, Operation::ForAll | Operation::Exists);
        // Quantifiers are available when evaluating a feature's value.
        // They are not directly model-level evaluable library invocations.
        if invocation && quantified {
            return Err(Stop::NotEvaluable);
        }

        let mut locals = Vec::new();
        let (body, input, result, inline) = match self.kind(argument)? {
            Kind::FeatureReferenceExpression => {
                let (body, named) = self.sequence_expression(argument, reads, budget)?;
                let (input, result) =
                    if let Some(function) = named.or_else(|| reads.calculation.then_some(body)) {
                        let Body {
                            inputs,
                            result,
                            locals: bindings,
                            ..
                        } = reads.bodies.get(self, function)?;
                        locals = bindings;
                        let input = match inputs.as_slice() {
                            [input] => Some(*input),
                            [] if named.is_none() => None,
                            _ => return Err(Stop::Unsupported),
                        };
                        (input, Some(result))
                    } else {
                        let mut inputs = [None];
                        let result = self.plain_body(body, &mut inputs)?;
                        (inputs[0], result.map(Source::Expression))
                    };
                let owner = self.parent(body)?.ok_or(Stop::Unsupported)?;
                (body, input, result, self.parent(owner)? == Some(argument))
            }
            k if !quantified && k.is_a(Kind::LiteralExpression) => {
                (argument, None, Some(Source::Expression(argument)), true)
            }
            _ => return Err(Stop::Unsupported),
        };
        if check {
            work.push(Step::Check(source));
        } else {
            work.push(Step::Begin(Apply {
                call,
                body,
                operation,
                locals,
                input,
                result,
            }));
            work.push(Step::Visit(source));
        }
        if invocation && inline {
            if let Some(Source::Expression(expr)) = result {
                work.push(Step::Check(expr));
            }
        }
        Ok(true)
    }
}

impl Apply {
    pub(super) fn begin(
        self,
        source: Option<Sequence>,
        reads: &mut Reads,
        work: &mut Vec<Step<'_>>,
        values: &mut Vec<Option<Sequence>>,
        budget: &mut Budget,
    ) -> Answer<()> {
        let Some(sequence) = source else {
            values.push(Some(vec![Literal::Element(self.call)]));
            return Ok(());
        };
        let answer = self.operation == Operation::ForAll;
        Box::new(Iteration {
            apply: self,
            remaining: sequence.into_iter(),
            gathered: Vec::new(),
            answer,
        })
        .advance(reads, work, values, budget)
    }
}

impl Iteration {
    fn advance(
        mut self: Box<Self>,
        reads: &mut Reads,
        work: &mut Vec<Step<'_>>,
        values: &mut Vec<Option<Sequence>>,
        budget: &mut Budget,
    ) -> Answer<()> {
        if let Some(argument) = self.remaining.next() {
            reads.enter(
                self.apply.call,
                self.apply.body,
                self.apply.input,
                &self.apply.locals,
                argument,
                budget,
            )?;
            let body = self.apply.result;
            work.push(Step::Resume(self));
            if let Some(expr) = body {
                work.push(expr.step());
            } else {
                values.push(Some(Vec::new()));
            }
        } else {
            if matches!(self.apply.operation, Operation::Exists | Operation::ForAll) {
                self.gathered.push(Literal::Boolean(self.answer));
            }
            values.push(Some(self.gathered));
        }
        Ok(())
    }

    pub(super) fn resume(
        mut self: Box<Self>,
        result: Option<Sequence>,
        reads: &mut Reads,
        work: &mut Vec<Step<'_>>,
        values: &mut Vec<Option<Sequence>>,
        budget: &mut Budget,
    ) -> Answer<()> {
        let input = reads.leave()?;
        let result = result.unwrap_or_else(|| {
            self.apply
                .result
                .map(|source| match source {
                    Source::Feature(h) | Source::Expression(h) => Literal::Element(h),
                })
                .into_iter()
                .collect()
        });
        match self.apply.operation {
            Operation::Collect => {
                budget.spend(result.len())?;
                self.gathered.extend(result);
            }
            op @ (Operation::Select | Operation::Reject) => {
                let [Literal::Boolean(test)] = result.as_slice() else {
                    if op == Operation::Reject {
                        return Err(Stop::Unsupported);
                    }
                    return self.advance(reads, work, values, budget);
                };
                if *test == (op == Operation::Select) {
                    budget.spend(1)?;
                    self.gathered.push(input);
                }
            }
            op => {
                // Check every predicate result, even after a decisive value.
                let [Literal::Boolean(test)] = result.as_slice() else {
                    values.push(Some(vec![Literal::Element(self.apply.call)]));
                    return Ok(());
                };
                if op == Operation::Exists {
                    self.answer |= test;
                } else {
                    self.answer &= test;
                }
            }
        }
        self.advance(reads, work, values, budget)
    }
}
