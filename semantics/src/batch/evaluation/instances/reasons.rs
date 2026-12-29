//! Why an answer is open. To find it out the expression is evaluated once more,
//! and what stays open on the way is noted. A known answer never does that.
use super::super::quantity::CLOSE;
use super::super::Members;
use super::*;

/// The element that leaves an answer open, what there is to say about it, and the
/// other element if that is about two.
pub type OpenReason = (Handle, &'static str, Option<Handle>);

#[derive(Default)]
pub(super) struct Reasons {
    pub(super) wanted: bool,
    /// What is open so far, and whether it is known what decides that.
    found: Vec<(OpenReason, bool)>,
    /// The reasons of the features and expressions that were left open.
    known: HashMap<Handle, OpenReason>,
}

impl Reasons {
    // Of features without a value the last one counts, the end of a path.
    fn best(&self, from: usize) -> Option<OpenReason> {
        let decided = self.found[from..].iter().find(|(_, decided)| *decided);
        Some(decided.or(self.found[from..].last())?.0)
    }
}

pub fn trace(batch: &Batch, expression: Handle, members: Members) -> Option<OpenReason> {
    let mut evaluator = Evaluator::new(batch);
    evaluator.listed = members == Members::AllListed;
    evaluator.reasons.wanted = true;
    let _ = evaluator.noted(expression, |e| {
        let context = e.lexical_context(expression)?;
        e.start(expression, context)
    });
    evaluator.reasons.best(0)
}

impl Evaluator<'_> {
    /// Evaluate a feature or an expression and note what leaves it open. What
    /// was open on the way to a known answer is no reason.
    pub(super) fn noted(
        &mut self,
        of: Handle,
        run: impl FnOnce(&mut Self) -> Answer<Values>,
    ) -> Answer<Values> {
        let before = self.reasons.found.len();
        let close = std::mem::take(&mut self.close);
        let answer = run(self);
        if self.reasons.wanted {
            match self.left_open(of, &answer) {
                None => {
                    self.reasons.found.truncate(before);
                    self.close = false;
                }
                Some(own) if self.reasons.found.len() == before => {
                    let own = if self.close { (of, CLOSE, None) } else { own };
                    let own = self.reasons.known.get(&own.0).copied().unwrap_or(own);
                    self.reasons.found.push((own, own.1 == CLOSE));
                }
                Some(_) => (),
            }
            let best = self.reasons.best(before);
            self.reasons.known.extend(best.map(|reason| (of, reason)));
        }
        self.close |= close;
        answer
    }

    /// The feature is open for this reason.
    pub(super) fn open(&mut self, feature: Handle, why: &'static str) -> Answer<Values> {
        if self.reasons.wanted {
            self.reasons.found.push(((feature, why, None), true));
        }
        Ok(vec![Value::Unknown(feature)])
    }

    /// What is said about one feature contradicts what is said about the other one.
    pub(super) fn contradicts(&mut self, feature: Handle, other: Handle) {
        self.clash(feature, "contradicts what is said about", other);
    }

    pub(super) fn clash(&mut self, feature: Handle, why: &'static str, other: Handle) {
        if self.reasons.wanted {
            let reason = (feature, why, Some(other));
            self.reasons.found.push((reason, true));
        }
    }

    fn left_open(&self, of: Handle, answer: &Answer<Values>) -> Option<OpenReason> {
        match answer {
            Ok(values) => values.iter().find_map(|value| match *value {
                // Of known values only units have no product.
                Value::Unknown(h) => match self.batch.unit_operation(h) {
                    Ok(Some(("*" | "/" | "^" | "**", _))) => {
                        Some((h, "combines units and has no value of its own", None))
                    }
                    _ => Some((h, "is not decided by the model", None)),
                },
                Value::Object(object) if matches!(self.denotes_itself(object), Ok(false)) => {
                    let feature = self.objects[object].feature?;
                    let is_unit = self.declared_unit(feature).unwrap_or(false);
                    // Nothing in a parameter is known as long as nobody gives it.
                    let around = self.objects[self.objects[object].owner].feature;
                    let input = around.filter(|&h| {
                        let direction = self.batch.scalar_text(h, Field::Direction);
                        matches!(direction, Some("in" | "inout"))
                    });
                    (!is_unit).then_some((input.unwrap_or(feature), "has no value", None))
                }
                _ => None,
            }),
            Err(Stop::Quantity(QuantityError::Close)) => Some((of, CLOSE, None)),
            Err(Stop::Unbounded) => Some((of, "depends on itself", None)),
            Err(_) => Some((of, self.no_value_here(of), None)),
        }
    }

    fn no_value_here(&self, of: Handle) -> &'static str {
        let b = self.batch;
        if matches!(b.kind(of), Ok(Kind::TriggerInvocationExpression)) {
            return "stands for an event and not for a value";
        }
        let mut place = Some(of);
        while let Some(h) = place {
            if matches!(b.kind(h), Ok(Kind::ElementFilterMembership)) {
                return "is a question about each element that the filter looks at";
            }
            place = b.parent(h).ok().flatten();
        }
        "cannot be evaluated here"
    }
}
