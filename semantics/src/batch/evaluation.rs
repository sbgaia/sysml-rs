//! Evaluate model expressions without adding elements to the model.
//! Operators require their function declaration in the mounted standard library.
mod booleans;
mod calculations;
mod calls;
mod chains;
mod classification;
mod collections;
mod complex;
pub use calculations::Members;
pub use complex::EvaluatedComplex;
mod eligibility;
mod filters;
mod instances;
mod library;
pub(super) use instances::Ties;
pub use instances::{EvaluatedQuantity, OpenReason};
mod integers;
mod multiplicity;
#[doc(hidden)]
pub use multiplicity::Bounds;
pub use multiplicity::UnlimitedNatural;
mod operators;
mod quantity;
mod ratios;
mod roles;
pub use quantity::{QuantityError, QuantityIssue, ReferenceQuantity, UnitPower};
mod open_names;
pub use ratios::Ratio;
mod reduction;
mod references;
mod reflection;
mod sequences;

use std::slice::from_ref;

use super::{Batch, Field, Value};
use crate::{Error, Handle, Kind, Result};

#[derive(Clone, Debug, PartialEq)]
pub enum EvaluatedValue {
    Boolean(bool),
    Integer(i128),
    /// An exact integer outside the inline signed range.
    BigInteger(std::sync::Arc<num_bigint::BigInt>),
    Real(f64),
    /// A real number with its exact ratio while a calculation runs. An answer
    /// gives it as [EvaluatedValue::Real].
    Ratio(std::sync::Arc<Ratio>),
    Complex(std::sync::Arc<EvaluatedComplex>),
    String(String),
    Infinity,
    /// An existing model element, such as a feature without a more specific value.
    Element(Handle),
    /// A target feature typed by a non-feature Type supplied to evaluate.
    Target(Handle),
    /// The transient metaclass feature annotating an existing element.
    Metaclass(Handle),
    /// A measured value of a calculation, in reference units of the model.
    Quantity(std::sync::Arc<EvaluatedQuantity>),
    /// Temporary values share identity within the evaluation that created them.
    Transient(std::sync::Arc<TransientFeature>),
}

pub use EvaluatedValue as Literal;

/// A feature evaluated in a temporary receiver context.
#[derive(Debug)]
pub enum TransientFeature {
    EmptyTarget,
    Invocation {
        body: Handle,
        argument: Literal,
    },
    Chain(Vec<Literal>),
    /// Values supplied by the caller, keyed by the result's owned features.
    Constructed {
        result: Handle,
        fields: Vec<(Handle, Vec<Literal>)>,
        /// Supplied features whose value the model leaves open.
        open: Vec<Handle>,
    },
}

// Two visits to one receiver have the same self. Independently constructed
// chains are distinct even when each link denotes the same model element.
impl PartialEq for TransientFeature {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Evaluation {
    /// A successful evaluation of null yields an empty sequence.
    Values(Vec<EvaluatedValue>),
    /// An evaluation follows a cycle of declared feature values.
    Unbounded,
    /// A required declaration is absent or argument eligibility failed.
    NotEvaluable,
    /// The reference expression or chain link with an unbound target.
    Unresolved(Handle),
    /// An evaluation outside the supported subset.
    Unsupported,
    /// Rounding could change the answer.
    TooClose,
}

type Sequence = Vec<EvaluatedValue>;

#[doc(hidden)]
pub mod kernel;

#[derive(Debug)]
pub enum Stop {
    Unresolved(Handle),
    Unbounded,
    NotEvaluable,
    Unsupported,
    /// Operands without a common dimension, unit or representation.
    Quantity(QuantityError),
    Error(Error),
}

impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

impl From<QuantityIssue> for Stop {
    fn from(issue: QuantityIssue) -> Self {
        Self::Quantity(issue.into())
    }
}

impl Stop {
    // A value that is not set has no answer, unlike a failed query.
    fn unset(error: Error) -> Self {
        match error {
            Error::Missing => Self::Unsupported,
            error => error.into(),
        }
    }
}

type Answer<T> = std::result::Result<T, Stop>;

/// None for whatever has no answer. Only a query that ran out of work ends.
fn answered<T>(answer: Answer<T>) -> Answer<Option<T>> {
    match answer {
        Ok(value) => Ok(Some(value)),
        Err(stop @ Stop::Error(Error::Limit)) => Err(stop),
        Err(_) => Ok(None),
    }
}

// A short range expression can produce an enormous sequence. Bound the total
// work, including intermediate sequences and bytes copied for strings.
struct Budget(usize);

impl Budget {
    fn spend(&mut self, amount: usize) -> Answer<()> {
        self.0 = self.0.checked_sub(amount).ok_or(Error::Limit)?;
        Ok(())
    }
}

enum Execution<'a> {
    Model(Option<Handle>),
    /// On an element, with all its annotations and its metaclass. All but
    /// `@` prefers the second one of these.
    Filter(&'a [Literal], &'a Literal),
    /// On the metaclass feature of an element, outside of any filter.
    Reflection(&'a Literal),
    Calculation,
}

enum Step<'a> {
    Visit(Handle),
    // A skipped argument still needs a model-level evaluable function.
    Check(Handle),
    Remember(Handle, bool),
    Recall(Handle),
    Values(Option<Sequence>),
    Enter(Handle, Vec<Handle>, Vec<(Handle, Handle)>),
    Construct(Handle, Vec<Handle>),
    Leave,
    Empty,
    Size,
    Fold(booleans::Fold),
    Unary(Handle, &'a str),
    Binary(Handle, &'a str),
    Elements(Handle, &'a str),
    ArrayIndex(Handle),
    Compare(Box<collections::Comparison>),
    Choose(Handle, &'a str, Option<Handle>, Option<Handle>),
    RequireBoolean(Handle),
    RequireTrue(Handle),
    /// The second operand of a connective whose first one is undecided.
    Decide(&'a str),
    Dot(Handle),
    Classify(Handle, &'a str),
    Reflect(Handle, Handle),
    Read(Handle),
    Chain(chains::Path),
    Gather(Box<chains::Gather>),
    Reduce(Box<reduction::Reduction>),
    Begin(sequences::Apply),
    Resume(Box<sequences::Iteration>),
}

impl Evaluation {
    /// Whether this is a single true value. An expression that cannot be
    /// evaluated at model level gives false.
    pub(super) fn holds(self) -> Result<bool> {
        match self {
            Self::Values(values) => {
                Ok(matches!(values.as_slice(), [EvaluatedValue::Boolean(true)]))
            }
            Self::NotEvaluable => Ok(false),
            Self::Unresolved(_) => Err(Error::Pending),
            Self::Unbounded => Err(Error::Cycle),
            Self::Unsupported | Self::TooClose => Err(Error::Unsupported),
        }
    }

    fn from_answer(answer: Answer<Sequence>) -> Result<Self> {
        match answer {
            Ok(values) => Ok(Self::Values(
                values.into_iter().map(ratios::plain).collect(),
            )),
            Err(Stop::Unresolved(site)) => Ok(Self::Unresolved(site)),
            Err(Stop::Unbounded) => Ok(Self::Unbounded),
            Err(Stop::NotEvaluable) => Ok(Self::NotEvaluable),
            Err(Stop::Quantity(reason)) if reason.contradicts() => Ok(Self::NotEvaluable),
            Err(Stop::Quantity(QuantityError::Close)) => Ok(Self::TooClose),
            Err(Stop::Unsupported | Stop::Quantity(_)) => Ok(Self::Unsupported),
            Err(Stop::Error(e)) => Err(e),
        }
    }
}

impl Batch {
    /// Evaluate a model expression. A feature serves as its own target. A
    /// non-feature type supplies a transient target typed by that type.
    pub fn evaluate(&self, expression: Handle, target: Option<Handle>) -> Result<Evaluation> {
        self.session.store.narrow(expression, Kind::Expression)?;
        let target = match target {
            Some(h) if self.kind(h)?.is_a(Kind::Type) => Some(h),
            _ => None,
        };
        self.evaluate_on(expression, Execution::Model(target))
    }

    /// Evaluate a model expression on the metaclass feature of an element, as
    /// a filter condition is. Its names can be properties of the element.
    pub fn evaluate_on_metaclass_feature(
        &self,
        expression: Handle,
        element: Handle,
    ) -> Result<Evaluation> {
        self.session.store.narrow(expression, Kind::Expression)?;
        self.session.store.get(element)?;
        let receiver = Literal::Metaclass(element);
        self.evaluate_on(expression, Execution::Reflection(&receiver))
    }

    fn evaluate_on(&self, expression: Handle, execution: Execution<'_>) -> Result<Evaluation> {
        if !self.bound {
            return Err(Error::Dirty);
        }
        // A direct invocation needs an eligible function and arguments.
        // An ordinary reference can still read a contextual declaration.
        // A calculation or constraint usage never is, whatever its body.
        let kind = self.kind(expression)?;
        if kind.is_a(Kind::CalculationUsage) || kind.is_a(Kind::ConstraintUsage) {
            return Ok(Evaluation::NotEvaluable);
        }
        if kind.is_a(Kind::InvocationExpression) {
            match self.is_model_level_evaluable(expression) {
                Ok(false) => return self.name_the_open(expression, Ok(Evaluation::NotEvaluable)),
                Ok(true) | Err(Error::Pending) => (),
                Err(e) => return Err(e),
            }
        }
        let answer = self.evaluate_values(expression, &mut Budget(1 << 20), execution);
        self.name_the_open(expression, Evaluation::from_answer(answer))
    }

    /// Evaluate a source expression in a bound or expanded batch. Contextual
    /// access can remain undecided. Excessive intermediate values hit the work limit.
    pub fn evaluate_immediate(&self, expression: Handle) -> Result<Evaluation> {
        self.session.store.narrow(expression, Kind::Expression)?;
        if !self.bound {
            return Err(Error::Pending);
        }
        let answer = self.immediate(expression, &mut Budget(1 << 20));
        self.name_the_open(expression, Evaluation::from_answer(answer))
    }

    fn immediate(&self, expression: Handle, budget: &mut Budget) -> Answer<Sequence> {
        self.evaluate_values(expression, budget, Execution::Model(None))
    }

    fn evaluate_values(
        &self,
        expression: Handle,
        budget: &mut Budget,
        execution: Execution<'_>,
    ) -> Answer<Sequence> {
        let mut lost = None;
        match (self.run(expression, budget, execution, &mut lost), lost) {
            // An operation that needs the answer of the classification.
            (Err(Stop::Unsupported | Stop::NotEvaluable), Some(site)) => {
                Err(Stop::Unresolved(site))
            }
            (answer, _) => answer,
        }
    }

    // The first unresolved name, or classification by one, is `lost`.
    // Nothing that depends on it has a value, not even its own expression.
    fn run(
        &self,
        expression: Handle,
        budget: &mut Budget,
        execution: Execution<'_>,
        lost: &mut Option<Handle>,
    ) -> Answer<Sequence> {
        let mut reads = references::Reads::new(self, expression, &execution)?;
        if let Execution::Model(target) = execution {
            reads.context.target = target;
        }
        // Whether an unresolved name or function left a call as its own result.
        // A call that does not apply to its operands looks the same.
        let mut open = false;
        let mut work = vec![Step::Visit(expression)];
        // None is an unresolved value, distinct from an evaluated null.
        // Unless a classification is lost, a call with such an operand stands
        // for itself.
        let mut values = Vec::<Option<Sequence>>::new();
        while let Some(step) = work.pop() {
            budget.spend(1)?;
            match step {
                Step::Visit(h) | Step::Check(h) => {
                    let check = matches!(step, Step::Check(_));
                    if check && !reads.invocation() {
                        continue;
                    }
                    let k = self.kind(h)?;
                    if h.slot() >= self.details.len() {
                        return Err(Stop::Unsupported);
                    }
                    match k {
                        Kind::CollectExpression
                        | Kind::SelectExpression
                        | Kind::InvocationExpression
                            if self
                                .schedule_sequence(h, &mut work, &mut reads, check, budget)? => {}
                        Kind::InvocationExpression
                            if matches!(execution, Execution::Calculation)
                                && self
                                    .schedule_calculation(h, &mut reads, &mut work, budget)? => {}
                        k if k.is_a(Kind::OperatorExpression)
                            || k == Kind::InvocationExpression =>
                        {
                            if !check && self.lacks_function(h)? {
                                lost.get_or_insert(h);
                                values.push(None);
                                continue;
                            }
                            match self.schedule(h, &mut work, check) {
                                Err(Stop::NotEvaluable) if !reads.invocation() => {
                                    open = true;
                                    values.push(Some(vec![Literal::Element(h)]));
                                }
                                outcome => outcome?,
                            }
                        }
                        // The result of an invariant is that of its body, also
                        // where it differs from the asserted one.
                        Kind::Expression | Kind::BooleanExpression | Kind::Invariant => {
                            // With an open name in it, that name is the answer.
                            match self.is_model_level_evaluable(h) {
                                Ok(false) => return Err(Stop::NotEvaluable),
                                Ok(true) | Err(Error::Pending) => (),
                                Err(error) => return Err(error.into()),
                            }
                            if !check {
                                let result = self.links(
                                    h,
                                    super::LinkProperty::OwnedMember(
                                        Kind::ResultExpressionMembership,
                                    ),
                                )?;
                                let result = result.first().copied();
                                // Exactly one Boolean is the result of a body.
                                if k != Kind::Expression && result.is_some() {
                                    work.push(Step::RequireBoolean(h));
                                }
                                work.push(result.map_or(Step::Empty, Step::Visit));
                            }
                        }
                        Kind::ConstructorExpression if reads.calculation => {
                            self.schedule_constructor(h, &mut work, budget)?;
                        }
                        Kind::ConstructorExpression => {
                            // A constructor has no result expression. Nested
                            // inside a value, it denotes its result parameter.
                            if h == expression {
                                return Err(Stop::NotEvaluable);
                            }
                            let result = self.result_parameter(h)?.ok_or(Stop::NotEvaluable)?;
                            if !check {
                                values.push(Some(vec![Literal::Element(result)]));
                            }
                        }
                        Kind::MetadataAccessExpression => {
                            if !check {
                                values.push(Some(self.metadata_access(h, budget)?));
                            }
                        }
                        Kind::NullExpression => {
                            if !check {
                                values.push(Some(Vec::new()));
                            }
                        }
                        Kind::FeatureReferenceExpression => {
                            let target = match execution {
                                Execution::Filter(all, preferred) => Some((all, preferred)),
                                Execution::Reflection(one) => Some((from_ref(one), one)),
                                _ => None,
                            };
                            if let Some((receivers, preferred)) = target {
                                // Only an omitted operand denotes implicit self.
                                // An unresolved name still has a membership.
                                if self.implicit_self_operand(h)? {
                                    if !check {
                                        let any = self.asks_any(h);
                                        let asked =
                                            if any { receivers } else { from_ref(preferred) };
                                        values.push(Some(asked.to_vec()));
                                    }
                                    continue;
                                }
                                if let Some((role, owner)) = self.filter_role(h)? {
                                    if check {
                                        continue;
                                    }
                                    // Unresolved typings still propagate.
                                    let Some(receiver) =
                                        self.filter_receiver(receivers, preferred, owner)?
                                    else {
                                        if matches!(execution, Execution::Filter(..)) {
                                            return Ok(Vec::new());
                                        }
                                        reads.follow(self, h, check, &mut work, budget)?;
                                        continue;
                                    };
                                    if matches!(receiver, Literal::Element(_))
                                        && reads.context.has_receiver()
                                    {
                                        work.push(Step::Read(role));
                                    } else {
                                        values.push(Some(vec![receiver.clone()]));
                                        work.push(Step::Chain(chains::Path::new([role])));
                                    }
                                    continue;
                                }
                            }
                            if !check && self.unresolved_reference(h)? {
                                if reads.calculation {
                                    return Err(Stop::Unresolved(h));
                                }
                                lost.get_or_insert(h);
                                values.push(None);
                                continue;
                            }
                            reads.follow(self, h, check, &mut work, budget)?
                        }
                        k if k.is_a(Kind::LiteralExpression) => {
                            if !check {
                                values.push(Some(vec![self.literal(h, k, budget)?]));
                            }
                        }
                        _ => return Err(Stop::Unsupported),
                    }
                }
                Step::Classify(call, op) => {
                    let source = values.pop().ok_or(Stop::Unsupported)?;
                    let result = match (self.classification_type(call), source) {
                        (Ok(ty), Some(source)) => Some(self.classify(op, ty, source, budget)?),
                        (Err(Error::Pending), _) | (_, None) => {
                            *lost = Some(call);
                            None
                        }
                        (Err(error), _) => return Err(error.into()),
                    };
                    values.push(result);
                }
                Step::Reflect(element, feature) => {
                    let filter = matches!(execution, Execution::Filter(..));
                    values.push(Some(
                        self.reflected_value(element, feature, filter, budget)?,
                    ));
                }
                Step::Read(feature) => {
                    match self.annotated_values(reads.context.links.last().copied(), feature)? {
                        Some(elements) => values.push(Some(elements)),
                        None => reads.read_feature(self, feature, false, &mut work, budget)?,
                    }
                }
                Step::Dot(_) if lost.is_some() && matches!(values.last(), Some(None)) => (),
                Step::Dot(call) => self.dot(call, &mut work, &mut values)?,
                Step::Chain(path) => path.start(&mut reads, &mut work, &mut values, budget)?,
                Step::Gather(gather) => {
                    gather.resume(&mut reads, &mut work, &mut values, budget)?
                }
                Step::Reduce(reduction) => {
                    reduction.resume(self, budget, &mut work, &mut values)?;
                }
                Step::Begin(apply) => {
                    let source = values.pop().ok_or(Stop::Unsupported)?;
                    if let (None, Some(site)) = (&source, *lost) {
                        return Err(Stop::Unresolved(site));
                    }
                    apply.begin(source, &mut reads, &mut work, &mut values, budget)?;
                }
                Step::Resume(iteration) => {
                    let result = values.pop().ok_or(Stop::Unsupported)?;
                    if let (None, Some(site)) = (&result, *lost) {
                        return Err(Stop::Unresolved(site));
                    }
                    iteration.resume(result, &mut reads, &mut work, &mut values, budget)?;
                }
                Step::Remember(feature, false)
                    if lost.is_some() && matches!(values.last(), Some(None)) =>
                {
                    reads.forget(feature)
                }
                Step::Remember(feature, check) => {
                    reads.remember(feature, check, values.last_mut(), budget)?
                }
                Step::Recall(feature) => values.push(Some(reads.recall(feature, budget)?)),
                Step::Empty => values.push(Some(Vec::new())),
                Step::Values(value) => values.push(value),
                Step::Enter(call, inputs, defaults) => {
                    reads.enter_call(call, inputs, defaults, &mut values, budget)?
                }
                Step::Construct(result, fields) => {
                    let fields = references::arguments(fields, &mut values)?;
                    let object = TransientFeature::Constructed {
                        result,
                        fields,
                        open: Vec::new(),
                    };
                    values.push(Some(vec![Literal::Transient(object.into())]));
                }
                Step::Leave => reads.leave_call()?,
                Step::Fold(_) if lost.is_some() && matches!(values.last(), Some(None)) => (),
                Step::Fold(fold) => fold.finish(&mut values, budget)?,
                Step::Size => {
                    let sequence = values.pop().flatten().ok_or(Stop::Unsupported)?;
                    budget.spend(sequence.len())?;
                    // A symbolic feature may represent any number of values.
                    if sequence.iter().any(|item| {
                        matches!(
                            item,
                            Literal::Element(_) | Literal::Target(_) | Literal::Transient(_)
                        )
                    }) {
                        return Err(Stop::Unsupported);
                    }
                    values.push(Some(vec![Literal::Integer(sequence.len() as i128)]));
                }
                Step::Unary(h, op) => {
                    let arg = values.pop().ok_or(Stop::Unsupported)?;
                    values.push(match arg {
                        Some(arg) => Some(operators::prefix(h, op, arg, budget)?),
                        None => symbolic(h, *lost),
                    });
                }
                Step::Compare(comparison) => {
                    comparison.resume(self, &mut work, &mut values, budget)?;
                }
                Step::ArrayIndex(call) => {
                    let dimensions = values.pop().flatten().ok_or(Stop::Unsupported)?;
                    let indexes = values.pop().flatten().ok_or(Stop::Unsupported)?;
                    let elements = values.pop().flatten().ok_or(Stop::Unsupported)?;
                    values.push(Some(collections::array_index(
                        call, elements, indexes, dimensions,
                    )));
                }
                Step::Binary(h, op) | Step::Elements(h, op) => {
                    let right = values.pop().ok_or(Stop::Unsupported)?;
                    let left = values.pop().ok_or(Stop::Unsupported)?;
                    match (left, right) {
                        (Some(a), Some(b))
                            if matches!(
                                step,
                                Step::Binary(_, "#" | "==" | "!=" | "===" | "!==")
                            ) =>
                        {
                            self.schedule_binary(h, op, a, b, &mut work, budget)?;
                        }
                        (Some(a), Some(b)) => {
                            values.push(Some(operators::binary(h, op, a, b, budget)?))
                        }
                        (known, None) | (None, known) => {
                            // One operand of a strict connective can decide it.
                            let decided = match (op, known.as_deref()) {
                                ("&", Some([Literal::Boolean(false)])) => Some(false),
                                ("|", Some([Literal::Boolean(true)])) => Some(true),
                                _ => None,
                            };
                            values.push(match decided.filter(|_| lost.is_some()) {
                                Some(answer) => Some(vec![Literal::Boolean(answer)]),
                                None => symbolic(h, *lost),
                            });
                        }
                    }
                }
                Step::Choose(h, op, then, otherwise) => {
                    let first = values.pop().ok_or(Stop::Unsupported)?;
                    if op == "??" {
                        if let Some(first) = first {
                            if first.is_empty() {
                                work.push(self.delayed_operand(then)?);
                            } else {
                                work.extend(then.map(Step::Check));
                                values.push(Some(first));
                            }
                            continue;
                        }
                    }
                    if first.is_none() && lost.is_some() {
                        if matches!(op, "and" | "or" | "implies") {
                            work.push(Step::Decide(op));
                            work.push(self.delayed_operand(then)?);
                        } else {
                            values.push(None);
                        }
                        continue;
                    }
                    let Some([Literal::Boolean(test)]) = first.as_deref() else {
                        // A requirement whose constraints are all true holds
                        // whether or not its assumptions do.
                        if op == "implies" && self.in_language_library(h)? {
                            work.push(Step::RequireTrue(h));
                            work.push(self.delayed_operand(then)?);
                            continue;
                        }
                        // An absent or non-Boolean test is not a Boolean false.
                        values.push(Some(match &first {
                            Some(test) => operators::unapplied(h, &[test]),
                            None => vec![Literal::Element(h)],
                        }));
                        work.extend(then.map(Step::Check));
                        if let Some(other) = otherwise {
                            work.push(Step::Check(other));
                        }
                        continue;
                    };
                    if op == "if" {
                        let (chosen, skipped) = if *test {
                            (then, otherwise)
                        } else {
                            (otherwise, then)
                        };
                        work.push(self.delayed_operand(chosen)?);
                        work.extend(skipped.map(Step::Check));
                    } else if let Some(value) = short_circuit(op, *test) {
                        work.extend(then.map(Step::Check));
                        values.push(Some(vec![Literal::Boolean(value)]));
                    } else {
                        work.push(Step::RequireBoolean(h));
                        work.push(if then.is_some() {
                            self.delayed_operand(then)?
                        } else {
                            Step::Empty
                        });
                    }
                }
                Step::Decide(op) => {
                    let value = values.last_mut().ok_or(Stop::Unsupported)?;
                    let decisive = op != "and";
                    if !matches!(value.as_deref(), Some([Literal::Boolean(v)]) if *v == decisive) {
                        *value = None;
                    }
                }
                Step::RequireTrue(h) => {
                    let value = values.last_mut().ok_or(Stop::Unsupported)?;
                    if !matches!(value.as_deref(), Some([Literal::Boolean(true)])) {
                        *value = symbolic(h, lost.filter(|_| value.is_none()));
                    }
                }
                Step::RequireBoolean(h) => {
                    let value = values.last_mut().ok_or(Stop::Unsupported)?;
                    match value.as_deref() {
                        Some([Literal::Boolean(_)]) => (),
                        Some([]) if self.kind(h)?.is_a(Kind::OperatorExpression) => (),
                        _ => *value = symbolic(h, lost.filter(|_| value.is_none())),
                    }
                }
            }
        }
        if let Some(result) = values.pop().ok_or(Stop::Unsupported)? {
            let undecided = open && matches!(result.as_slice(), [Literal::Element(_)]);
            if undecided && matches!(execution, Execution::Filter(..)) {
                return Err(Error::Pending.into());
            }
            return Ok(result);
        }
        // A feature with an unavailable valuation still denotes the
        // declaration. An operation with a missing name has no such fallback,
        // and neither has a feature whose value is an open classification.
        if let Some(site) = *lost {
            if reads.tail.is_none() || self.kind(site)?.is_a(Kind::OperatorExpression) {
                return Err(Stop::Unresolved(site));
            }
        }
        if let Some(feature) = reads.tail {
            return Ok(vec![Literal::Element(feature)]);
        }
        if self.kind(expression)? == Kind::FeatureReferenceExpression
            && self.unresolved_reference(expression)?
        {
            return Err(Stop::Unresolved(expression));
        }
        Err(Stop::NotEvaluable)
    }

    fn literal(&self, h: Handle, kind: Kind, budget: &mut Budget) -> Answer<Literal> {
        if kind == Kind::LiteralBoolean {
            let value = self.boolean(h, Field::Value);
            return value.map(Literal::Boolean).map_err(Stop::unset);
        }
        let value = self
            .details
            .get(h.slot())
            .ok_or(Stop::Unsupported)?
            .values()
            .iter()
            .find(|a| a.field == Field::Value)
            .map(|a| &a.value);
        match (kind, value) {
            (Kind::LiteralInteger, Some(Value::Text(s))) => integers::parse(s, budget),
            (Kind::LiteralRational, Some(Value::Text(s))) => {
                ratios::literal(s).ok_or(Stop::Unsupported)
            }
            (Kind::LiteralString, Some(Value::Text(s))) => {
                budget.spend(s.len())?;
                Ok(Literal::String(s.clone()))
            }
            (Kind::LiteralInfinity, _) => Ok(Literal::Infinity),
            _ => Err(Stop::Unsupported),
        }
    }

    fn immediate_arguments(&self, h: Handle) -> Answer<Vec<Handle>> {
        let mut args = Vec::new();
        for &id in self.children(h)? {
            let member = self.session.store.get(id)?;
            if member.kind == Kind::ParameterMembership {
                let parameter = member.target.ok_or(Stop::Unsupported)?;
                let expression = self.first_target(parameter, Kind::FeatureValue)?;
                args.push(expression);
            }
        }
        Ok(args)
    }

    fn schedule<'a>(&'a self, h: Handle, work: &mut Vec<Step<'a>>, check: bool) -> Answer<()> {
        let function = match self.invocation_function(h) {
            Ok(Some(f)) if self.model_level_function(f)? => f,
            Ok(_) | Err(Error::Pending) => return Err(Stop::NotEvaluable),
            Err(error) => return Err(error.into()),
        };
        let op = self.name(function)?;
        if self.kind(h)? == Kind::InvocationExpression {
            let args = self.supplied_operands(h, function)?;
            return Self::schedule_operands(h, op, &args, work, check);
        }
        if matches!(op, "istype" | "hastype" | "@" | "@@" | "as" | "meta") {
            let argument = self.first_argument(h)?;
            if check {
                work.push(Step::Check(argument));
            } else {
                work.extend([Step::Classify(h, op), Step::Visit(argument)]);
            }
            return Ok(());
        }
        let args = self
            .immediate_arguments(h)?
            .into_iter()
            .map(Some)
            .collect::<Vec<_>>();
        Self::schedule_operands(h, op, &args, work, check)
    }

    fn schedule_operands<'a>(
        h: Handle,
        op: &'a str,
        args: &[Option<Handle>],
        work: &mut Vec<Step<'a>>,
        check: bool,
    ) -> Answer<()> {
        if check {
            work.extend(args.iter().flatten().copied().map(Step::Check));
            return Ok(());
        }
        use Step::{Binary, Choose, Unary, Visit};
        let visit = |arg: Option<Handle>| arg.map_or(Step::Empty, Visit);
        match (op, args) {
            (".", &[Some(one)]) => work.extend([Step::Dot(h), Visit(one)]),
            // A call by name can leave out the optional second operand.
            ("not" | "+" | "-", &[Some(one)] | &[Some(one), None]) => {
                work.extend([Unary(h, op), Visit(one)])
            }
            ("if", &[Some(test), yes, no]) => work.extend([Choose(h, op, yes, no), Visit(test)]),
            ("and" | "or" | "implies" | "??", &[a, b]) => {
                work.extend([Choose(h, op, b, None), visit(a)])
            }
            (_, &[a, b]) => work.extend([Binary(h, op), visit(b), visit(a)]),
            _ => return Err(Stop::Unsupported),
        }
        Ok(())
    }
}

// The result of a call that has an operand without a value.
fn symbolic(call: Handle, lost: Option<Handle>) -> Option<Sequence> {
    lost.is_none().then(|| vec![Literal::Element(call)])
}

fn short_circuit(op: &str, left: bool) -> Option<bool> {
    match (op, left) {
        ("and", false) => Some(false),
        ("or", true) | ("implies", false) => Some(true),
        _ => None,
    }
}

fn immediate_package(op: &str) -> Option<&'static str> {
    Some(match op {
        "==" | "!=" | "===" | "!==" | "," | "#" | "istype" | "hastype" | "@" | "@@" | "as"
        | "meta" => "BaseFunctions",
        "." | "if" | "and" | "or" | "implies" | "??" => "ControlFunctions",
        "+" | "-" | "*" | "/" | "%" | "**" | "^" | ".." | "<" | "<=" | ">" | ">=" | "not" | "&"
        | "|" | "xor" => "DataFunctions",
        _ => return None,
    })
}
