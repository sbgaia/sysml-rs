//! Calculation, feature value and quantity queries on a borrowed model.
#![forbid(unsafe_code)]

mod quantities;
pub use quantities::{evaluate_quantity, evaluate_quantity_in, quantity_in_reference_unit};
pub use sysml_semantics::batch::evaluation::{
    EvaluatedValue, Evaluation, Members, OpenReason, QuantityError, ReferenceQuantity,
};
use sysml_semantics::batch::{
    evaluation::kernel::{self, Stop},
    Batch,
};
use sysml_semantics::{Error, Handle, Kind, Result};

fn require(batch: &Batch, handle: Handle, kind: Kind) -> Result<()> {
    if batch.kind(handle)?.is_a(kind) {
        Ok(())
    } else {
        Err(Error::WrongKind)
    }
}

/// Evaluate the expression authored as the feature's own bound, initial or
/// default value. This does not select an override or simulate a snapshot.
pub fn evaluate_feature_value(batch: &Batch, feature: Handle) -> Result<Evaluation> {
    require(batch, feature, Kind::Feature)?;
    if !batch.is_bound() {
        return Err(Error::Pending);
    }
    match kernel::feature_expression(batch, feature) {
        Ok(expr) => batch.evaluate_immediate(expr),
        Err(Error::Pending) => Ok(Evaluation::Unsupported),
        Err(e) => Err(e),
    }
}

/// Evaluate an expression with calls to calculations, on the features of
/// the usage or definition that encloses it. A calculation, constraint,
/// requirement or case usage yields its own result.
/// Omitted inputs can take a declared default in the function's scope.
/// A missing reference on the selected path yields Evaluation::Unresolved,
/// a value that the model leaves open Evaluation::Unsupported, a comparison
/// that rounding could change Evaluation::TooClose and an
/// operation without a result Evaluation::NotEvaluable.
/// This operation is separate from standard model-level evaluation.
pub fn evaluate_calculation(batch: &Batch, expression: Handle) -> Result<Evaluation> {
    evaluate_calculation_with(batch, expression, Members::MayBeMissing)
}

/// Like [evaluate_calculation]. With [Members::AllListed] a
/// collection such as `part parts[*]` without a value of its own has
/// exactly the values of the features that subset it.
pub fn evaluate_calculation_with(
    batch: &Batch,
    expression: Handle,
    members: Members,
) -> Result<Evaluation> {
    evaluate_member(batch, expression, members, &[])
}

/// The values of a feature of an instance that is in the answer of
/// [evaluate_calculation_with]. Each step takes the value at an
/// index of the answer so far and a feature of it. The result is that of
/// a feature chain in the text, so the defaults of the type count.
pub fn evaluate_member(
    batch: &Batch,
    expression: Handle,
    members: Members,
    steps: &[(usize, Handle)],
) -> Result<Evaluation> {
    require(batch, expression, Kind::Expression)?;
    for &(_, feature) in steps {
        require(batch, feature, Kind::Feature)?;
    }
    if !batch.is_bound() {
        return Err(Error::Dirty);
    }
    kernel::name_the_open(
        batch,
        expression,
        calculate(batch, expression, members, steps),
    )
}

fn calculate(
    batch: &Batch,
    expression: Handle,
    members: Members,
    steps: &[(usize, Handle)],
) -> Result<Evaluation> {
    let (answer, lost) = match kernel::InstanceQuery::start(batch, expression, members) {
        Err(stop) => (Err(stop), None),
        Ok(mut query) => {
            for &(index, feature) in steps {
                query.select(index, feature);
            }
            query.finish()
        }
    };
    let open = match answer {
        Ok(Some(values)) => return Ok(Evaluation::Values(values)),
        Err(Stop::Quantity(reason)) if reason.contradicts() => return Ok(Evaluation::NotEvaluable),
        Err(Stop::Error(Error::Limit)) => return Err(Error::Limit),
        Err(Stop::NotEvaluable) => Evaluation::NotEvaluable,
        Err(Stop::Unresolved(site)) => Evaluation::Unresolved(site),
        Err(Stop::Quantity(QuantityError::Close)) if lost.is_none() => {
            return Ok(Evaluation::TooClose)
        }
        _ => match lost {
            Some(site) => return Ok(Evaluation::Unresolved(site)),
            None => Evaluation::Unsupported,
        },
    };
    if !steps.is_empty() {
        return Ok(open);
    }
    let answer = match kernel::symbolic(batch, expression) {
        // A second try that does not end says nothing about the first.
        Err(Error::Limit) => return Ok(open),
        answer => answer?,
    };
    let Evaluation::Values(values) = &answer else {
        return Ok(answer);
    };
    // Without a value, an expression can still name its declaration. A
    // number, a verdict or their absence would hide what is open.
    if open == Evaluation::NotEvaluable || values.is_empty() {
        return Ok(open);
    }
    for value in values {
        match value {
            // An expression is no value (KerML 8.4.4.9.8). It only says that
            // there is none.
            EvaluatedValue::Element(h) if is_bare_expression(batch, *h)? => return Ok(open),
            EvaluatedValue::Element(h) if !kernel::enumerated(batch, *h)? => (),
            _ => return Ok(open),
        }
    }
    Ok(answer)
}

// A calculation, constraint or case that the model declares as a usage can
// be named like any other feature.
fn is_bare_expression(batch: &Batch, h: Handle) -> Result<bool> {
    let kind = batch.kind(h)?;
    Ok(kind.is_a(Kind::Expression) && !kind.is_a(Kind::Usage))
}

/// What leaves the answer of [evaluate_calculation_with] open, if it is.
pub fn open_reason(
    batch: &Batch,
    expression: Handle,
    members: Members,
) -> Result<Option<OpenReason>> {
    let answer = evaluate_calculation_with(batch, expression, members)?;
    if !matches!(answer, Evaluation::Unsupported | Evaluation::TooClose) {
        return Ok(None);
    }

    Ok(Some(kernel::trace(batch, expression, members).unwrap_or((
        expression,
        "stands for no value, like a unit or a list of types",
        None,
    ))))
}
