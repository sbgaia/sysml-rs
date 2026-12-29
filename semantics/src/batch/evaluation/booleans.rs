//! Evaluate the standard Boolean collection functions in a feature value.
//! The requirement library supplies collections by invoking its check roles.
use super::{
    answered, references::Reads, Answer, Batch, Budget, Handle, Kind, Literal, Sequence, Step, Stop,
};

pub(super) struct Fold {
    call: Handle,
    all: bool,
}

impl Fold {
    pub(super) fn finish(
        self,
        values: &mut Vec<Option<Sequence>>,
        budget: &mut Budget,
    ) -> Answer<()> {
        let mut answer = self.all;
        let mut valid = true;
        let items = values.pop().ok_or(Stop::Unsupported)?;
        if let Some(items) = items {
            budget.spend(items.len())?;
            for item in items {
                match item {
                    Literal::Boolean(b) if b != self.all => answer = b,
                    Literal::Boolean(_) => (),
                    _ => valid = false,
                }
            }
        } else {
            valid = false;
        }
        let result = if valid {
            Literal::Boolean(answer)
        } else {
            Literal::Element(self.call)
        };
        values.push(Some(vec![result]));
        Ok(())
    }
}

impl Batch {
    pub(super) fn schedule_booleans(
        &self,
        call: Handle,
        function: Handle,
        reads: &Reads,
        work: &mut Vec<Step<'_>>,
    ) -> Answer<bool> {
        let name = self.name(function)?;
        if reads.invocation()
            || self.standard_target(&["ControlFunctions", name])? != Some(function)
        {
            return Ok(false);
        }
        let args = self.supplied_operands(call, function)?;
        let &[source] = args.as_slice() else {
            return Err(Stop::NotEvaluable);
        };
        let fold = Fold {
            call,
            all: name == "allTrue",
        };
        if let Some(arg) = source {
            if let Some((requirement, required)) = self.requirement_role(arg, reads)? {
                // What the model leaves open stands for its own expression.
                let answer = answered(self.requirement_checks(requirement, required))?;
                let result = answer
                    .flatten()
                    .map_or(Literal::Element(call), Literal::Boolean);
                work.push(Step::Values(Some(vec![result])));
                return Ok(true);
            }
        }
        work.push(Step::Fold(fold));
        work.push(source.map_or(Step::Empty, Step::Visit));
        Ok(true)
    }

    // The library passes the results of all assumptions or of all required
    // constraints. The receiver is the requirement that is being checked.
    fn requirement_role(&self, arg: Handle, reads: &Reads) -> Answer<Option<(Handle, bool)>> {
        if self.kind(arg)? != Kind::InvocationExpression {
            return Ok(None);
        }
        let Some(role) = self.instantiated_type(arg)? else {
            return Ok(None);
        };
        let name = self.name(role)?;
        if !matches!(name, "assumptions" | "constraints")
            || self.standard_target(&["Requirements", "RequirementConstraintCheck", name])?
                != Some(role)
            || !self.immediate_arguments(arg)?.is_empty()
        {
            return Ok(None);
        }
        let context = &reads.context;
        let Some(&receiver) = context.links.first().or(context.target.as_ref()) else {
            return Ok(None);
        };
        let kind = self.kind(receiver)?;
        if !(kind.is_a(Kind::RequirementUsage) || kind.is_a(Kind::RequirementDefinition)) {
            return Ok(None);
        }
        Ok(Some((receiver, name == "constraints")))
    }
}
