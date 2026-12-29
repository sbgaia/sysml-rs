//! Left-to-right reduction for opt-in calculations. Each application has
//! a fresh scope and produces a single value for the next pair.
use super::{
    calculations::{Body, Source},
    operators,
    references::Reads,
    Answer, Batch, Budget, Handle, Kind, Literal, Sequence, Step, Stop,
};

#[derive(Clone)]
enum Reducer {
    Expression {
        inputs: [Handle; 2],
        result: Source,
        locals: Vec<(Handle, Handle)>,
    },
    Arithmetic(Handle),
}

pub(super) struct Reduction {
    call: Handle,
    reducer: Reducer,
    remaining: Option<std::vec::IntoIter<Literal>>,
}

impl Batch {
    pub(super) fn schedule_reduction(
        &self,
        call: Handle,
        source: Handle,
        argument: Handle,
        reads: &mut Reads,
        work: &mut Vec<Step<'_>>,
        budget: &mut Budget,
    ) -> Answer<bool> {
        if self.kind(argument)? != Kind::FeatureReferenceExpression {
            return Err(Stop::Unsupported);
        }
        let (body, named) = self.sequence_expression(argument, reads, budget)?;
        let function = named.unwrap_or(body);
        let reducer = if self.arithmetic_function(function)? {
            Reducer::Arithmetic(function)
        } else {
            let Body {
                inputs,
                result,
                locals,
                ..
            } = reads.bodies.get(self, function)?;
            let inputs = inputs.try_into().map_err(|_| Stop::Unsupported)?;
            Reducer::Expression {
                inputs,
                result,
                locals,
            }
        };
        let reduction = Reduction {
            call,
            reducer,
            remaining: None,
        };
        work.extend([Step::Reduce(Box::new(reduction)), Step::Visit(source)]);
        Ok(true)
    }
}

impl Reduction {
    pub(super) fn resume(
        mut self: Box<Self>,
        batch: &Batch,
        budget: &mut Budget,
        work: &mut Vec<Step<'_>>,
        values: &mut Vec<Option<Sequence>>,
    ) -> Answer<()> {
        let mut input = values.pop().flatten().ok_or(Stop::Unsupported)?;
        if self.remaining.is_none() {
            let mut items = input.into_iter();
            input = items.next().into_iter().collect();
            self.remaining = Some(items);
        } else if input.len() != 1 {
            return Err(Stop::Unsupported);
        }
        if let Some(next) = self.remaining.as_mut().and_then(Iterator::next) {
            let call = self.call;
            let reducer = self.reducer.clone();
            work.push(Step::Reduce(self));
            match reducer {
                Reducer::Expression {
                    inputs,
                    result,
                    locals,
                } => {
                    values.push(Some(input));
                    values.push(Some(vec![next]));
                    work.extend([
                        Step::Leave,
                        result.step(),
                        Step::Enter(call, inputs.to_vec(), locals),
                    ]);
                }
                Reducer::Arithmetic(f) => {
                    let previous = input.first().ok_or(Stop::Unsupported)?;
                    values.push(Some(operators::arithmetic(
                        batch.name(f)?,
                        previous,
                        &next,
                        budget,
                    )?));
                }
            }
        } else {
            values.push(Some(input));
        }
        Ok(())
    }
}
